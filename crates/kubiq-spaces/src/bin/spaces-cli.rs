//! `spaces-cli`: run, check, pack and scaffold a space without the interface.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_spaces::api;
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::grants;
use kubiq_spaces::host::{self, HostOptions, HtmlMode, Policy};
use kubiq_spaces::manifest;
use kubiq_spaces::mirror::Mirror;
use kubiq_spaces::package;
use kubiq_spaces::proto::{Event, Level, Request, Stats};
use kubiq_spaces::services::Services;
use kubiq_spaces::signing::{self, SecretKey, Signer};
use kubiq_spaces::template;
use kubiq_spaces::testing::{self, step_request};
use kubiq_spaces::work::{Problem, Severity};
use kubiq_spaces::workbench::{self, Fake, Workbench};
use kubiq_spaces::workshop;
use serde_json::{Value, json};

const USAGE: &str = "\
spaces-cli: run and package Kubiq spaces

  run <folder|package> [--allow-all] [--for MS] [--steps steps.json] [--dump out.json] [--json]
                       [--data DIR] [--project DIR] [--watch] [--html frames|origin|off] [--size WxH[@SCALE]]
                       [--stats] [--kubiq FILE] [--in-process]
      Run headless and print the console. The exit code is 1 after a crash or an error line.
      Without --allow-all every permission in the manifest is denied.
      --for MS    keep running for this long after the steps (default: until 150 ms pass in silence)
      --steps     a JSON array of steps: {\"action\":{…}} {\"input\":{…}} {\"canvas\":{…}} {\"command\":\"id\"}
                  {\"answer\":{…}} {\"htmlInput\":{…}} {\"layout\":{…}} {\"eval\":\"code\"} {\"wait\":ms} {\"reload\":true}
                  {\"kubiq\":{…}} replaces these keys of the file of --kubiq, as a change in Kubiq would
      --dump      write what the interface would hold: surfaces, layout, commands, console
                  With --html frames the last picture of each page goes beside it, as out.<surface>.png
      --html      how pages run: `frames` draws them in a headless Chromium, `origin` serves them and
                  waits for a browser of yours, `off` runs no page (default)
      --size      the size of each page with --html frames (default 1280x800@1)
      --json      print every event as one line of JSON
      --watch     keep running and reload when the folder changes, until Ctrl+C
      --stats     print the numbers of the space each second as one line of JSON, and a summary at the end
      --kubiq     a JSON file that stands for Kubiq: {\"current\":id, \"projects\":[…],
                  \"work\":{id:{\"tasks\":[…],\"agents\":[…]}}}. The records are those of the API
      --in-process  run the space on a thread of this program, for a debugger. Nothing protects this
                  program from the space then, and a step that hangs cannot be ended
  check <folder|package>      manifest, API version, imports, TypeScript syntax and the permissions it asks for
  test <folder|package> [FILE] [--json]
      Run tests/*.json headless, or one of them. The exit code is 1 when one fails.
  schema                      print the JSON Schema of space.toml
  keygen <file>               write a new private key that signs your packages. Keep it outside every space
  pack <folder> [-o FILE] [--key FILE]
      Write <id>-<version>.kubiqspace. With --key it is signed, and an update that the same key signs
      keeps its data and its permissions.
  verify <package>            check a package against its SHA256SUMS and its signature, and show the signer
  unpack <package> <folder>   write the verified files of a package
  new <folder> [--template a2ui|canvas|html]
  inspect <folder|package> [--allow-all] [--steps steps.json]
      Run, then print everything the runtime holds as JSON.
";

struct Args {
    positional: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse(raw: &[String], with_value: &[&str]) -> Result<Args, String> {
        let mut args = Args {
            positional: Vec::new(),
            flags: Vec::new(),
        };
        let mut i = 0;
        while i < raw.len() {
            let a = &raw[i];
            if a.starts_with('-') && a.len() > 1 {
                if with_value.contains(&a.as_str()) {
                    i += 1;
                    let v = raw.get(i).ok_or_else(|| format!("{a} needs a value"))?;
                    args.flags.push((a.clone(), Some(v.clone())));
                } else {
                    args.flags.push((a.clone(), None));
                }
            } else {
                args.positional.push(a.clone());
            }
            i += 1;
        }
        Ok(args)
    }
    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|(f, _)| f == flag)
    }
    fn value(&self, flag: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(f, _)| f == flag)
            .and_then(|(_, v)| v.as_deref())
    }
    fn known(&self, flags: &[&str]) -> Result<(), String> {
        match self
            .flags
            .iter()
            .find(|(f, _)| !flags.contains(&f.as_str()))
        {
            Some((f, _)) => Err(format!("unknown option {f}")),
            None => Ok(()),
        }
    }
}

fn main() -> ExitCode {
    // A worker of a space is this program with another first argument. It never returns.
    kubiq_spaces::worker::main_if_worker();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = raw.first().cloned() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let rest = &raw[1..];
    let result = match command.as_str() {
        "run" => run(rest, false),
        "inspect" => run(rest, true),
        "check" => check(rest),
        "test" => test(rest),
        "schema" => {
            print!("{}", kubiq_spaces::manifest_edit::SCHEMA);
            Ok(true)
        }
        "keygen" => keygen(rest),
        "pack" => pack(rest),
        "verify" => verify(rest),
        "unpack" => unpack(rest),
        "new" => new(rest),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(true)
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn test(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &[])?;
    args.known(&["--json"])?;
    let (path, only) = match args.positional.as_slice() {
        [path] => (path, None),
        [path, file] => (path, Some(file.as_str())),
        _ => return Err("give one folder or package".into()),
    };
    let report = testing::run(Path::new(path), only, &testing::Setup::default())?;
    if args.has("--json") {
        println!("{}", serde_json::to_string(&report).unwrap_or_default());
        return Ok(report.failed() == 0);
    }
    for case in &report.cases {
        let word = if case.passed { "ok  " } else { "FAIL" };
        println!("{word} {} ({} ms)", case.name, case.ms);
        for failure in &case.failures {
            println!("     {failure}");
        }
    }
    println!("{} tests, {} failed", report.cases.len(), report.failed());
    Ok(report.failed() == 0)
}

fn one_path(args: &Args, what: &str) -> Result<PathBuf, String> {
    match args.positional.as_slice() {
        [p] => Ok(PathBuf::from(p)),
        _ => Err(format!("give one {what}")),
    }
}

struct Runner {
    client: host::Client,
    mirror: Mirror,
    json: bool,
    allow: bool,
    errors: usize,
    closed: bool,
    inspected: Option<Value>,
    /// The reports of `--stats`.
    stats: Option<Vec<Stats>>,
    /// The size to draw pages at, in frame mode.
    size: Option<(u32, u32, f32)>,
    /// The last picture of each page. `None` until the first one comes.
    frames: BTreeMap<String, Option<Arc<Vec<u8>>>>,
}

impl Runner {
    fn show(&mut self, event: &Event) {
        self.mirror.apply(event);
        match event {
            Event::Console { line, .. } if line.level == Level::Error => self.errors += 1,
            Event::Crashed { .. } => self.errors += 1,
            Event::Closed { .. } => self.closed = true,
            Event::Inspect { value, .. } => self.inspected = Some(value.clone()),
            Event::Ready { .. } if self.stats.is_some() => {
                // A report each second, also when nothing happened, with all that can be counted.
                let _ = self.client.tx.send(Request::Watch {
                    instance: 1,
                    on: true,
                    heap: true,
                });
            }
            Event::Stats { stats, .. } => {
                if let Some(seen) = &mut self.stats {
                    seen.push(stats.clone());
                    if !self.json {
                        println!("{}", serde_json::to_string(event).unwrap_or_default());
                    }
                }
            }
            Event::Html { surface, url, .. } => {
                if let Some((w, h, scale)) = self.size {
                    self.frames.insert(surface.clone(), None);
                    let _ = self.client.tx.send(Request::HtmlSize {
                        instance: 1,
                        surface: surface.clone(),
                        w,
                        h,
                        scale,
                    });
                } else if !self.json {
                    eprintln!("page {surface}: {url}");
                }
            }
            Event::HtmlFrame { surface, png, .. } => {
                self.frames.insert(surface.clone(), Some(png.clone()));
            }
            Event::Consent { rows, .. } => {
                // Nobody is here to ask. The rows are shown, and each one gets the flag's answer.
                let grants = rows.iter().map(|r| r.answer(self.allow)).collect();
                let _ = self.client.tx.send(Request::Consent {
                    instance: 1,
                    grants,
                    remember: false,
                });
            }
            // Nobody is here to select something. `test` has a step for it.
            Event::Pick { pick, .. } => {
                let _ = self.client.tx.send(Request::Picked {
                    instance: 1,
                    pick: *pick,
                    chosen: Default::default(),
                    remember: false,
                    setup: None,
                });
            }
            _ => {}
        }
        if self.json {
            println!("{}", serde_json::to_string(event).unwrap_or_default());
            return;
        }
        match event {
            Event::Console { line, .. } => {
                let tag = match line.level {
                    Level::Debug => "debug",
                    Level::Info => "log",
                    Level::Warn => "warn",
                    Level::Error => "error",
                    Level::System => "host",
                    Level::Eval => "eval",
                };
                let origin = line
                    .origin
                    .as_deref()
                    .map(|o| format!("  ({o})"))
                    .unwrap_or_default();
                println!("[{:>6} ms] {tag:>5}: {}{origin}", line.at, line.text);
                if let Some(stack) = &line.stack {
                    println!("{stack}");
                }
            }
            Event::Opened {
                manifest,
                source,
                signer,
                ..
            } => {
                eprintln!(
                    "opened {} {} ({:?}), {}",
                    manifest.space.id,
                    manifest.space.version,
                    source,
                    signed(signer.as_deref())
                );
            }
            Event::Consent { rows, .. } => {
                for row in rows {
                    eprintln!(
                        "{} {:?}: {} [{}]",
                        if self.allow { "allowed" } else { "denied" },
                        row.risk,
                        row.text,
                        row.key
                    );
                }
            }
            Event::Ready { ms, reload, .. } => {
                eprintln!("{} in {ms} ms", if *reload { "reloaded" } else { "ready" })
            }
            Event::Crashed { reason, .. } => eprintln!("crashed: {reason}"),
            Event::Toast { text, .. } => eprintln!("toast: {text}"),
            Event::Pick { ask, .. } => eprintln!(
                "dialog with no answer here: {}",
                serde_json::to_string(ask).unwrap_or_default()
            ),
            Event::Dialog { dialog, spec, .. } => eprintln!(
                "dialog {dialog}: {}",
                serde_json::to_string(spec).unwrap_or_default()
            ),
            _ => {}
        }
    }

    /// Take events until `done` says so, or until the time is up. False at the deadline.
    fn pump(
        &mut self,
        deadline: Instant,
        mut done: impl FnMut(&Runner, Option<&Event>) -> bool,
    ) -> bool {
        loop {
            if done(self, None) {
                return true;
            }
            // A space that sends faster than this loop prints must not move the deadline.
            if Instant::now() >= deadline {
                return false;
            }
            match self.client.rx.recv_deadline(deadline) {
                Ok(event) => {
                    self.show(&event);
                    if done(self, Some(&event)) {
                        return true;
                    }
                }
                Err(_) => return false,
            }
        }
    }

    /// Take events until none comes for `quiet`.
    fn settle(&mut self, quiet: Duration, limit: Duration) {
        let end = Instant::now() + limit;
        while Instant::now() < end && !self.closed {
            match self.client.rx.recv_timeout(quiet) {
                Ok(event) => self.show(&event),
                Err(_) => return,
            }
        }
    }
}

/// One line about all the reports of a run. A number that no report had is absent.
fn summary(seen: &[Stats]) -> Value {
    let most = |of: &dyn Fn(&Stats) -> Option<f64>| seen.iter().filter_map(of).reduce(f64::max);
    let last = seen.last().cloned().unwrap_or_default();
    let mut out = json!({
        "t": "summary",
        "reports": seen.len(),
        "events": last.events,
        "messages": last.messages,
        "memoryMost": most(&|s| Some(s.memory as f64)),
        "longestUsMost": most(&|s| Some(s.longest_us as f64)),
        "pausedMs": seen.iter().map(|s| s.host.paused_ms).sum::<u64>(),
        "powers": last.host.powers,
        "stepP95UsMost": most(&|s| Some(s.worker.step_p95_us as f64)),
        "timerDelayUsMost": most(&|s| Some(s.worker.timer_delay_us as f64)),
        "busyMost": most(&|s| Some(s.worker.busy as f64)),
    });
    let host = [
        ("cpuMs", most(&|s| s.host.cpu_ms.map(|v| v as f64))),
        (
            "cpuPercentMost",
            most(&|s| s.host.cpu_percent.map(f64::from)),
        ),
        ("rssMost", most(&|s| s.host.rss.map(|v| v as f64))),
    ];
    for (name, value) in host {
        if let Some(value) = value {
            out[name] = json!(value);
        }
    }
    if let Some(html) = &last.html {
        out["html"] = json!(html);
    }
    out
}

/// `1280x800` or `1280x800@2`.
fn page_size(text: &str) -> Option<(u32, u32, f32)> {
    let (size, scale) = text.split_once('@').unwrap_or((text, "1"));
    let (w, h) = size.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?, scale.parse().ok()?))
}

fn run(raw: &[String], inspect: bool) -> Result<bool, String> {
    let args = Args::parse(
        raw,
        &[
            "--for",
            "--steps",
            "--dump",
            "--data",
            "--project",
            "--html",
            "--size",
            "--kubiq",
        ],
    )?;
    args.known(&[
        "--allow-all",
        "--for",
        "--steps",
        "--dump",
        "--json",
        "--data",
        "--project",
        "--watch",
        "--html",
        "--size",
        "--stats",
        "--kubiq",
        "--in-process",
    ])?;
    let html = match args.value("--html") {
        None | Some("off") => HtmlMode::Stub,
        Some("origin") => HtmlMode::Origin,
        Some("frames") => HtmlMode::Frames,
        Some(other) => return Err(format!("--html takes frames, origin or off, not `{other}`")),
    };
    let size = page_size(args.value("--size").unwrap_or("1280x800"))
        .ok_or("--size takes WxH or WxH@SCALE, for example 1280x800@2")?;
    let path = one_path(&args, "folder or package")?;
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    let steps: Vec<Value> = match args.value("--steps") {
        Some(file) => {
            let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?
        }
        None => Vec::new(),
    };
    let fake = match args.value("--kubiq") {
        Some(file) => {
            let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            Some(Arc::new(
                Fake::parse(&text).map_err(|e| format!("{file}: {e}"))?,
            ))
        }
        None => None,
    };
    for step in &steps {
        if step.get("kubiq").is_none() {
            step_request(step)?;
        } else if fake.is_none() {
            return Err("the step `kubiq` needs --kubiq FILE".into());
        }
    }
    let run_for = match args.value("--for") {
        Some(ms) => Some(Duration::from_millis(
            ms.parse().map_err(|_| "--for takes milliseconds")?,
        )),
        None => None,
    };
    // Without --data the run leaves nothing behind.
    let scratch = std::env::temp_dir().join(format!("spaces-cli-{}", std::process::id()));
    let data = args
        .value("--data")
        .map(PathBuf::from)
        .unwrap_or_else(|| scratch.clone());
    let mut options = HostOptions::new(&data);
    // No interface draws here, so no engine is there to need.
    options.needs = false;
    options.grants = Policy::Ask;
    options.project = args.value("--project").map(PathBuf::from);
    options.watch = args.has("--watch");
    options.html = html;
    options.services = fake.as_ref().map(Services::fake).unwrap_or_default();
    options.workbench = fake.clone().map(|f| f as Arc<dyn Workbench>);
    if args.has("--in-process") {
        options.worker = host::WorkerMode::Thread;
    }
    let mut runner = Runner {
        client: host::spawn(options),
        mirror: Mirror::default(),
        json: args.has("--json") || inspect,
        allow: args.has("--allow-all"),
        errors: 0,
        closed: false,
        inspected: None,
        stats: args.has("--stats").then(Vec::new),
        size: (html == HtmlMode::Frames).then_some(size),
        frames: BTreeMap::new(),
    };
    if inspect {
        runner.json = false;
    }
    let send = |runner: &Runner, request: Request| {
        let _ = runner.client.tx.send(request);
    };
    send(
        &runner,
        Request::Open {
            instance: 1,
            path: path.to_string_lossy().into_owned(),
            project: None,
        },
    );
    let loaded = runner.pump(
        Instant::now() + host::LOAD_TIMEOUT + Duration::from_secs(5),
        |r, _| r.mirror.ready || r.mirror.crashed.is_some(),
    );
    if !loaded {
        return Err("the space did not load".into());
    }
    // A page is another process and a load. Its changes come later than those of a panel.
    let quiet = if html == HtmlMode::Frames { 400 } else { 40 };
    if html == HtmlMode::Frames {
        runner.settle(Duration::from_millis(50), Duration::from_secs(1));
        runner.pump(Instant::now() + Duration::from_secs(30), |r, _| {
            r.frames.values().all(Option::is_some)
        });
        runner.settle(Duration::from_millis(quiet), Duration::from_secs(5));
    }
    if runner.mirror.crashed.is_none() {
        for step in &steps {
            if let Some(ms) = step.get("wait").and_then(Value::as_u64) {
                runner.pump(Instant::now() + Duration::from_millis(ms), |_, _| false);
                continue;
            }
            if let (Some(with), Some(fake)) = (step.get("kubiq"), &fake) {
                fake.set(with)
                    .map_err(|e| format!("bad step {step}: {e}"))?;
                // The host sends the change at its own rate.
                let rest = Instant::now() + workbench::EVENT_GAP * 2;
                runner.pump(rest, |_, _| false);
            } else if let Some(request) = step_request(step)? {
                send(&runner, request);
            }
            runner.settle(Duration::from_millis(quiet), Duration::from_secs(10));
        }
        if args.has("--watch") {
            runner.pump(
                Instant::now() + Duration::from_secs(86_400 * 365),
                |r, _| r.closed,
            );
        } else {
            match run_for {
                Some(d) => {
                    runner.pump(Instant::now() + d, |r, _| r.closed);
                }
                None => runner.settle(
                    Duration::from_millis(quiet.max(150)),
                    Duration::from_secs(10),
                ),
            }
        }
    }
    if inspect && runner.mirror.crashed.is_none() {
        send(&runner, Request::Inspect { instance: 1 });
        runner.pump(Instant::now() + Duration::from_secs(10), |r, _| {
            r.inspected.is_some()
        });
        if let Some(value) = &runner.inspected {
            println!(
                "{}",
                serde_json::to_string_pretty(value).unwrap_or_default()
            );
        }
    }
    send(&runner, Request::Close { instance: 1 });
    runner.pump(Instant::now() + Duration::from_secs(10), |r, _| r.closed);
    if let Some(seen) = &runner.stats {
        println!("{}", summary(seen));
    }
    if let Some(file) = args.value("--dump") {
        let text = serde_json::to_string_pretty(&runner.mirror).map_err(|e| e.to_string())?;
        std::fs::write(file, text).map_err(|e| format!("{file}: {e}"))?;
        for (surface, png) in &runner.frames {
            // A surface id is any text. In a file name only the plain characters stay.
            let name: String = surface
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || "-_".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if let Some(png) = png {
                let path = Path::new(file).with_extension(format!("{name}.png"));
                std::fs::write(&path, png.as_slice())
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                eprintln!("{}", path.display());
            }
        }
    }
    let errors = runner.errors;
    // The host ends when nobody holds its channel. Its events end when it has ended its browser.
    let host::Client { tx, rx } = runner.client;
    drop(tx);
    let until = Instant::now() + Duration::from_secs(5);
    while !matches!(
        rx.recv_deadline(until),
        Err(flume::RecvTimeoutError::Disconnected | flume::RecvTimeoutError::Timeout)
    ) {}
    let _ = std::fs::remove_dir_all(scratch);
    Ok(errors == 0)
}

/// The files that a page can load and that the script does not: their paths and texts.
fn page_texts(bundle: &Bundle, script: &BTreeMap<String, Vec<String>>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for entry in bundle.list(&folder).unwrap_or_default() {
            let path = match folder.as_str() {
                "" => entry.name.clone(),
                folder => format!("{folder}/{}", entry.name),
            };
            let kind = path.rsplit('.').next().unwrap_or_default();
            if entry.dir {
                folders.push(path);
            } else if ["html", "htm", "js", "mjs"].contains(&kind)
                && !script.contains_key(&path)
                && let Some(text) = bundle
                    .read(&path)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
            {
                out.push((path, text));
            }
        }
    }
    out
}

/// Does this text import the library `name`? It looks for the words and does not parse them.
fn imports(text: &str, name: &str) -> bool {
    ['"', '\''].iter().any(|quote| {
        let wanted = format!("{quote}{name}{quote}");
        text.match_indices(&wanted).any(|(at, _)| {
            let before = text[..at].trim_end();
            let before = before.strip_suffix('(').unwrap_or(before).trim_end();
            before.ends_with("from") || before.ends_with("import")
        })
    })
}

fn problem_line(p: &Problem) -> String {
    let level = match p.level {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    match p.line {
        0 => format!("{level}: {}: {}", p.file, p.text),
        line => format!("{level}: {}:{line}:{}: {}", p.file, p.col, p.text),
    }
}

fn check(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &[])?;
    args.known(&[])?;
    let path = one_path(&args, "folder or package")?;
    let bundle = Bundle::open(&path).map_err(|e| format!("{e:#}"))?;
    let package::Checked {
        manifest,
        line,
        graph,
    } = match package::check(&bundle) {
        Ok(x) => x,
        Err(e) => {
            println!("FAILED  {e:#}");
            let report = kubiq_spaces::check::space(&path, &host::WorkerMode::Process);
            for p in report.problems {
                println!("  {}", problem_line(&p));
            }
            return Ok(false);
        }
    };
    println!(
        "{} {} ({})",
        manifest.space.name, manifest.space.version, manifest.space.id
    );
    println!("signer  {}", signer_line(bundle.signer()));
    println!("entry   {}", manifest.space.entry);
    match &manifest.space.api {
        Some(api) => println!("api     {api} (this build has {})", line.version),
        None => println!("  warning: {}", api::missing(line)),
    }
    for text in &graph.deprecated {
        println!("  warning: {text}");
    }
    println!("modules {}", graph.modules.len());
    for (name, deps) in &graph.modules {
        let deps: Vec<&str> = deps
            .iter()
            .map(String::as_str)
            .filter(|d| !d.starts_with("kubiq:"))
            .collect();
        println!(
            "  {name}{}",
            if deps.is_empty() {
                String::new()
            } else {
                format!("  <- {}", deps.join(", "))
            }
        );
    }
    let pages = page_texts(&bundle, &graph.modules);
    for (name, lib) in &manifest.libs {
        let used = if graph.modules.contains_key(&lib.path) {
            ""
        } else if pages
            .iter()
            .any(|(path, text)| *path != lib.path && imports(text, name))
        {
            "(used only by a page)"
        } else {
            "(not imported)"
        };
        println!(
            "lib     {name} {} {} {}",
            lib.version.as_deref().unwrap_or("-"),
            lib.license.as_deref().unwrap_or("-"),
            used
        );
        if lib.sha256.is_none() {
            println!(
                "  warning: libs.{name} has no sha256. Add one, so a changed file is refused."
            );
        }
    }
    let asks = grants::asks(&manifest, &grants::Asker::default());
    if asks.is_empty() {
        println!("permissions: none");
    }
    for ask in asks {
        println!("permission {:?}: {} [{}]", ask.risk, ask.text, ask.key);
    }
    println!(
        "limits  {} MiB, {} ms a step",
        manifest.limits.memory_mb, manifest.limits.step_ms
    );
    let report = kubiq_spaces::check::space(&path, &host::WorkerMode::Process);
    // The warnings of the manifest and of a deprecated name are above.
    let new = |p: &&Problem| p.file != manifest::FILE || p.line == 0;
    for p in report.problems.iter().filter(new) {
        if !graph.deprecated.contains(&p.text) {
            println!("  {}", problem_line(p));
        }
    }
    if report.errors() > 0 {
        println!("FAILED  {} errors", report.errors());
        return Ok(false);
    }
    println!(
        "OK. This checks syntax, imports and a part of the logic, not types. For types run `npx tsc --noEmit -p <folder>`."
    );
    Ok(true)
}

fn signed(fingerprint: Option<&str>) -> String {
    match fingerprint {
        Some(key) => format!("signed with key {}", signing::short(key)),
        None => "not signed".into(),
    }
}

/// The short form, which the user sees on the card, and the whole one.
fn signer_line(signer: Option<&Signer>) -> String {
    let key = signer.map(Signer::fingerprint);
    match &key {
        Some(whole) => format!("{} (sha256 {whole})", signed(Some(whole))),
        None => signed(None),
    }
}

fn keygen(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &[])?;
    args.known(&[])?;
    let path = one_path(&args, "file for the key")?;
    let key = SecretKey::create(&path).map_err(|e| format!("{e:#}"))?;
    println!("{}", path.display());
    println!("signer  {}", signer_line(Some(&key.signer())));
    println!(
        "Keep a copy in a safe place, and never in the folder of a space. Without this file no update keeps its data. Who has it can publish updates in your name."
    );
    Ok(true)
}

fn pack(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &["-o", "--out", "--key"])?;
    args.known(&["-o", "--out", "--key"])?;
    let folder = one_path(&args, "folder")?;
    let out = args.value("-o").or(args.value("--out")).map(PathBuf::from);
    let key = match args.value("--key") {
        Some(file) => Some(SecretKey::load(Path::new(file)).map_err(|e| format!("{e:#}"))?),
        None => None,
    };
    let packed =
        package::pack_with(&folder, out.as_deref(), key.as_ref()).map_err(|e| format!("{e:#}"))?;
    println!("{}", packed.path.display());
    println!(
        "{} files, {} bytes, packed to {} bytes",
        packed.files, packed.bytes, packed.size
    );
    println!("sha256 {}", packed.sha256);
    println!("signer {}", signer_line(packed.signer.as_ref()));
    if !packed.skipped.is_empty() {
        println!("left out: {}", packed.skipped.join(", "));
    }
    Ok(true)
}

fn verify(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &[])?;
    let path = one_path(&args, "package")?;
    match package::open(&path) {
        Ok(bundle) => {
            let manifest = bundle.manifest().map_err(|e| format!("{e:#}"))?;
            let Bundle::Package { files, .. } = &bundle else {
                unreachable!()
            };
            println!(
                "OK  {} {} ({}), {} files",
                manifest.space.name,
                manifest.space.version,
                manifest.space.id,
                files.len()
            );
            println!("signer  {}", signer_line(bundle.signer()));
            Ok(true)
        }
        Err(e) => {
            println!("FAILED  {e:#}");
            Ok(false)
        }
    }
}

fn unpack(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &[])?;
    let [package, dest] = args.positional.as_slice() else {
        return Err("give a package and a folder".into());
    };
    let n = package::unpack(Path::new(package), Path::new(dest)).map_err(|e| format!("{e:#}"))?;
    println!("{n} files in {dest}");
    Ok(true)
}

fn new(raw: &[String]) -> Result<bool, String> {
    let args = Args::parse(raw, &["--template"])?;
    args.known(&["--template"])?;
    let folder = one_path(&args, "folder")?;
    let template = args.value("--template").unwrap_or("a2ui");
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "space".into());
    let id = workshop::new_id(&template::slug(&name)).map_err(|e| e.to_string())?;
    let files = template::files(template, &id, &name)?;
    if folder.exists()
        && std::fs::read_dir(&folder)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Err(format!("{} exists and is not empty", folder.display()));
    }
    for (rel, text) in files {
        let path = folder.join(rel);
        std::fs::create_dir_all(path.parent().unwrap_or(&folder)).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    println!("{} ({template})", folder.display());
    println!("run:    spaces-cli run {}", folder.display());
    println!(
        "types:  npx -p typescript tsc --noEmit -p {}",
        folder.display()
    );
    Ok(true)
}
