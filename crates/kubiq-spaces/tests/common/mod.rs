//! A host for a test: it opens spaces and waits for events with a deadline. No sleep is blind.
#![allow(dead_code)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_spaces::api::{self, File, Line};
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::grants::sha256_hex;
use kubiq_spaces::host::{self, Client, HostOptions, Policy};
use kubiq_spaces::html::StubHtml;
use kubiq_spaces::package::SUMS;
use kubiq_spaces::permissions::PermissionRow;
use kubiq_spaces::proto::{Event, Level, PickWhat, Request};
use kubiq_spaces::signing::SecretKey;
use serde_json::Value;

pub const WAIT: Duration = Duration::from_secs(20);

/// The test program has no `main` of its own to become a worker. The command line tool has.
pub fn worker() -> host::WorkerMode {
    host::WorkerMode::Program(env!("CARGO_BIN_EXE_spaces-cli").into())
}

pub struct Harness {
    pub client: Client,
    pub data: tempfile::TempDir,
    pub html: Arc<StubHtml>,
    /// Every event seen so far, in order.
    pub seen: Vec<Event>,
    /// Say yes to each dialog for the start of an agent, as it is.
    pub starts: bool,
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Write a space into a new folder. `files` are paths and texts. A manifest is added when none is given.
pub fn space(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    if !files.iter().any(|(n, _)| *n == "space.toml") {
        let entry = if files.iter().any(|(n, _)| *n == "src/main.tsx") {
            "entry = \"src/main.tsx\"\n"
        } else {
            ""
        };
        std::fs::write(dir.path().join("space.toml"), manifest(entry)).unwrap();
    }
    dir
}

/// Where the space `id` in the folder or package `path` keeps its data.
pub fn data_of(root: &Path, id: &str, path: &Path) -> PathBuf {
    host::data_dir(root, id, &Bundle::open(path).unwrap().identity())
}

pub fn write(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

pub fn manifest(rest: &str) -> String {
    format!(
        "manifest = 1\n[space]\nid = \"test.space\"\nname = \"Test\"\nversion = \"1.0.0\"\napi = \"0.1\"\n{rest}"
    )
}

/// An archive from raw entries, with no checks. `sums` adds a correct `SHA256SUMS`.
pub fn archive(entries: &[(&str, &[u8])], sums: bool) -> Vec<u8> {
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut lines = String::new();
    for (name, data) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
        lines.push_str(&format!("{}  {name}\n", sha256_hex(data)));
    }
    if sums {
        writer.start_file(SUMS, options).unwrap();
        writer.write_all(lines.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A key of an author, in a folder of its own.
pub fn key() -> SecretKey {
    let dir = tempfile::tempdir().unwrap();
    SecretKey::create(&dir.path().join("author.key")).unwrap()
}

/// A space that says what it finds and leaves something for the next version. It runs one program.
pub fn keeper(version: &str, who: &str, args: &str) -> tempfile::TempDir {
    let toml = manifest(&format!(
        "[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\"{args}\"]\n"
    ))
    .replace("1.0.0", version);
    let script = format!(
        r##"
import {{ fs, proc, state }} from "kubiq";
const file = await fs.read("key.txt").catch(() => "none");
console.log("{who} found", state.get("key") ?? "none", file);
console.log("{who} ran", await proc.exec("say", ["a"]).then((r) => r.stdout.trim(), (e) => e.code));
state.set("key", "{who}");
await fs.write("key.txt", "{who}");
console.log("{who} wrote");
"##
    );
    space(&[("space.toml", &toml), ("src/main.ts", &script)])
}

/// The oldest line of this build, and a later one that only the tests have. The later one is the same
/// line with a change that breaks: `batch` is `join`. It also has a deprecated name and other files
/// for a page.
pub fn two_lines() -> &'static [Line] {
    let now = || {
        let line = &api::lines()[0];
        let json = format!("{{\"version\":\"{}\"}}", line.version);
        let page = (line.page_js, line.page_css);
        (
            json,
            line.scripts.clone(),
            line.modules.clone(),
            page,
            line.types.clone(),
        )
    };
    let (json, scripts, modules, page, types) = now();
    let current = Line::new(&json, scripts, modules, page, types);
    let (_, scripts, modules, _, types) = now();
    let scripts: Vec<File> = scripts
        .into_iter()
        .map(|(name, text)| {
            if name != "index.ts" {
                return (name, text);
            }
            assert!(text.contains("export function batch("));
            let text = text.replace("export function batch(", "export function join(");
            let more = "import { deprecated } from \"./globals\";\nexport function oldName() { deprecated(\"oldName\", \"1.0\", \"join\"); return 1; }\n";
            (name, &*String::leak(text + more))
        })
        .collect();
    let page = ("/* the page of 1.0 */", "/* the style of 1.0 */");
    let next = Line::new("{\"version\":\"1.0.0\"}", scripts, modules, page, types);
    Vec::leak(vec![current, next])
}

impl Harness {
    pub fn new(policy: Policy) -> Harness {
        Harness::with(policy, |_| {})
    }

    pub fn with(policy: Policy, change: impl FnOnce(&mut HostOptions)) -> Harness {
        let data = tempfile::tempdir().unwrap();
        let html = Arc::new(StubHtml::default());
        let mut options = HostOptions::new(data.path());
        options.grants = policy;
        options.html_host = Some(html.clone());
        options.worker = worker();
        change(&mut options);
        Harness {
            client: host::spawn(options),
            data,
            html,
            seen: Vec::new(),
            starts: false,
        }
    }

    pub fn send(&self, request: Request) {
        self.client.tx.send(request).unwrap();
    }

    pub fn open(&mut self, instance: u64, path: &Path) {
        self.send(Request::Open {
            instance,
            project: None,
            path: path.to_string_lossy().into_owned(),
        });
    }

    /// Run in another host where the user denied everything, and keep what it said.
    pub fn run_denied(&mut self, instance: u64, path: &Path) {
        let mut other = Harness::new(Policy::DenyAll);
        other.run(instance, path);
        self.seen.append(&mut other.seen);
    }

    /// Open and wait for `Ready`.
    pub fn run(&mut self, instance: u64, path: &Path) {
        self.open(instance, path);
        self.ready(instance);
    }

    pub fn ready(&mut self, instance: u64) -> Event {
        self.wait(|e| match e {
            Event::Ready { instance: i, .. } if *i == instance => true,
            Event::Crashed {
                instance: i,
                reason,
            } if *i == instance => panic!("crashed: {reason}"),
            _ => false,
        })
    }

    /// The first event from now on that `want` accepts. Panics at the deadline with what was seen.
    #[track_caller]
    pub fn wait(&mut self, mut want: impl FnMut(&Event) -> bool) -> Event {
        let deadline = Instant::now() + WAIT;
        loop {
            match self.client.rx.recv_deadline(deadline) {
                Ok(event) => {
                    self.seen.push(event.clone());
                    if self.starts
                        && let Event::Pick {
                            instance,
                            pick,
                            ask,
                        } = &event
                        && let PickWhat::Setup { start } = &ask.what
                    {
                        self.send(Request::Picked {
                            instance: *instance,
                            pick: *pick,
                            chosen: Default::default(),
                            remember: false,
                            setup: Some(Box::new(start.first.clone())),
                        });
                    }
                    if want(&event) {
                        return event;
                    }
                }
                Err(_) => panic!("no such event before the deadline. Seen:\n{}", self.dump()),
            }
        }
    }

    /// Wait for a console line that holds `text`.
    #[track_caller]
    pub fn line(&mut self, text: &str) -> kubiq_spaces::proto::ConsoleLine {
        match self.wait(|e| matches!(e, Event::Console { line, .. } if line.text.contains(text))) {
            Event::Console { line, .. } => line,
            _ => unreachable!(),
        }
    }

    pub fn crashed(&mut self, instance: u64) -> String {
        match self.wait(|e| matches!(e, Event::Crashed { instance: i, .. } if *i == instance)) {
            Event::Crashed { reason, .. } => reason,
            _ => unreachable!(),
        }
    }

    /// Evaluate in the instance and give the text of the answer.
    pub fn eval(&mut self, instance: u64, source: &str) -> String {
        self.send(Request::Eval {
            instance,
            source: source.into(),
            ask: None,
        });
        let echo = format!("> {source}");
        let mut echoed = false;
        match self.wait(|e| match e {
            Event::Console { line, .. } if line.text == echo => {
                echoed = true;
                false
            }
            Event::Console { line, .. } => {
                echoed && matches!(line.level, Level::Eval | Level::Error)
            }
            _ => false,
        }) {
            Event::Console { line, .. } => line.text,
            _ => unreachable!(),
        }
    }

    pub fn close(&mut self, instance: u64) {
        self.send(Request::Close { instance });
        self.wait(|e| matches!(e, Event::Closed { instance: i } if *i == instance));
    }

    /// The rows of the card, or `None` when the space starts without one.
    pub fn card(&mut self, instance: u64) -> Option<Vec<PermissionRow>> {
        match self.wait(|e| {
            matches!(e, Event::Consent { instance: i, .. } | Event::Ready { instance: i, .. } if *i == instance)
        }) {
            Event::Consent { rows, .. } => Some(rows),
            _ => None,
        }
    }

    pub fn answer(&self, instance: u64, rows: &[PermissionRow], allow: bool) {
        self.send(Request::Consent {
            instance,
            grants: rows.iter().map(|r| r.answer(allow)).collect(),
            remember: true,
        });
    }

    pub fn a2ui(&mut self, surface: &str, kind: &str) -> Value {
        match self.wait(|e| matches!(e, Event::A2ui { surface: s, envelope, .. } if s == surface && envelope.get(kind).is_some())) {
            Event::A2ui { envelope, .. } => envelope[kind].clone(),
            _ => unreachable!(),
        }
    }

    pub fn errors(&self) -> Vec<String> {
        self.seen
            .iter()
            .filter_map(|e| match e {
                Event::Console { line, .. } if line.level == Level::Error => {
                    Some(line.text.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub fn dump(&self) -> String {
        // The end of the run says what went wrong. The start is noise in a long one.
        // A picture says nothing in text.
        let seen: Vec<&Event> = self
            .seen
            .iter()
            .filter(|e| !matches!(e, Event::HtmlFrame { .. }))
            .collect();
        let from = seen.len().saturating_sub(40);
        seen[from..]
            .iter()
            .map(|e| {
                let text = serde_json::to_string(e).unwrap();
                if text.len() > 300 {
                    format!("{}…", text.chars().take(300).collect::<String>())
                } else {
                    text
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
