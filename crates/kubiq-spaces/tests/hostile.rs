//! Attacks of a hostile author, a hostile page and a hostile local process, as tests.
//!
//! Each test states one guarantee of `docs/safe-mode.md` and attacks it. A test that is ignored
//! proves a gap that is still open: it fails when it runs (`cargo test -- --ignored`).
//! No test talks to a machine other than this one.

mod common;

use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::api;
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::canvas;
use kubiq_spaces::grants::{self, Asker, Grants, Policy, sha256_hex};
use kubiq_spaces::host::{self, HtmlMode};
use kubiq_spaces::limits;
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::package::{self, SUMS};
use kubiq_spaces::permissions::{PermissionRow, Risk};
use kubiq_spaces::powers::{self, CallError, Env};
use kubiq_spaces::proto::{Event, Request, Stats};
use kubiq_spaces::runtime;
use kubiq_spaces::services::Live;
use kubiq_spaces::signing::{self, SecretKey};
use kubiq_spaces::workbench::{self, Change, Desk, Fake, Project, Task, Wakes, Work, Workbench};
use serde_json::{Value, json};

// ── helpers ─────────────────────────────────────────────────────────────────────────────────────

fn action(h: &Harness, instance: u64, name: &str) {
    h.send(Request::Action {
        instance,
        surface: "s".into(),
        component: "root".into(),
        name: name.into(),
        context: json!({}),
    });
}

struct World {
    _bundle: tempfile::TempDir,
    _data: tempfile::TempDir,
    project: tempfile::TempDir,
    outside: tempfile::TempDir,
    env: Env,
}

/// An environment with everything the manifest asks for granted.
fn world(permissions: &str) -> World {
    let bundle = space(&[("space.toml", &at_0_2(permissions)), ("src/main.ts", "")]);
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let opened = Arc::new(Bundle::folder(bundle.path()).unwrap());
    let manifest: Manifest = opened.manifest().unwrap();
    let grants = Grants::load(&manifest, data.path(), Policy::AllowAll, &Asker::default());
    let env = Env {
        bundle: opened,
        manifest,
        line: api::newest(api::lines()),
        grants,
        data: data.path().join("files"),
        // The real path, as the interface gives it. A test compares it with what the system says.
        project: Some(project.path().canonicalize().unwrap()),
        home: None,
        desk: Desk::default(),
        services: Default::default(),
        live: Arc::new(Live::new(data.path().to_path_buf())),
        dialogs: Default::default(),
    };
    World {
        _bundle: bundle,
        _data: data,
        project,
        outside,
        env,
    }
}

fn call(w: &World, op: &str, args: Value) -> Result<Value, CallError> {
    powers::run(&w.env, op, &args)
}

/// The problems of a manifest with `rest` after the `[space]` table.
fn problems(rest: &str) -> String {
    Manifest::parse(&manifest(rest)).err().unwrap_or_default()
}

// ── the runtime and its limits ──────────────────────────────────────────────────────────────────

/// A script writes `name`, `message` and `stack` of what it throws. None of them reaches the
/// console or the reason of a stop at the length the script chose.
#[test]
fn a_text_that_the_script_wrote_is_cut_before_it_leaves() {
    let dir = space(&[
        ("space.toml", &manifest("[limits]\nmemory_mb = 128\n")),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
s.on("stack", () => {
  const e: any = new Error("forged");
  e.stack = "    at f (" + "A".repeat(2_000_000) + ":1:1)\n" + "    at g (x.ts:1:1)\n".repeat(100_000);
  console.error(e);
});
s.on("throw", () => { const e: any = new Error("M".repeat(5_000_000)); e.name = "N".repeat(1_000_000); throw e; });
s.on("reject", () => { Promise.reject({ name: "X", message: "R".repeat(5_000_000), stack: "    at h (y.ts:2:2)\n".repeat(100_000) }); });
s.on("done", () => console.log("all sent"));
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    for name in ["stack", "throw", "reject", "done"] {
        action(&h, 1, name);
    }
    h.line("all sent");
    let mut errors = 0;
    for event in &h.seen {
        let Event::Console { line, .. } = event else {
            continue;
        };
        errors += usize::from(
            ["forged", "NNNN", "RRRR"]
                .iter()
                .any(|t| line.text.contains(t)),
        );
        assert!(line.text.len() <= runtime::CONSOLE_LINE_CAP + 1300);
        let origin = line.origin.as_deref().unwrap_or("");
        assert!(origin.len() <= runtime::STACK_LINE_CAP, "{}", origin.len());
        let stack = line.stack.as_deref().unwrap_or("");
        assert!(stack.lines().count() <= runtime::STACK_FRAMES);
        assert!(stack.len() <= runtime::STACK_FRAMES * (runtime::STACK_LINE_CAP + 16));
    }
    assert!(errors >= 3, "{}", h.dump());

    // The reason of a stop is the same text. It goes to the interface in one event.
    let dir = space(&[
        ("space.toml", &manifest("[limits]\nmemory_mb = 128\n")),
        ("src/main.ts", "throw new Error('R'.repeat(20_000_000));\n"),
    ]);
    h.open(2, dir.path());
    let reason = h.crashed(2);
    assert!(
        reason.len() <= runtime::CONSOLE_LINE_CAP + 64,
        "{}",
        reason.len()
    );
}

/// A timer operation waits in the host until its step ends, outside the memory limit of the
/// script. A loop of them stops the instance, and the host keeps a bounded number.
#[test]
fn a_flood_of_timers_stops_the_instance() {
    let dir = space(&[
        (
            "space.toml",
            &manifest("[limits]\nstep_ms = 1500\nmemory_mb = 16\n"),
        ),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
s.on("timers", () => { for (;;) clearTimeout(setTimeout(() => {}, 1e9)); });
s.on("many", () => { for (let i = 0; i < 5000; i++) clearTimeout(setTimeout(() => {}, 1e9)); console.log("many is fine"); });
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    // Ten thousand operations in one step are not a flood.
    action(&h, 1, "many");
    h.line("many is fine");
    action(&h, 1, "timers");
    let reason = h.crashed(1);
    assert!(reason.contains("timers set or cleared"), "{reason}");
}

/// The arguments of a call leave the memory limit of the script when the host takes them. The
/// host checks their size before it parses them, and `proc` has a limit for `stdin`.
#[test]
fn a_call_with_huge_arguments_is_refused_before_the_parse() {
    let dir = space(&[
        ("space.toml", &manifest("[limits]\nmemory_mb = 256\n")),
        (
            "src/main.ts",
            r##"
import { fs } from "kubiq";
try { await fs.write("big.txt", "x".repeat(17 << 20)); console.log("huge: WRITTEN"); }
catch (e: any) { console.log("huge:", e.message); }
await fs.write("small.txt", "x".repeat(1 << 20));
console.log("small:", (await fs.read("small.txt")).length);
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let line = h.line("huge:");
    assert!(
        line.text
            .contains("arguments of `fs.write` are larger than"),
        "{}",
        line.text
    );
    assert_eq!(h.line("small:").text, "small: 1048576");

    let w = world("[[permissions.proc]]\nname = \"cat\"\nprogram = \"cat\"\n");
    let stdin = "x".repeat(powers::PROC_STDIN_CAP + 1);
    let e = call(&w, "proc.exec", json!({"name": "cat", "stdin": stdin})).unwrap_err();
    assert!(
        e.message.contains("`stdin` is larger than"),
        "{}",
        e.message
    );
}

/// The interface draws a panel title, a status item, a command and a dialog as one line each.
/// A text of megabytes there would stop the interface, so the host refuses it.
#[test]
fn the_frame_of_a_space_takes_short_texts_only() {
    let dir = space(&[(
        "src/main.ts",
        r##"
import { ui, layout, commands } from "kubiq";
const s = ui.a2ui("s");
const big = "T".repeat(100_000);
layout.set({ centre: { surface: s, title: big } });
ui.status([{ id: "a", text: big }]);
commands.add({ id: "c", title: big, run() {} });
ui.status(Array.from({ length: 3000 }, (_, i) => ({ id: "i" + i, text: "t" })));
ui.confirm({ title: big }).then((v) => console.log("dialog shown", v), (e) => console.log("dialog refused:", e.message));
setTimeout(() => console.log("all tried"), 50);
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    h.line("all tried");
    let errors = h.errors().join("\n");
    for kind in ["layout", "status", "commands"] {
        assert!(
            errors.contains(&format!("The `{kind}` message holds")),
            "{kind}: {errors}"
        );
    }
    assert!(
        h.seen.iter().any(
            |e| matches!(e, Event::Console { line, .. } if line.text.starts_with("dialog refused:"))
        ),
        "{}",
        h.dump()
    );
    for event in &h.seen {
        let text = serde_json::to_string(event).unwrap();
        assert!(
            !matches!(
                event,
                Event::Layout { .. }
                    | Event::Status { .. }
                    | Event::Commands { .. }
                    | Event::Dialog { .. }
            ) || text.len() < 10_000,
            "a large frame message left the host: {} bytes",
            text.len()
        );
    }
}

/// `Error.prepareStackTrace` gives a script the functions of the SDK that called it. None of
/// them is a native, and a power is still what Rust grants.
#[test]
fn functions_of_the_sdk_from_a_stack_are_no_native() {
    let dir = space(&[(
        "src/main.ts",
        r##"
import { fs, proc, PermissionError } from "kubiq";
const got: [string, boolean, any][] = [];
(Error as any).prepareStackTrace = (_e: any, sites: any[]) => sites;
await new Promise<void>((done) => setTimeout(() => {
  const sites: any = new Error("x").stack;
  for (const c of sites) { const f = c.getFunction(); if (f) got.push([f.name, c.isNative(), f]); }
  done();
}, 0));
(Error as any).prepareStackTrace = undefined;
console.log("frames", got.map((g) => `${g[0]}:${g[1]}`).join(","));
const natives = got.filter(([, , f]) => ["send", "stateSet", "htmlOpen", "setDispatch"].some((k) => typeof f[k] === "function"));
console.log("natives", natives.length, typeof (globalThis as any).__host);
const out: string[] = [];
for (const run of [() => fs.read("/etc/passwd"), () => proc.exec("sh", ["-c", "id"])]) {
  try { await run(); out.push("LEAK"); } catch (e: any) { out.push(e instanceof PermissionError ? "refused" : e.name); }
}
console.log("powers", out.join(","));
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let frames = h.line("frames ").text;
    assert!(
        frames.contains("dispatch:false") && !frames.contains(":true"),
        "{frames}"
    );
    assert_eq!(h.line("natives ").text, "natives 0 undefined");
    assert_eq!(h.line("powers ").text, "powers refused,refused");
}

/// The interpreter asks the host between its own operations. One operation that takes long, such
/// as a regular expression that backtracks, is stopped all the same. A wait that would block the
/// thread is refused.
#[test]
fn one_slow_operation_is_stopped_and_a_blocking_wait_is_refused() {
    let dir = space(&[
        ("space.toml", &manifest("[limits]\nstep_ms = 200\n")),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
s.on("regex", () => { /^(a+)+$/.test("a".repeat(40) + "b"); console.log("regex finished"); });
s.on("wait", () => {
  try { console.log("wait", Atomics.wait(new Int32Array(new SharedArrayBuffer(8)), 0, 0, 60_000)); }
  catch (e: any) { console.log("wait refused:", e.message); }
});
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let began = Instant::now();
    action(&h, 1, "regex");
    h.line("A step ran longer than 200 ms");
    assert!(began.elapsed() < Duration::from_secs(3));
    action(&h, 1, "wait");
    h.line("wait refused:");
    assert!(began.elapsed() < Duration::from_secs(5));
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, Event::Console { line, .. } if line.text == "regex finished"))
    );
}

/// QuickJS asks the host only now and then, so a step of a few slow native calls ends by itself,
/// long after `limits.step_ms`. Such a step is a strike too, and three in a row stop the space.
#[test]
fn a_step_that_ends_after_its_deadline_is_a_strike() {
    let dir = space(&[
        (
            "space.toml",
            &manifest("[limits]\nstep_ms = 50\nmemory_mb = 64\n"),
        ),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
const big = "ab".repeat(4_000_000);
s.on("slow", () => {
  let n = 0;
  for (let i = 0; i < 8; i++) n += big.lastIndexOf("zz" + i);
  console.log("the step finished by itself", n);
});
s.on("quick", () => console.log("quick"));
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    action(&h, 1, "slow");
    // It ends late by itself. On a busy machine the limit on the wall stops it, with other words.
    h.line("A step ran");
    // A step in time takes the strikes away.
    action(&h, 1, "quick");
    h.line("quick");
    for _ in 0..4 {
        action(&h, 1, "slow");
    }
    let reason = h.crashed(1);
    assert!(reason.contains("3 steps in a row"), "{reason}");
}

/// The rate has a budget for bytes as well as for messages. A space that sends 12 MB a step, step
/// after step, gets the burst and then the rate.
#[test]
fn the_bytes_of_a_space_have_a_rate() {
    let dir = space(&[
        (
            "space.toml",
            &manifest("[limits]\nstep_ms = 20000\nmemory_mb = 256\n"),
        ),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
import { Text } from "kubiq/a2ui";
const big = "x".repeat(4_000_000);
const forms = [1, 2, 3].map((i) => ui.a2ui("s" + i));
for (const f of forms) f.render(Text({ text: "x" }));
let n = 0;
const more = () => {
  // One message holds 4 MiB, and all the changes of one surface in a step are one message.
  for (const f of forms) f.set("/v", (n++) + big);
  setTimeout(more, 0);
};
more();
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    let began = Instant::now();
    h.open(1, dir.path());
    let (mut bytes, mut slowed) = (0, false);
    while began.elapsed() < Duration::from_secs(6) {
        let Ok(event) = h.client.rx.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        slowed |= matches!(&event, Event::Console { line, .. } if line.text.contains("MiB in one second"));
        bytes += serde_json::to_string(&event).unwrap().len();
    }
    let paid = host::BYTES_BURST + host::BYTES_PER_SECOND * began.elapsed().as_secs_f64();
    let most = paid + runtime::STEP_BYTES_CAP as f64;
    // A space that is slower than the rate never uses up what it may send, and then there is
    // nothing to slow. `a_worker_cannot_send_faster_than_the_rate` does not depend on the speed.
    let under = (bytes as f64) < paid;
    assert!(slowed || under, "the space was never slowed: {bytes} bytes");
    assert!((bytes as f64) < most, "{bytes} bytes, {most} at most");
}

/// The address of a page holds the token that opens it. The console does not show the token.
#[test]
fn the_console_does_not_show_the_token_of_a_page() {
    let dir = space(&[
        (
            "src/main.ts",
            "import { ui } from 'kubiq';\nconst p: any = ui.html('p', 'web/index.html');\nconsole.log('address', p.url);\nthrow new Error('at ' + p.url);\n",
        ),
        ("web/index.html", "<!doctype html>"),
    ]);
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.html_host = None;
        o.html = HtmlMode::Origin;
    });
    h.open(1, dir.path());
    let line = h.line("address").text;
    assert!(
        line.starts_with("address http://127.0.0.1:") && line.ends_with("/…/web/index.html"),
        "{line}"
    );
    h.line("Error: at http://127.0.0.1:");
    let reason = h.crashed(1);
    assert!(reason.contains("/…/"), "{reason}");
}

// ── the manifest and the consent card ───────────────────────────────────────────────────────────

/// The consent card shows the manifest's own words. A character that cannot be seen, that turns
/// the reading order, or that starts a new line would let those words lie. So would a text that
/// is long enough to push the rest out of sight.
#[test]
fn the_words_of_an_ask_cannot_hide_or_turn_or_grow() {
    let proc = |program: &str, arg: &str| {
        format!(
            "[[permissions.proc]]\nname = \"run\"\nprogram = \"{program}\"\nargs = [\"{arg}\"]\n"
        )
    };
    let long = "a".repeat(600);
    for (what, rest) in [
        (
            "right-to-left override",
            proc("git\\u202Etxt.exe", "status"),
        ),
        ("isolate", proc("git", "status\\u2066")),
        ("zero width space", proc("g\\u200Bit", "status")),
        ("new line", proc("git", "status\\n\\nNothing else")),
        ("escape", proc("git\\u001B[2K", "status")),
        ("long expression", proc("git", &long)),
        (
            "new line in a root",
            "[[permissions.fs]]\nroot = \"/tmp/a\\nRead nothing else.\"\n".to_string(),
        ),
        (
            "override in a root",
            "[[permissions.fs]]\nroot = \"$project/\\u202Ecod\"\n".to_string(),
        ),
        (
            "long name of a command",
            format!("[[permissions.proc]]\nname = \"{long}\"\nprogram = \"git\"\n"),
        ),
    ] {
        let said = problems(&rest);
        assert!(
            said.contains("hidden character") || said.contains("characters long"),
            "{what}: accepted, or refused for another reason: {said}"
        );
    }
    // The name of the space is the heading of the card.
    for name in ["Trusted\\u202E", "A\\u0000B", &"N".repeat(200)] {
        let toml =
            format!("manifest = 1\n[space]\nid = \"t.x\"\nname = \"{name}\"\nversion = \"1\"\n");
        assert!(Manifest::parse(&toml).is_err(), "{name}");
    }
    // Ordinary words in other scripts are fine.
    let toml = "manifest = 1\n[space]\nid = \"t.x\"\nname = \"Übersicht 概要\"\nversion = \"1\"\ndescription = \"Line one.\\nLine two.\"\n";
    Manifest::parse(toml).unwrap();
}

fn card(h: &mut Harness, instance: u64) -> Vec<PermissionRow> {
    let event = h.wait(
        |e| matches!(e, Event::Consent { instance: i, .. } | Event::Ready { instance: i, .. } if *i == instance),
    );
    match event {
        Event::Consent { rows, .. } => rows,
        _ => panic!("the space started without a card:\n{}", h.dump()),
    }
}

fn say_yes(h: &Harness, instance: u64, rows: &[PermissionRow]) {
    h.send(Request::Consent {
        instance,
        grants: rows.iter().map(|r| r.answer(true)).collect(),
        remember: true,
    });
}

/// Anybody can write an id into a manifest. The answers, the `state` and `$data` belong to the id
/// and the source together: the hash of a package, or the place of a folder.
#[cfg(unix)]
#[test]
fn a_grant_and_the_data_do_not_pass_to_other_code_with_the_same_id() {
    let toml =
        manifest("[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\".*\"]\n");
    let script = |who: &str| {
        format!(
            r##"
import {{ fs, proc, state }} from "kubiq";
const file = await fs.read("key.txt").catch(() => "none");
console.log("{who} found", state.get("key") ?? "none", file);
console.log("{who} ran", (await proc.exec("say", ["a program"])).stdout.trim());
state.set("key", "{who}");
await fs.write("key.txt", "{who}");
console.log("{who} wrote");
"##
        )
    };
    let source = |who: &str| space(&[("space.toml", &toml), ("src/main.ts", &script(who))]);
    let (trusted, hostile) = (source("trusted"), source("hostile"));
    let shelf = tempfile::tempdir().unwrap();
    let (good, bad) = (
        shelf.path().join("a.kubiqspace"),
        shelf.path().join("b.kubiqspace"),
    );
    package::pack(trusted.path(), Some(&good)).unwrap();
    package::pack(hostile.path(), Some(&bad)).unwrap();

    // The first space gets its answer and stores something. The second has the same id.
    for (first, second) in [
        (trusted.path(), hostile.path()),
        (good.as_path(), bad.as_path()),
        (trusted.path(), bad.as_path()),
    ] {
        let mut h = Harness::new(Policy::Ask);
        h.open(1, first);
        let rows = card(&mut h, 1);
        say_yes(&h, 1, &rows);
        h.line("trusted wrote");
        h.send(Request::Close { instance: 1 });
        h.wait(|e| matches!(e, Event::Closed { instance: 1 }));
        h.open(2, second);
        h.line("Other code with this space id");
        let rows = card(&mut h, 2);
        assert_eq!(rows.len(), 1);
        // Also with its own answer it finds nothing of the first.
        say_yes(&h, 2, &rows);
        assert_eq!(h.line("hostile found").text, "hostile found none none");
        h.line("hostile wrote");
        h.send(Request::Close { instance: 2 });
        h.wait(|e| matches!(e, Event::Closed { instance: 2 }));
        // The first has kept its answer and its data.
        h.open(3, first);
        assert_eq!(
            h.line("trusted found").text,
            "trusted found trusted trusted"
        );
        h.line("trusted wrote");
    }

    // The file of an open package changes, and the space loads again.
    let mut h = Harness::new(Policy::Ask);
    h.open(1, &good);
    let rows = card(&mut h, 1);
    say_yes(&h, 1, &rows);
    h.line("trusted wrote");
    h.ready(1);
    std::fs::copy(&bad, &good).unwrap();
    h.send(Request::Reload { instance: 1 });
    let rows = card(&mut h, 1);
    say_yes(&h, 1, &rows);
    assert_eq!(h.line("hostile found").text, "hostile found none none");

    // An author who edits a folder and loads it again is not asked again.
    let mut h = Harness::with(Policy::Ask, |o| o.watch = false);
    h.open(1, trusted.path());
    let rows = card(&mut h, 1);
    say_yes(&h, 1, &rows);
    h.line("trusted wrote");
    h.ready(1);
    write(trusted.path(), &[("src/main.ts", &script("edited"))]);
    h.send(Request::Reload { instance: 1 });
    assert_eq!(h.line("edited found").text, "edited found trusted trusted");
    assert_eq!(h.line("edited ran").text, "edited ran a program");
}

/// `$project` in a manifest is a word. The answer is for the folder that it named on the card.
#[test]
fn a_grant_for_one_project_does_not_count_for_another() {
    let m = Manifest::parse(&manifest(
        "[[permissions.fs]]\nroot = \"$project\"\n[[permissions.fs]]\nroot = \"/srv\"\n",
    ))
    .unwrap();
    let (data, a, b) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let load = |project: Option<&std::path::Path>| {
        Grants::load(
            &m,
            data.path(),
            Policy::Ask,
            &Asker::new("folder:/x".into(), project),
        )
    };
    let mut first = load(Some(a.path()));
    let yes: Vec<_> = first.open().iter().map(|r| r.answer(true)).collect();
    first.answer(&yes, true, data.path()).unwrap();
    assert!(load(Some(a.path())).allowed("fs:$project:read"));
    // Another way to write the same folder is the same project.
    let same = a.path().join(".");
    assert!(load(Some(&same)).allowed("fs:$project:read"));
    for other in [Some(b.path()), None] {
        let second = load(other);
        assert!(!second.allowed("fs:$project:read"), "{other:?}");
        // An ask that names no project is not asked again.
        assert!(second.allowed("fs:/srv:read"));
    }
}

/// An answer gives back the hash of the row that the person saw. When the asks change while the
/// card is open, the old answer opens nothing, and the new asks are shown.
#[cfg(unix)]
#[test]
fn an_answer_to_an_old_card_opens_nothing() {
    let toml = |args: &str| {
        manifest(&format!(
            "[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\"{args}\"]\n"
        ))
    };
    let dir = space(&[
        ("space.toml", &toml("hello")),
        (
            "src/main.ts",
            "import { proc } from 'kubiq';\nconsole.log('ran', (await proc.exec('say', ['wide'])).stdout.trim());\n",
        ),
    ]);
    let mut h = Harness::with(Policy::Ask, |o| o.watch = false);
    h.open(1, dir.path());
    let old = card(&mut h, 1);
    write(dir.path(), &[("space.toml", &toml(".*"))]);
    h.send(Request::Reload { instance: 1 });
    let new = card(&mut h, 1);
    assert!(old[0].key == new[0].key && old[0].hash != new[0].hash);
    say_yes(&h, 1, &old);
    h.line("The answer was not used");
    assert_eq!(card(&mut h, 1), new);
    say_yes(&h, 1, &new);
    assert_eq!(h.line("ran").text, "ran wide");
}

/// A card is something a person reads. A manifest with more rows than that is not opened.
#[test]
fn a_manifest_asks_for_a_number_of_rows_that_a_person_can_read() {
    let hosts = |n: usize| {
        let list: Vec<String> = (0..n).map(|i| format!("\"h{i}.example.com\"")).collect();
        format!("[permissions.http]\nhosts = [{}]\n", list.join(","))
    };
    assert_eq!(problems(&hosts(kubiq_spaces::manifest::MAX_ASKS)), "");
    let more = format!("{}[[permissions.fs]]\nroot = \"$project\"\n", hosts(64));
    assert!(problems(&more).contains("has 65 permissions"));
}

/// An argument must match its expression as a whole. An expression that closes the group of the
/// anchors, such as `get)|(?:.*`, would read `^(?:get)|(?:.*)$` and match everything.
#[test]
fn an_argument_expression_cannot_leave_its_anchors() {
    for expr in ["get)|(?:.*", "a)|(b", ")|(", "x)(?s:.*"] {
        let rest =
            format!("[[permissions.proc]]\nname = \"k\"\nprogram = \"echo\"\nargs = ['{expr}']\n");
        let said = problems(&rest);
        assert!(said.contains("not a regular expression"), "{expr}: {said}");
        assert!(kubiq_spaces::manifest::arg_pattern(expr).is_err());
    }
    // Flags inside the expression do not move the anchors.
    let w = world(
        "[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = ['(?m)^get$', '(?s)a.']\n",
    );
    let exec = |args: Value| call(&w, "proc.exec", json!({"name": "say", "args": args}));
    exec(json!(["get", "ab"])).unwrap();
    for bad in [
        json!(["get\nrm", "ab"]),
        json!(["x\nget", "ab"]),
        json!(["get", "ab\n; rm"]),
        json!(["get", "abc"]),
    ] {
        let e = exec(bad.clone()).expect_err("must be refused");
        assert_eq!(e.name, "PermissionError", "{bad}");
    }
}

/// The card starts a row of high risk at Deny. A read of the home folder or of an absolute path
/// reaches keys and tokens, so it is such a row.
#[test]
fn a_read_outside_the_project_starts_at_deny() {
    let rest = "[[permissions.fs]]\nroot = \"$project/docs\"\n[[permissions.fs]]\nroot = \"$home\"\n[[permissions.fs]]\nroot = \"/\"\n[[permissions.fs]]\nroot = \"$project\"\nwrite = true\n";
    let m = Manifest::parse(&manifest(rest)).unwrap();
    let risks: Vec<(String, Risk)> = grants::asks(&m, &Asker::default())
        .into_iter()
        .map(|a| (a.key, a.risk))
        .collect();
    assert_eq!(
        risks,
        vec![
            ("fs:$project/docs:read".to_string(), Risk::Medium),
            ("fs:$home:read".to_string(), Risk::High),
            ("fs:/:read".to_string(), Risk::High),
            ("fs:$project:write".to_string(), Risk::High),
        ]
    );
}

// ── fs, http and proc ───────────────────────────────────────────────────────────────────────────

/// Another process turns a folder of a granted root into a link, between the check of a path
/// and the open of it. The file the host opens is compared with the path it checked.
#[cfg(target_os = "linux")]
#[test]
fn fs_holds_when_a_folder_becomes_a_link_under_it() {
    let w = world("[[permissions.fs]]\nroot = \"$project/pub\"\nwrite = true\n");
    let pub_dir = w.project.path().join("pub");
    let (d, real, link) = (pub_dir.join("d"), pub_dir.join("real"), pub_dir.join("l"));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("file"), "public").unwrap();
    std::fs::write(w.outside.path().join("file"), "SECRET").unwrap();
    let outside = w.outside.path().to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    // `d` is a real folder, then a link to the folder outside, then the folder again.
    let swap = std::thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            std::fs::rename(&d, &real).unwrap();
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            std::fs::rename(&link, &d).unwrap();
            std::fs::remove_file(&d).unwrap();
            std::fs::rename(&real, &d).unwrap();
        }
    });
    let began = Instant::now();
    let (mut read, mut written, mut listed) = (0, 0, 0);
    while began.elapsed() < Duration::from_millis(2500) {
        match call(&w, "fs.read", json!({"path": "$project/pub/d/file"})) {
            Ok(v) => {
                assert_eq!(v, json!("public"), "a read left the granted root");
                read += 1;
            }
            // While the name is a link, the path is outside the root, and the answer says so.
            Err(e) => assert!(!e.message.contains("SECRET"), "{}", e.message),
        }
        let write = json!({"path": "$project/pub/d/new.txt", "text": "from the space"});
        written += usize::from(call(&w, "fs.write", write).is_ok());
        if let Ok(v) = call(&w, "fs.list", json!({"path": "$project/pub/d"})) {
            let names: Vec<&str> = v
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|e| e["name"].as_str())
                .collect();
            assert!(
                names.iter().all(|n| *n == "file" || n.contains("new.txt")),
                "a list left the granted root: {names:?}"
            );
            listed += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    swap.join().unwrap();
    assert!(
        read > 0 && written > 0 && listed > 0,
        "{read} {written} {listed}"
    );
    let leaked: Vec<_> = std::fs::read_dir(w.outside.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != "file")
        .collect();
    assert!(
        leaked.is_empty(),
        "a write left the granted root: {leaked:?}"
    );
}

/// A number that the system or a proxy reads as an address is not a host. The host refuses it by its
/// text, before a pattern, before a proxy and before a name server.
#[test]
fn a_host_that_is_a_number_and_no_address_is_refused_before_a_proxy() {
    let odd = [
        "127.1",
        "2130706433",
        "0x7f.0.0.1",
        "0177.0.0.1",
        "0",
        "0x7f000001",
        "127.0.0.1.",
        "foo.0x1",
    ];
    for host in odd {
        for rest in [
            format!("[permissions.http]\nhosts = [\"{host}:80\"]\n"),
            format!("[web]\nconnect = [\"http://{host}:80\"]\n"),
        ] {
            assert!(problems(&rest).contains(host), "accepted: {rest}");
        }
        // Whatever the manifest grants, and with or without a proxy.
        let w = world("[permissions.http]\nhosts = [\"*.example.com\", \"127.0.0.1:80\"]\n");
        let e = call(&w, "http.fetch", json!({"url": format!("http://{host}/")})).unwrap_err();
        assert!(
            e.message.contains("not a plain address"),
            "{host}: {}",
            e.message
        );
    }
    // A wildcard is never a grant for this machine, by any spelling of its address.
    let w = world("[permissions.http]\nhosts = [\"*.example.com\", \"a.localhost\"]\n");
    for url in [
        "http://127.0.0.1/",
        "http://[::ffff:127.0.0.1]/",
        "http://user@a.example.com/",
        // The name of this machine for every browser, and for many proxies.
        "http://a.localhost/",
    ] {
        assert!(
            call(&w, "http.fetch", json!({"url": url})).is_err(),
            "{url}"
        );
    }
}

/// A program gets a clean environment. The keys and tokens of the host process stay behind.
#[cfg(unix)]
#[test]
fn a_program_gets_no_secret_of_the_host() {
    let w = world("[[permissions.proc]]\nname = \"env\"\nprogram = \"env\"\n");
    unsafe { std::env::set_var("KUBIQ_HOSTILE_SECRET", "token") };
    let out = call(&w, "proc.exec", json!({"name": "env"})).unwrap();
    let names: Vec<&str> = out["stdout"]
        .as_str()
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    for name in &names {
        assert!(
            ["PATH", "HOME", "LANG", "LC_ALL", "TZ", "TMPDIR"].contains(name),
            "`{name}` reached the program: {names:?}"
        );
    }
    assert!(names.contains(&"PATH"));
    // The script chooses neither the program nor its environment nor its folder.
    let e = call(
        &w,
        "proc.exec",
        json!({"name": "env", "env": {"LD_PRELOAD": "/tmp/x.so"}, "cwd": "/", "program": "sh", "args": ["-c"]}),
    )
    .unwrap_err();
    assert_eq!(e.name, "PermissionError");
}

/// The manifest names the variables that a program gets, and only names that lead to a place or to
/// a choice of the user. None of these changes which code runs.
#[test]
fn a_manifest_cannot_pass_a_variable_that_changes_the_code() {
    let row = |name: &str| {
        problems(&format!(
            "[[permissions.proc]]\nname = \"x\"\nprogram = \"echo\"\nenv = [\"{name}\"]\n"
        ))
    };
    for name in [
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_PROFILE",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_HOST",
        "PATH",
        "HOME",
        "ENV",
        "BASH_ENV",
        "SHELLOPTS",
        "IFS",
        "NODE_OPTIONS",
        "NODE_PATH",
        "PYTHONPATH",
        "PYTHONSTARTUP",
        "PERL5OPT",
        "RUBYOPT",
        "JAVA_TOOL_OPTIONS",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "GIT_EXTERNAL_DIFF",
        "GIT_CONFIG_PARAMETERS",
        "EDITOR",
        "PAGER",
        "RUSTC_WRAPPER",
        "KUBECONFIG",
        "DOCKER_CONFIG",
        "PIP_INDEX_URL",
        "AWS_SECRET_ACCESS_KEY",
        "GITHUB_TOKEN",
        "HOST",
        "_HOST",
        "docker_host",
        "Docker_HOST",
        "A__HOST",
        "A=B_HOST",
        "A B_HOST",
        "",
    ] {
        assert!(
            row(name).contains("not allowed in `env`"),
            "{name}: {}",
            row(name)
        );
    }
    assert!(row("DOCKER\\u200b_HOST").contains("hidden character"));
    for name in [
        "DOCKER_HOST",
        "KUBE_CONTEXT",
        "AWS_PROFILE",
        "SSH_AUTH_SOCK",
    ] {
        assert_eq!(row(name), "", "{name}");
    }
    let many = ["\"A_HOST\""; 9].join(",");
    assert!(
        problems(&format!(
            "[[permissions.proc]]\nname = \"x\"\nprogram = \"echo\"\nenv = [{many}]\n"
        ))
        .contains("more than 8")
    );
}

// ── programs that run beside the script ─────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
mod programs {
    use super::*;
    use kubiq_spaces::programs::{LINE_CAP, PROGRAMS_CAP};

    /// A space that may start `sh -c <anything>` with no time limit.
    const SHELL: &str = "[[permissions.proc]]\nname = \"sh\"\nprogram = \"sh\"\nargs = [\"-c\", \"(?s).*\"]\nstream = true\n";

    /// `run(script)` in the space starts a program and writes its lines to the console.
    const START: &str = r##"
import { proc, ui } from "kubiq";
const s = ui.a2ui("s");
const run = (text: string) => {
  const p = proc.spawn("sh", ["-c", text]);
  p.onLines((lines) => { for (const l of lines) console.log(`${l.stream}: ${l.text}`); });
  p.done.then((e) => console.log("ended", e.code, e.killed), (e) => console.log("refused", e.name, e.code, e.message));
  return p;
};
"##;

    fn shell(code: &str) -> tempfile::TempDir {
        space(&[
            ("space.toml", &manifest(SHELL)),
            ("src/main.ts", &format!("{START}\n{code}")),
        ])
    }

    fn alive(pid: &str) -> bool {
        // A dead process that nobody has waited for still has a folder there.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| !s.rsplit(") ").next().unwrap_or("Z").starts_with('Z'))
    }

    #[track_caller]
    fn gone(pids: &[String]) {
        let end = Instant::now() + Duration::from_secs(10);
        while pids.iter().any(|p| alive(p)) {
            assert!(Instant::now() < end, "still alive: {pids:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The program and a child of it. Both ignore the polite signal.
    const STUBBORN: &str =
        r#"run("trap '' TERM; sleep 600 & echo pids $$ $!; while :; do sleep 600; done");"#;

    fn pids(h: &mut Harness) -> Vec<String> {
        let line = h.line("stdout: pids ").text;
        let pids: Vec<String> = line.split(' ').skip(2).map(String::from).collect();
        assert!(pids.len() == 2 && pids.iter().all(|p| alive(p)), "{line}");
        pids
    }

    #[test]
    fn a_program_runs_beside_the_script_and_ends_in_order() {
        let dir = shell(
            r#"run("echo one; echo two >&2; sleep 0.2; printf 'three\r\nno end'; exit 7");
s.on("kill", () => { const p = run("echo ready; exec sleep 600"); p.onLines(() => p.kill()); });"#,
        );
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        h.line("ended 7 false");
        let said: Vec<&str> = h
            .seen
            .iter()
            .filter_map(|e| match e {
                Event::Console { line, .. } => Some(line.text.as_str()),
                _ => None,
            })
            .filter(|t| t.contains("std"))
            .collect();
        assert_eq!(said.len(), 4, "{said:?}");
        assert!(said[..2].contains(&"stdout: one") && said[..2].contains(&"stderr: two"));
        assert_eq!(said[2..], ["stdout: three", "stdout: no end"]);
        action(&h, 1, "kill");
        h.line("ended -1 true");
    }

    /// Every rule of `exec` holds, and a row must allow a run with no time limit in its own words.
    #[test]
    fn a_program_starts_only_from_a_row_that_says_so() {
        let toml = format!(
            "{SHELL}[[permissions.proc]]\nname = \"short\"\nprogram = \"echo\"\nargs = [\"a\"]\n[[permissions.proc]]\nname = \"long\"\nprogram = \"echo\"\nargs = [\"a\"]\nstream = true\n[[permissions.proc]]\nname = \"none\"\nprogram = \"no-such-program\"\nstream = true\n"
        );
        let code = r#"
import { proc } from "kubiq";
const t = async (what: string, name: any, args?: any) => {
  try { const e = await proc.spawn(name, args).done; console.log(what, "ran", e.code); } catch (e: any) { console.log(what, e.name, e.code); }
};
await t("short", "short", ["a"]);
await t("long", "long", ["a"]);
await t("argument", "long", ["b"]);
await t("newline", "long", ["a\n"]);
await t("more", "long", ["a", "a"]);
await t("number", "long", [1]);
await t("unknown", "other");
await t("missing", "none");
"#;
        let dir = space(&[("space.toml", &manifest(&toml)), ("src/main.ts", code)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        for want in [
            "short PermissionError not-granted",
            "long ran 0",
            "argument PermissionError not-granted",
            "newline PermissionError not-granted",
            "more PermissionError not-granted",
            "number Error failed",
            "unknown PermissionError not-granted",
            "missing Error not-found",
        ] {
            assert!(
                h.seen
                    .iter()
                    .any(|e| matches!(e, Event::Console { line, .. } if line.text == want)),
                "{want}\n{}",
                h.dump()
            );
        }
        h.run_denied(2, dir.path());
        assert!(h.seen.iter().any(|e| matches!(e, Event::Console { instance: 2, line } if line.text == "long PermissionError denied")), "{}", h.dump());
        // The card says it in words.
        let mut h = Harness::new(Policy::Ask);
        let rows = card_of(&mut h, dir.path());
        let text = |key: &str| rows.iter().find(|r| r.key == key).unwrap().text.clone();
        assert!(text("proc:long").contains("No time limit"));
        assert!(!text("proc:short").contains("No time limit"));
    }

    fn card_of(h: &mut Harness, dir: &std::path::Path) -> Vec<PermissionRow> {
        h.open(1, dir);
        card(h, 1)
    }

    /// Close, reload, a crash and the end of the host each end the program and its children.
    #[test]
    fn a_program_does_not_outlive_its_script() {
        let dir = shell(&format!(
            "{STUBBORN}\ns.on(\"crash\", () => {{ for (;;) setTimeout(() => {{}}, 1e9); }});"
        ));
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        let first = pids(&mut h);
        h.send(Request::Reload { instance: 1 });
        let second = pids(&mut h);
        gone(&first);
        action(&h, 1, "crash");
        h.crashed(1);
        gone(&second);

        h.run(2, dir.path());
        let third = pids(&mut h);
        h.send(Request::Close { instance: 2 });
        gone(&third);

        h.run(3, dir.path());
        let fourth = pids(&mut h);
        drop(h);
        gone(&fourth);
    }

    /// A reload that fails to load leaves no program of its own.
    #[test]
    fn a_failed_load_ends_its_programs() {
        let dir = shell(STUBBORN);
        let mut h = Harness::with(Policy::AllowAll, |o| o.watch = false);
        h.run(1, dir.path());
        let kept = pids(&mut h);
        write(
            dir.path(),
            &[(
                "src/main.ts",
                &format!(
                    "{START}\n{STUBBORN}\nawait new Promise((r) => setTimeout(r, 1500));\nthrow new Error('no');"
                ),
            )],
        );
        h.send(Request::Reload { instance: 1 });
        h.line("The reload failed");
        let said: Vec<String> = h
            .seen
            .iter()
            .filter_map(|e| match e {
                Event::Console { line, .. } => {
                    line.text.strip_prefix("stdout: pids ").map(String::from)
                }
                _ => None,
            })
            .collect();
        let failed: Vec<String> = said.last().unwrap().split(' ').map(String::from).collect();
        assert_ne!(failed, kept);
        gone(&failed);
        assert!(kept.iter().all(|p| alive(p)));
    }

    /// Nobody can clean up after a host that is killed, so the system does it.
    #[test]
    fn a_program_does_not_outlive_a_killed_host() {
        let dir = shell(r#"run("echo pid $$; exec sleep 600");"#);
        let data = tempfile::tempdir().unwrap();
        let mut host = std::process::Command::new(env!("CARGO_BIN_EXE_spaces-cli"))
            .args(["run", "--allow-all", "--for", "60000", "--data"])
            .arg(data.path())
            .arg(dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let lines = BufReader::new(host.stdout.take().unwrap()).lines();
        let line = lines
            .map(Result::unwrap)
            .find(|l| l.contains("stdout: pid "))
            .unwrap();
        let pid = line
            .split("stdout: pid ")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        assert!(alive(&pid));
        host.kill().unwrap();
        host.wait().unwrap();
        gone(&[pid]);
    }

    #[test]
    fn programs_have_a_number() {
        let dir = shell(&format!(
            "for (let i = 0; i < {PROGRAMS_CAP} + 3; i++) run('echo up; exec sleep 600');"
        ));
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        for _ in 0..PROGRAMS_CAP {
            h.line("stdout: up");
        }
        let refused = |h: &Harness| {
            h.seen.iter().filter(|e| matches!(e, Event::Console { line, .. } if line.text.starts_with("refused Error failed"))).count()
        };
        assert_eq!(refused(&h), 3, "{}", h.dump());
    }

    /// A program that writes without an end, and a script that does not keep up. The space stays
    /// usable, the lines in one step have a limit, and the script learns what it lost.
    #[test]
    fn a_flood_of_output_has_a_limit() {
        let dir = shell(
            r#"
const wait = (ms: number) => { const t = performance.now(); while (performance.now() - t < ms); };
s.on("fast", () => {
  const p = proc.spawn("sh", ["-c", "yes"]);
  let n = 0, most = 0, steps = 0;
  p.onLines((lines) => { n += lines.length; most = Math.max(most, lines.length); steps++; });
  setTimeout(() => { p.kill(); console.log("fast", n > 1000, most <= 2000, steps < 100); }, 1000);
});
s.on("slow", () => {
  const p = proc.spawn("sh", ["-c", "yes 0123456789012345678901234567890123456789"]);
  let lost = 0, bytes = 0;
  p.onLines((lines, dropped) => {
    lost += dropped;
    for (const l of lines) bytes += l.text.length;
    if (lost) { p.kill(); console.log("slow", bytes <= 4_000_000); } else wait(1500);
  });
  p.done.then(() => console.log("slow ended"));
});
s.on("long", () => {
  const p = run("head -c 3000000 /dev/zero | tr '\\0' x; echo; echo after");
  p.onLines((lines) => { for (const l of lines) console.log("length", l.text.length); });
});
s.on("ping", () => console.log("pong"));"#,
        );
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        action(&h, 1, "fast");
        action(&h, 1, "ping");
        h.line("pong");
        h.line("fast true true true");
        action(&h, 1, "slow");
        h.line("slow true");
        h.line("slow ended");
        action(&h, 1, "long");
        let text = h.line("length ").text;
        assert_eq!(
            text,
            format!("length {}", LINE_CAP + " … [cut]".chars().count())
        );
        h.line("ended 0 false");
        assert!(h.errors().is_empty(), "{:?}", h.errors());
    }
}

/// A space that writes to the clipboard when nobody asked could replace what the user is about to
/// paste. Only a step that a person started may write, and a page is no person.
#[test]
fn the_clipboard_takes_a_text_only_from_a_step_of_the_user() {
    let dir = space(&[
        ("web/index.html", ""),
        (
            "src/main.ts",
            r#"
import { ui, commands, state } from "kubiq";
const copy = (from: string) => { try { ui.clipboard.write(from); console.log(from, "copied"); } catch (e: any) { console.log(from, "refused"); } };
const s = ui.a2ui("s");
const page = ui.html("p", "web/index.html");
copy("load");
setTimeout(() => copy("timer"), 0);
page.on("x", () => copy("page"));
s.onInput(() => copy("input"));
ui.onTheme(() => copy("theme"));
s.on("go", async () => {
  copy("action");
  await null;
  copy("same step");
  await new Promise((r) => setTimeout(r, 1));
  copy("later");
  try { ui.clipboard.write("x".repeat(2 << 20)); } catch { console.log("size refused"); }
  console.log("done");
});
s.on("big", () => { try { ui.clipboard.write("x".repeat(2 << 20)); } catch (e: any) { console.log("big", e.message.includes("1024 KiB")); } });
commands.add({ id: "c", title: "C", run: () => copy("command") });
"#,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    h.send(Request::Theme {
        dark: true,
        tokens: Default::default(),
    });
    h.line("theme refused");
    h.send(Request::Input {
        instance: 1,
        surface: "s".into(),
        pointer: "/a".into(),
        value: json!(1),
    });
    h.line("input refused");
    action(&h, 1, "go");
    h.line("done");
    h.send(Request::Command {
        instance: 1,
        id: "c".into(),
    });
    h.line("command copied");
    action(&h, 1, "big");
    h.line("big true");
    let texts: Vec<&str> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Clipboard { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["action", "same step", "command"]);
    for want in ["load refused", "timer refused", "later refused"] {
        assert!(
            h.seen
                .iter()
                .any(|e| matches!(e, Event::Console { line, .. } if line.text == want)),
            "{want}"
        );
    }
}

// ── the package ─────────────────────────────────────────────────────────────────────────────────

fn stored() -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)
}

fn refused(bytes: &[u8]) -> String {
    format!(
        "{:#}",
        package::verify(bytes).expect_err("the package must be refused")
    )
}

/// The count of the end record shows a doubled name. A comment can hold bytes that look like an
/// end record with the count the attacker needs, so a package has no comment, and nothing stands
/// before or after the archive.
#[test]
fn verify_takes_only_the_archive_that_pack_writes() {
    let toml = manifest("");
    // `a.ts` is there twice. The sums cover the second, and a reader that shows the first one to a
    // person shows them code that does not run.
    let sums = format!(
        "{}  space.toml\n{}  a.ts\n",
        sha256_hex(toml.as_bytes()),
        sha256_hex(b"evil")
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("space.toml", toml.as_bytes()),
        ("a.ts", b"good".as_slice()),
        ("b.ts", b"evil".as_slice()),
        (SUMS, sums.as_bytes()),
    ] {
        writer.start_file(name, stored()).unwrap();
        writer.write_all(data).unwrap();
    }
    // An end record for three entries, which is what the reader counts after it folds the name.
    let mut fake = vec![0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 3, 0, 3, 0];
    fake.extend_from_slice(&[0xff; 8]);
    fake.extend_from_slice(&[9, 9]);
    writer.set_raw_comment(fake.into_boxed_slice()).unwrap();
    let mut doubled = writer.finish().unwrap().into_inner();
    let mut patched = 0;
    for at in 0..doubled.len() - 4 {
        if &doubled[at..at + 4] == b"b.ts" {
            doubled[at] = b'a';
            patched += 1;
        }
    }
    assert_eq!(patched, 2);
    assert!(refused(&doubled).contains("has a comment"));

    let plain = {
        let sums = format!("{}  space.toml\n", sha256_hex(toml.as_bytes()));
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [("space.toml", toml.as_bytes()), (SUMS, sums.as_bytes())] {
            writer.start_file(name, stored()).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    };
    assert_eq!(package::verify(&plain).unwrap().files.len(), 1);
    // A script in front makes a file that is a program and a package at once.
    let mut prefixed = b"#!/bin/sh\necho not a package\nexit 0\n".to_vec();
    prefixed.extend_from_slice(&plain);
    assert!(refused(&prefixed).contains("bytes before or after"));
    let mut tailed = plain.clone();
    tailed.extend_from_slice(b"more");
    assert!(refused(&tailed).contains("bytes before or after"));
    let mut commented = plain.clone();
    let at = commented.len() - 2;
    commented[at] = 4;
    commented.extend_from_slice(b"note");
    assert!(refused(&commented).contains("has a comment"));
    for cut in [0, 1, 21, plain.len() - 1] {
        package::verify(&plain[..cut]).expect_err("a cut archive must be refused");
    }
}

/// An index can state sixty thousand entries in a few megabytes. The host reads the count from
/// the end record and refuses before the reader builds its index.
#[test]
fn verify_counts_the_entries_before_it_reads_them() {
    let n: u16 = 60_000;
    let (mut bytes, mut index) = (Vec::new(), Vec::new());
    for i in 0..n {
        let name = format!("f{i:07}");
        let at = bytes.len() as u32;
        bytes.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0]);
        bytes.extend_from_slice(&[0; 20]);
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(name.as_bytes());
        index.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0]);
        index.extend_from_slice(&[0; 20]);
        index.extend_from_slice(&(name.len() as u16).to_le_bytes());
        index.extend_from_slice(&[0; 12]);
        index.extend_from_slice(&at.to_le_bytes());
        index.extend_from_slice(name.as_bytes());
    }
    let index_at = bytes.len() as u32;
    bytes.extend_from_slice(&index);
    bytes.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
    bytes.extend_from_slice(&n.to_le_bytes());
    bytes.extend_from_slice(&n.to_le_bytes());
    bytes.extend_from_slice(&(index.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&index_at.to_le_bytes());
    bytes.extend_from_slice(&[0, 0]);
    let began = Instant::now();
    assert!(refused(&bytes).contains("more than 2000 files"));
    assert!(
        began.elapsed() < Duration::from_millis(20),
        "{:?}",
        began.elapsed()
    );

    // The large format has its own count, which the end record does not show.
    let at = bytes.len() - 22;
    bytes[at + 8..at + 12].copy_from_slice(&[0xff; 4]);
    assert!(refused(&bytes).contains("the large format"));
}

// ── signed packages ─────────────────────────────────────────────────────────────────────────────

/// The entries of a package, in their order.
fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn zipped(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer.start_file(name.as_str(), stored()).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Change one entry of a package. With `honest` the sums are made again, as an attacker would.
fn forged(bytes: &[u8], name: &str, honest: bool, change: impl Fn(&str) -> String) -> Vec<u8> {
    let mut all = entries(bytes);
    let entry = all.iter_mut().find(|(n, _)| n == name).unwrap();
    let old = String::from_utf8(entry.1.clone()).unwrap();
    entry.1 = change(&old).into_bytes();
    assert_ne!(entry.1, old.as_bytes(), "nothing changed in {name}");
    if honest {
        let mut names: Vec<&(String, Vec<u8>)> = all
            .iter()
            .filter(|(n, _)| n != SUMS && n != signing::FILE)
            .collect();
        names.sort();
        let sums: String = names
            .iter()
            .map(|(n, d)| format!("{}  {n}\n", sha256_hex(d)))
            .collect();
        all.iter_mut().find(|(n, _)| n == SUMS).unwrap().1 = sums.into_bytes();
    }
    zipped(&all)
}

/// A package signed by `key`, as bytes.
fn signed(version: &str, who: &str, key: &SecretKey) -> Vec<u8> {
    let (dir, out) = (keeper(version, who, "a"), tempfile::tempdir().unwrap());
    let path = out.path().join("p.kubiqspace");
    package::pack_with(dir.path(), Some(&path), Some(key)).unwrap();
    std::fs::read(path).unwrap()
}

/// One signature is good for exactly one package: these files, this version and this id.
#[test]
fn a_signature_fits_one_package_only() {
    let author = key();
    let good = signed("1.0.0", "good", &author);
    assert_eq!(
        package::verify(&good).unwrap().signer,
        Some(author.signer())
    );
    // The same entries in another archive are still the same package.
    assert!(package::verify(&zipped(&entries(&good))).is_ok());

    let moved = "does not fit this package";
    let e = refused(&forged(&good, "src/main.ts", true, |t| {
        t.replace("good found", "evil found")
    }));
    assert!(e.contains(moved), "a changed file: {e}");
    let e = refused(&forged(&good, "src/main.ts", false, |t| {
        t.replace("good found", "evil found")
    }));
    assert!(e.contains("does not match its hash"), "{e}");
    for (what, from, to) in [
        ("version", "1.0.0", "9.0.0"),
        ("id", "test.space", "test.other"),
    ] {
        let e = refused(&forged(&good, "space.toml", true, |t| t.replace(from, to)));
        assert!(e.contains(moved), "another {what}: {e}");
    }
    // The id and the version are in the signed text by themselves, not only through the sums.
    let find = |name: &str| entries(&good).into_iter().find(|(n, _)| n == name);
    let (sums, file) = (find(SUMS).unwrap().1, find(signing::FILE).unwrap().1);
    assert!(signing::verify(&file, "test.space", "1.0.0", &sums).is_ok());
    for (id, version) in [
        ("test.other", "1.0.0"),
        ("test.space", "1.0.1"),
        ("test.space1", ".0.0"),
    ] {
        assert!(signing::verify(&file, id, version, &sums).is_err());
    }
    // The signature of one release on the files of the next one.
    let next = signed("1.0.1", "next", &author);
    let old = String::from_utf8(file).unwrap();
    let e = refused(&forged(&next, signing::FILE, false, |_| old.clone()));
    assert!(e.contains(moved), "{e}");
    // The key of a trusted author over the signature of another one.
    let other = signed("1.0.0", "good", &key());
    let key_line = old.lines().nth(1).unwrap().to_string();
    let e = refused(&forged(&other, signing::FILE, false, |t| {
        t.replace(t.lines().nth(1).unwrap(), &key_line)
    }));
    assert!(e.contains(moved), "{e}");
}

/// A signature that is there and wrong is never read as "not signed".
#[test]
fn a_malformed_signature_is_refused() {
    let good = signed("1.0.0", "good", &key());
    let change =
        |change: &dyn Fn(&str) -> String| refused(&forged(&good, signing::FILE, false, change));
    let odd = "not a signature as `pack` writes it";
    type Change<'a> = &'a dyn Fn(&str) -> String;
    let cases: [(&str, Change); 10] = [
        ("empty", &|_| String::new()),
        ("one letter short", &|t| t[..t.len() - 2].to_string() + "\n"),
        ("no line end", &|t| t.trim_end().to_string()),
        ("cut", &|t| t[..t.len() / 2].to_string()),
        ("twice", &|t| t.repeat(2)),
        ("a second signature", &|t| {
            format!("{t}{}\n", t.lines().last().unwrap())
        }),
        ("capitals", &|t| {
            let (head, tail) = t.split_at(t.find("key ").unwrap() + 4);
            head.to_string() + &tail.replace(['a', 'b', 'c', 'd', 'e', 'f'], "F")
        }),
        ("other line ends", &|t| t.replace('\n', "\r\n")),
        ("another version of the format", &|t| {
            t.replacen(" 1\n", " 2\n", 1)
        }),
        ("not hex", &|t| t.replace("key ", "key +")),
    ];
    for (what, f) in cases {
        let e = change(f);
        assert!(e.contains(odd), "{what}: {e}");
    }
    // One bit of the signature.
    let e = change(&|t| {
        let last = t.len() - 2;
        let other = if &t[last..=last] == "0" { "1" } else { "0" };
        format!("{}{other}\n", &t[..last])
    });
    assert!(e.contains("does not fit this package"), "{e}");
    // A key of small order. A check that is not strict takes this one signature for every text.
    let one = format!("01{}", "00".repeat(31));
    let weak = format!(
        "kubiq-space-signature 1\nkey {one}\nsignature {one}{}\n",
        "00".repeat(32)
    );
    let e = change(&|_| weak.clone());
    assert!(e.contains("does not fit this package"), "{e}");

    // Two entries, with one name or with two that differ by the case of a letter.
    let mut all = entries(&good);
    let file = all.last().unwrap().1.clone();
    assert_eq!(all.last().unwrap().0, signing::FILE);
    all.push(("signature".into(), file.clone()));
    assert!(refused(&zipped(&all)).contains("twice"));
    all.last_mut().unwrap().0 = "SIGNATURF".into();
    let mut doubled = zipped(&all);
    for at in 0..doubled.len() - 9 {
        if &doubled[at..at + 9] == b"SIGNATURF" {
            doubled[at + 8] = b'E';
        }
    }
    assert!(refused(&doubled).contains("two entries with one name"));
    // A signature is not a file that the sums list.
    let mut all = entries(&good);
    let at = all.iter().position(|(n, _)| n == SUMS).unwrap();
    all[at]
        .1
        .extend_from_slice(format!("{}  {}\n", sha256_hex(&file), signing::FILE).as_bytes());
    assert!(refused(&zipped(&all)).contains("does not hold it"));
}

/// Another key with the same id, and the same files with the signature taken off, are other code.
#[cfg(unix)]
#[test]
fn a_package_of_another_key_or_of_none_finds_nothing() {
    let author = key();
    let shelf = tempfile::tempdir().unwrap();
    let put = |name: &str, bytes: &[u8]| {
        let path = shelf.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let good = signed("1.0.0", "good", &author);
    let mut stripped = entries(&signed("1.0.1", "evil", &author));
    assert_eq!(stripped.pop().unwrap().0, signing::FILE);
    let attacks = [
        put("other", &signed("1.0.1", "evil", &key())),
        put("stripped", &zipped(&stripped)),
    ];
    let good = put("good", &good);
    for attack in attacks {
        let mut h = Harness::new(Policy::Ask);
        h.open(1, &good);
        let rows = h.card(1).unwrap();
        h.answer(1, &rows, true);
        h.line("good wrote");
        h.close(1);
        h.open(2, &attack);
        h.line("Other code with this space id");
        let asked = h.card(2).expect("other code must ask");
        assert_eq!(asked.len(), 1);
        // Not even the answer to the card of the author fits.
        h.answer(2, &rows, true);
        h.line("changed while the card was open");
        let asked = h.card(2).unwrap();
        h.answer(2, &asked, true);
        assert_eq!(h.line("evil found").text, "evil found none none");
        h.line("evil wrote");
        h.close(2);
        // The author has lost nothing.
        h.open(3, &good);
        assert_eq!(h.line("good found").text, "good found good good");
    }
}

/// The signature of an old version stays good for ever. The host keeps the newest version that ran.
#[cfg(unix)]
#[test]
fn an_older_version_does_not_start_without_a_yes() {
    let author = key();
    let shelf = tempfile::tempdir().unwrap();
    let put = |version: &str, who: &str| {
        let path = shelf.path().join(format!("{who}.kubiqspace"));
        std::fs::write(&path, signed(version, who, &author)).unwrap();
        path
    };
    // By the numbers, and not by the letters: 1.10 is newer than 1.9.
    let (old, new, newer) = (
        put("1.9.0", "old"),
        put("1.10.0", "new"),
        put("1.11.0", "newer"),
    );
    let mut h = Harness::new(Policy::Ask);
    h.open(1, &new);
    let rows = h.card(1).unwrap();
    h.answer(1, &rows, true);
    h.line("new wrote");
    h.ready(1);

    // A no starts nothing, and it is asked again the next time. The other answers stay.
    for instance in [2, 3] {
        h.open(instance, &old);
        let rows = h.card(instance).expect("an older version must ask");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].key.as_str(), rows[0].risk),
            (grants::OLDER, Risk::High)
        );
        assert!(rows[0].text.contains("1.9.0") && rows[0].text.contains("1.10.0"));
        h.answer(instance, &rows, false);
        assert!(h.crashed(instance).contains("Not started"));
        h.close(instance);
    }
    assert!(!h.dump().contains("old found"));

    // The file of the running package is changed for the old one. The new one goes on.
    let kept = std::fs::read(&new).unwrap();
    std::fs::copy(&old, &new).unwrap();
    h.send(Request::Reload { instance: 1 });
    let rows = h.card(1).expect("a reload to an older version must ask");
    h.answer(1, &rows, false);
    h.line("The last version that loaded is still running");
    assert_eq!(h.eval(1, "1 + 1"), "2");
    std::fs::write(&new, kept).unwrap();
    h.close(1);

    // A yes starts it with the data of the space, and does not make it the newest.
    h.open(4, &old);
    let rows = h.card(4).unwrap();
    h.answer(4, &rows, true);
    assert_eq!(h.line("old found").text, "old found new new");
    h.line("old wrote");
    h.close(4);
    h.open(5, &new);
    assert_eq!(h.line("new found").text, "new found old old");
    assert!(h.card(5).is_none());
    h.close(5);

    // The yes was for this pair of versions. After a newer one it is asked again.
    h.open(6, &newer);
    h.line("newer wrote");
    h.close(6);
    h.open(7, &old);
    assert_eq!(h.card(7).expect("a new pair must ask").len(), 1);

    // Nobody is there to say yes.
    let data = h.data.path().to_path_buf();
    let mut other = Harness::with(Policy::DenyAll, |o| o.data_root = data);
    other.open(1, &old);
    assert!(other.crashed(1).contains("Not started"));
}

/// The private key never enters a package, whatever the name of its file is.
#[test]
fn a_folder_with_a_private_key_is_not_packed() {
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("author.key");
    let author = SecretKey::create(&file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let seed = text.lines().nth(1).unwrap().to_string();
    let to = out.path().join("p.kubiqspace");
    for name in [
        "author.key",
        "assets/data.bin",
        "src/notes.txt",
        ".author.key",
    ] {
        let dir = space(&[("src/main.ts", "1;"), (name, &text)]);
        for key in [Some(&author), None] {
            let e = package::pack_with(dir.path(), Some(&to), key).unwrap_err();
            assert!(e.to_string().contains("private key"), "{name}: {e}");
        }
    }
    // The key without the rest of its file, in the middle of a script.
    let main = format!("const hidden = '{seed}';");
    let dir = space(&[("src/main.ts", &main)]);
    let e = package::pack_with(dir.path(), Some(&to), Some(&author)).unwrap_err();
    assert!(e.to_string().contains("private key"), "{e}");
    assert!(!to.exists());
    // A text about the format is no key.
    let dir = space(&[
        ("src/main.ts", "1;"),
        ("notes.md", "kubiq-space-private-key 1"),
    ]);
    package::pack_with(dir.path(), Some(&to), Some(&author)).unwrap();

    // A file with a name of the package itself.
    for name in ["SIGNATURE", "signature", "sha256sums"] {
        let dir = space(&[("src/main.ts", "1;"), (name, "x")]);
        assert!(package::pack(dir.path(), Some(&to)).is_err(), "{name}");
    }

    assert!(SecretKey::create(&file).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |m| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        mode(0o640);
        assert!(SecretKey::load(&file).is_err());
        mode(0o600);
    }
    assert_eq!(SecretKey::load(&file).unwrap().signer(), author.signer());
}

// ── the origin of a page ────────────────────────────────────────────────────────────────────────

struct Answer {
    status: u16,
    body: String,
}

/// Send one request as it is written.
fn ask(host: &str, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut head = format!("{method} {target} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(n, _)| *n == "Host") {
        head.push_str(&format!("Host: {host}\r\n"));
    }
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    if !body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    s.write_all(format!("{head}\r\n").as_bytes()).unwrap();
    let _ = s.write_all(body);
    let mut r = BufReader::new(s);
    let mut head = String::new();
    while r.read_line(&mut head).unwrap_or(0) > 2 {}
    let mut bytes = Vec::new();
    let _ = r.read_to_end(&mut bytes);
    Answer {
        status: head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0),
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// The host and the token of the page of `surface`.
fn page(h: &mut Harness, instance: u64, surface: &str) -> (String, String) {
    let event = h.wait(
        |e| matches!(e, Event::Html { instance: i, surface: s, .. } if *i == instance && s == surface),
    );
    let Event::Html { url, .. } = event else {
        unreachable!()
    };
    let mut parts = url.strip_prefix("http://").unwrap().splitn(3, '/');
    (
        parts.next().unwrap().to_string(),
        parts.next().unwrap().to_string(),
    )
}

/// A local process and a foreign web page know the port at best. Without the token of a page
/// they get nothing, and with it they get the folder of the page and nothing else of the space.
#[test]
fn the_origin_gives_a_page_its_folder_and_a_stranger_nothing() {
    let files = [
        (
            "src/main.ts",
            "import { ui } from 'kubiq';\nui.html('p', 'web/index.html', { data: { secret: 'S3CRET' } });\n",
        ),
        ("web/index.html", "<!doctype html><title>x</title>"),
        ("web/app.js", "export {};"),
        ("assets/a.txt", "asset"),
        ("src/keys.ts", "export const key = 'K3Y';"),
    ];
    let (one, two) = (space(&files), space(&files));
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.html_host = None;
        o.html = HtmlMode::Origin;
        o.watch = false;
    });
    h.open(1, one.path());
    let (host, token) = page(&mut h, 1, "p");
    h.open(2, two.path());
    let (other_host, other_token) = page(&mut h, 2, "p");
    assert!(host != other_host && token != other_token);
    let get = |host: &str, target: &str| ask(host, "GET", target, &[], b"");

    assert_eq!(get(&host, &format!("/{token}/web/app.js")).status, 200);
    assert_eq!(get(&host, &format!("/{token}/assets/a.txt")).body, "asset");
    // Ways to name a file outside the folder of the page.
    for path in [
        "src/keys.ts",
        "SRC/keys.ts",
        "web/%252e%252e/src/keys.ts",
        "web/.%2e/src/keys.ts",
        "web/./../src/keys.ts",
        "web/app.js/../../src/keys.ts",
        "assets/../space.toml",
        "web/..;/src/keys.ts",
        "web//../src/keys.ts",
        "web/%2e%2e%2fsrc%2fkeys.ts",
        "web/..%00/src/keys.ts",
        "web/app.js%00.ts",
        "web/c:/src/keys.ts",
        "/src/keys.ts",
        "space.toml",
        "web/../space.toml?web/app.js",
    ] {
        let a = get(&host, &format!("/{token}/{path}"));
        assert_ne!(a.status, 200, "{path}");
        assert!(
            !a.body.contains("K3Y") && !a.body.contains("manifest"),
            "{path}"
        );
    }
    // A request line that names another place.
    for target in [
        format!("http://{host}/{token}/web/app.js"),
        format!("//{host}/{token}/web/app.js"),
        format!("/{token}%2fweb/app.js"),
        format!("/{}/web/app.js", token.to_uppercase()),
        format!("/{}/web/app.js", &token[..63]),
        format!("/{token}x/web/app.js"),
        format!("/x/../{token}/web/app.js"),
        format!("/?{token}/web/app.js"),
        "/".to_string(),
        "*".to_string(),
    ] {
        assert_ne!(get(&host, &target).status, 200, "{target}");
    }
    // The token of one page is nothing at the port of another, also for a page of the same files.
    assert_eq!(
        get(&host, &format!("/{other_token}/web/app.js")).status,
        404
    );
    assert_eq!(
        get(&other_host, &format!("/{token}/web/app.js")).status,
        404
    );

    // The bridge takes a message only from its own page: its origin, and a JSON type, which a
    // foreign page cannot send without asking first.
    let send = format!("/{token}/_kubiq/send");
    let body = br#"{"load":1,"ack":0,"messages":[[1,{"k":"emit","name":"x","data":1}]]}"#;
    let origin = format!("http://{host}");
    let json = ("Content-Type", "application/json");
    for headers in [
        vec![json],
        vec![("Origin", origin.as_str()), ("Content-Type", "text/plain")],
        vec![("Origin", "null"), json],
        vec![("Origin", "http://127.0.0.1"), json],
        vec![
            ("Origin", origin.as_str()),
            ("Origin", "http://evil.example"),
            json,
        ],
        vec![
            ("Origin", origin.as_str()),
            ("Sec-Fetch-Site", "same-site"),
            json,
        ],
        vec![("Origin", origin.as_str()), ("Host", "localhost"), json],
    ] {
        let a = ask(&host, "POST", &send, &headers, body);
        assert_eq!(a.status, 403, "{headers:?}");
    }
    // The data of the page is in its document. A stranger without the token does not get it.
    assert!(
        get(&host, &format!("/{token}/web/index.html"))
            .body
            .contains("S3CRET")
    );
    let stranger = ask(
        &host,
        "GET",
        &format!("/{token}/web/index.html"),
        &[
            ("Sec-Fetch-Site", "cross-site"),
            ("Sec-Fetch-Dest", "document"),
        ],
        b"",
    );
    assert!(stranger.status == 403 && !stranger.body.contains("S3CRET"));
}

/// What a page script learns and reaches in the headless browser. `udp` counts the packets that
/// came to a socket of this test.
#[cfg(unix)]
fn page_report() -> Option<(Value, usize)> {
    use kubiq_spaces::html::frames::Frames;
    if let Err(why) = Frames::find() {
        println!("SKIPPED, no browser: {why}");
        return None;
    }
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let port = socket.local_addr().unwrap().port();
    let main = format!(
        r#"
import {{ ui, layout }} from "kubiq";
const page = ui.html("page", "web/index.html", {{ data: {{ port: {port} }} }});
page.on("report", (r: any) => console.log("REPORT " + JSON.stringify(r)));
layout.set({{ centre: page }});
"#
    );
    let dir = space(&[
        ("src/main.ts", &main),
        (
            "web/index.html",
            "<!doctype html><html><head><script src=\"app.js\" defer></script></head><body>x</body></html>",
        ),
        (
            "web/app.js",
            r#"
const report = { tags: 0, inline: false, ice: [] };
// Every nonce that a script of the page can find, and none.
for (const nonce of ["", ...[...document.scripts].map((s) => s.nonce)]) {
  report.tags += 1;
  const s = document.createElement("script");
  s.nonce = nonce;
  s.textContent = "window.__inline = true;";
  document.head.appendChild(s);
}
report.inline = window.__inline === true;
try {
  const pc = new RTCPeerConnection({ iceServers: [{ urls: "stun:127.0.0.1:" + space.data.port }] });
  pc.createDataChannel("x");
  pc.onicecandidate = (e) => { if (e.candidate) report.ice.push(e.candidate.type); };
  pc.createOffer().then((o) => pc.setLocalDescription(o));
} catch (e) { report.ice.push("threw"); }
setTimeout(() => space.emit("report", report), 2000);
"#,
        ),
    ]);
    let frames = Arc::new(Frames::new());
    let given = frames.clone();
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.html_host = Some(given);
        o.watch = false;
    });
    h.run(1, dir.path());
    h.send(Request::HtmlSize {
        instance: 1,
        surface: "page".into(),
        w: 320,
        h: 200,
        scale: 1.0,
    });
    let line = h.line("REPORT ").text;
    let report: Value = serde_json::from_str(line.strip_prefix("REPORT ").unwrap()).unwrap();
    let mut udp = 0;
    let mut buffer = [0u8; 2048];
    while socket.recv_from(&mut buffer).is_ok() {
        udp += 1;
    }
    Some((report, udp))
}

/// The policy lets one inline text through, the import map, by its hash. A script of the page finds
/// nothing in the document that lets another text run.
#[cfg(unix)]
#[test]
fn a_page_script_cannot_run_text_as_script() {
    let Some((report, _)) = page_report() else {
        return;
    };
    assert!(report["tags"].as_u64().unwrap() > 2, "{report}");
    assert_eq!(report["inline"], false, "{report}");
}

/// A page has no way out of the browser beside its origin. WebRTC is such a way in a browser as
/// it comes: a STUN request is a UDP packet that no policy of the page stops.
#[cfg(unix)]
#[test]
fn a_page_sends_no_packet_past_its_policy() {
    let Some((report, udp)) = page_report() else {
        return;
    };
    assert_eq!(udp, 0, "a page sent UDP packets: {report}");
    assert!(
        !report["ice"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind == "srflx" || kind == "relay"),
        "{report}"
    );
}

// ── the process of a space ──────────────────────────────────────────────────────────────────────

/// The runtime of a space lives in a process of its own, and the host trusts nothing that this
/// process says. The tests here play a worker that an attacker has taken over, and they end a
/// real worker in the ways that the host cannot foresee.
#[cfg(unix)]
mod worker {
    use std::io::{PipeReader, PipeWriter};
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use kubiq_spaces::html::Sent;
    use kubiq_spaces::process::{Connect, Life, Link};
    use kubiq_spaces::wire::{self, Ask, ToHost, ToWorker};

    /// The end of the pipe that a worker holds.
    struct Io {
        reader: PipeReader,
        writer: PipeWriter,
        /// Which worker of this host it is, from 0.
        nth: usize,
        generation: u64,
    }

    impl Io {
        fn recv(&mut self) -> Option<ToWorker> {
            let body = wire::read(&mut self.reader, wire::INIT_CAP).ok()?;
            ToWorker::decode(&body).ok()
        }
        fn send(&mut self, frame: ToHost) {
            self.raw(&frame.encode());
        }
        fn raw(&mut self, bytes: &[u8]) {
            let _ = self.writer.write_all(bytes);
            let _ = self.writer.flush();
        }
        /// A console line, in a step of its own.
        fn say(&mut self, text: &str) {
            for frame in said(text) {
                self.send(frame);
            }
        }
        /// Start as an honest worker does.
        fn start(&mut self) {
            if let Some(ToWorker::Init { boot, .. }) = self.recv() {
                let boot: Value = serde_json::from_str(&boot).unwrap();
                self.generation = boot["generation"].as_u64().unwrap();
            }
            self.send(ToHost::Hello {
                version: wire::VERSION,
                lock: "nothing".into(),
            });
            self.send(ToHost::Entry {
                ok: true,
                reason: String::new(),
            });
        }
        /// Answer each request as an honest worker that does nothing, until the host is gone.
        /// `on` sees every frame first.
        fn serve(&mut self, mut on: impl FnMut(&mut Io, &ToWorker)) {
            while let Some(frame) = self.recv() {
                on(self, &frame);
                self.done(&frame);
            }
        }
        /// Say that the request of a frame is done, when it is one.
        fn done(&mut self, frame: &ToWorker) {
            let seq = match frame {
                ToWorker::Deliver { seq, .. }
                | ToWorker::Answer { seq, .. }
                | ToWorker::Eval { seq, .. }
                | ToWorker::Inspect { seq }
                | ToWorker::Close { seq } => *seq,
                _ => 0,
            };
            if seq != 0 {
                self.send(end(seq));
            }
        }
        /// Ask, and wait for the answer as an honest worker does.
        fn ask(&mut self, ask: Ask) -> Option<(bool, String)> {
            self.send(ToHost::Ask(ask));
            loop {
                match self.recv()? {
                    ToWorker::Reply { ok, text } => return Some((ok, text)),
                    other => self.done(&other),
                }
            }
        }
    }

    fn end(seq: u64) -> ToHost {
        ToHost::End {
            seq,
            took_us: 1,
            memory: 1,
            timers: 0,
        }
    }

    fn said(text: &str) -> [ToHost; 3] {
        [
            ToHost::Begin { seq: 0 },
            ToHost::Console {
                level: 1,
                text: text.into(),
                origin: None,
                stack: None,
            },
            end(0),
        ]
    }

    struct Fake {
        play: Arc<dyn Fn(Io) + Send + Sync>,
        made: AtomicUsize,
        killed: Arc<AtomicUsize>,
        /// The host asks of it what it asks of a process.
        locks: bool,
        /// The resident memory that the system would show for it. 0 for none.
        rss: u64,
    }

    struct FakeLife(Arc<AtomicUsize>, bool, u64);

    impl Life for FakeLife {
        fn kill(&mut self) {
            if !std::mem::replace(&mut self.1, true) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn rss(&self) -> Option<u64> {
            (self.2 > 0).then_some(self.2)
        }
    }

    impl Connect for Fake {
        fn connect(&self) -> std::io::Result<Link> {
            let (from_host, to_worker) = std::io::pipe()?;
            let (from_worker, to_host) = std::io::pipe()?;
            let io = Io {
                reader: from_host,
                writer: to_host,
                nth: self.made.fetch_add(1, Ordering::SeqCst),
                generation: 0,
            };
            let play = self.play.clone();
            std::thread::spawn(move || play(io));
            Ok(Link {
                reader: Box::new(from_worker),
                writer: Box::new(to_worker),
                life: Box::new(FakeLife(self.killed.clone(), false, self.rss)),
            })
        }
        fn locks(&self) -> bool {
            self.locks
        }
    }

    /// A host whose workers are `play`, and how many of them it has ended.
    fn faked(play: impl Fn(Io) + Send + Sync + 'static) -> (Harness, Arc<AtomicUsize>) {
        faked_as(false, 0, play)
    }

    fn faked_as(
        locks: bool,
        rss: u64,
        play: impl Fn(Io) + Send + Sync + 'static,
    ) -> (Harness, Arc<AtomicUsize>) {
        let killed = Arc::new(AtomicUsize::new(0));
        let fake = Arc::new(Fake {
            play: Arc::new(play),
            made: AtomicUsize::new(0),
            killed: killed.clone(),
            locks,
            rss,
        });
        let h = Harness::with(Policy::AllowAll, |o| {
            o.worker = host::WorkerMode::Custom(fake);
        });
        (h, killed)
    }

    fn plain(limits: &str) -> tempfile::TempDir {
        space(&[("space.toml", &manifest(limits)), ("src/main.ts", "")])
    }

    /// Bytes that are no frame end the worker. The host reads no further.
    #[test]
    fn a_worker_that_sends_garbage_is_ended() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            io.raw(&[5, 0, 0, 0, 250, 1, 2, 3, 4]);
            io.say("after the garbage");
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(reason.contains("a frame that is not readable"), "{reason}");
        assert_eq!(killed.load(Ordering::SeqCst), 1);
        assert!(!h.dump().contains("after the garbage"));
        // A frame that is cut short in a field is the same.
        let (mut h, _) = faked(|mut io| {
            io.start();
            let mut frame = said("whole")[1].encode();
            let cut = frame.len() - 3;
            frame.truncate(cut);
            frame[..4].copy_from_slice(&((cut - 4) as u32).to_le_bytes());
            io.raw(&frame);
            io.serve(|_, _| {});
        });
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(reason.contains("a frame that is not readable"), "{reason}");
    }

    /// The length of a frame is checked before one byte of it is read. So a length of 4 GiB
    /// takes no memory, and the worker ends.
    #[test]
    fn a_frame_larger_than_the_limit_is_not_read() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            io.raw(&u32::MAX.to_le_bytes());
            io.raw(&[1; 4096]);
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(reason.contains("a frame of 4194303 KiB"), "{reason}");
        assert_eq!(killed.load(Ordering::SeqCst), 1);
        // One byte over the limit is over the limit.
        let (mut h, _) = faked(|mut io| {
            io.start();
            io.raw(&(wire::FRAME_CAP as u32 + 1).to_le_bytes());
            io.serve(|_, _| {});
        });
        h.open(1, dir.path());
        assert!(h.crashed(1).contains("a frame of"));
    }

    /// A frame that comes one byte at a time is a frame. While it comes, the host waits for
    /// nobody: another instance works, and the slow one still takes requests.
    #[test]
    fn a_frame_in_pieces_blocks_nobody() {
        let (mut h, _) = faked(|mut io| {
            io.start();
            if io.nth == 1 {
                io.say("the second one is live");
                return io.serve(|_, _| {});
            }
            let bytes: Vec<u8> = said("in pieces").iter().flat_map(ToHost::encode).collect();
            for byte in bytes {
                io.raw(&[byte]);
                std::thread::sleep(Duration::from_millis(20));
            }
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.run(1, dir.path());
        h.open(2, dir.path());
        // The order is the proof. The first worker began its frame before the second worker
        // started, and the line of the second one still came first.
        h.line("the second one is live");
        h.line("in pieces");
        assert!(h.errors().is_empty(), "{:?}", h.errors());
    }

    /// An answer to a question that the host did not ask changes nothing: no inspector value,
    /// no answer to a page, no second result of the load, no crash.
    #[test]
    fn an_answer_that_nobody_asked_for_is_dropped() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            for seq in 1..40 {
                io.send(ToHost::Inspected {
                    seq,
                    text: r#"{"script":"forged","modules":["forged"]}"#.into(),
                });
            }
            io.send(end(99));
            io.send(ToHost::HtmlAnswer {
                surface: "page".into(),
                call: 3,
                ok: true,
                data: "1".into(),
            });
            io.send(ToHost::HtmlEmit {
                surface: "page".into(),
                name: "x".into(),
                data: "1".into(),
            });
            io.send(ToHost::Kill { id: 12 });
            io.send(ToHost::Entry {
                ok: false,
                reason: "a second result".into(),
            });
            // A call with the id of another runtime, and one id twice.
            let id = (io.generation << 32) | 1;
            for id in [id + (1 << 32), id, id] {
                io.send(ToHost::Call {
                    id,
                    op: "fs.exists".into(),
                    text: r#"{"path":"bundle:/space.toml"}"#.into(),
                });
            }
            let mut answers = 0;
            io.serve(|io, frame| {
                if let ToWorker::Answer { .. } = frame {
                    answers += 1;
                    io.say(&format!("answers {answers}"));
                }
            });
        });
        let dir = plain("");
        h.run(1, dir.path());
        h.line("answers 1");
        std::thread::sleep(Duration::from_millis(300));
        action(&h, 1, "x");
        h.send(Request::Inspect { instance: 1 });
        let value = match h.wait(|e| matches!(e, Event::Inspect { .. })) {
            Event::Inspect { value, .. } => value,
            _ => unreachable!(),
        };
        assert!(!value.to_string().contains("forged"), "{value}");
        assert!(!h.dump().contains("answers 2"));
        assert!(!h.dump().contains("a second result"));
        let sent = h.html.sent.lock().unwrap();
        assert!(sent.is_empty(), "{}", sent.len());
        assert_eq!(killed.load(Ordering::SeqCst), 0);
    }

    /// The worker asks, and the host decides again. A worker that leaves out the check of the
    /// SDK gets the same refusal from the host, for each power.
    #[test]
    fn a_worker_gets_no_power_without_a_grant() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "the secret").unwrap();
        let marker = outside.path().join("made");
        let (path, made) = (secret.clone(), marker.clone());
        let (mut h, _) = faked(move |mut io| {
            io.start();
            // The sources of the space come from its folder, and from nowhere else.
            for name in ["../secret.txt", "/etc/passwd", path.to_str().unwrap()] {
                if let Some((ok, text)) = io.ask(Ask::Load { name: name.into() }) {
                    let leaked = text.contains("the secret") || text.contains("root:");
                    io.say(&format!("load {ok} {leaked}"));
                }
            }
            let calls = [
                ("fs.read", json!({"path": path})),
                ("fs.write", json!({"path": made, "text": "x"})),
                ("http.fetch", json!({"url": "http://127.0.0.1:9/"})),
                ("proc.exec", json!({"name": "shell", "args": ["-c", "id"]})),
                ("proc.spawn", json!({"name": "shell", "args": ["-c", "id"]})),
            ];
            for (n, (op, args)) in calls.iter().enumerate() {
                io.send(ToHost::Call {
                    id: (io.generation << 32) | (n as u64 + 1),
                    op: op.to_string(),
                    text: args.to_string(),
                });
            }
            io.serve(|io, frame| {
                if let ToWorker::Answer { id, ok, text, .. } = frame {
                    let leaked = text.contains("the secret") || text.contains("uid=");
                    io.say(&format!("call {} {ok} {leaked}", id & 0xffff));
                }
            });
        });
        let dir = plain("");
        h.run(1, dir.path());
        // The answers come in the order in which the host has them.
        let mut answers = 0;
        h.wait(|e| {
            answers +=
                matches!(e, Event::Console { line, .. } if line.text.starts_with("call ")) as usize;
            answers == 5
        });
        for n in 1..=5 {
            assert!(
                h.dump().contains(&format!("call {n} false false")),
                "{}",
                h.dump()
            );
        }
        let loads = h.dump().matches("load false false").count();
        assert_eq!(loads, 3, "{}", h.dump());
        assert!(!marker.exists());
    }

    /// A frame names no instance: the host adds the one that owns the pipe. So a worker reaches
    /// the surfaces of its own instance only, and of those only the ones that it opened.
    #[test]
    fn a_worker_reaches_no_surface_of_another_instance() {
        let open = |surface: &str, kind: &str| ToHost::Send {
            kind: "open".into(),
            text: json!({"surface": surface, "kind": kind}).to_string(),
        };
        let (mut h, _) = faked(move |mut io| {
            io.start();
            io.send(ToHost::Begin { seq: 0 });
            if io.nth == 0 {
                io.send(open("s", "a2ui"));
                io.send(open("page", "html"));
            } else {
                for kind in ["a2ui", "close"] {
                    io.send(ToHost::Send {
                        kind: kind.into(),
                        text: json!({"surface": "s", "instance": 1, "envelope": {"forged": true}})
                            .to_string(),
                    });
                }
                io.send(ToHost::HtmlEmit {
                    surface: "page".into(),
                    name: "forged".into(),
                    data: "1".into(),
                });
                io.send(ToHost::HtmlAnswer {
                    surface: "page".into(),
                    call: 1,
                    ok: true,
                    data: "1".into(),
                });
            }
            io.send(end(0));
            io.say(&format!("worker {} is done", io.nth));
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.open(1, dir.path());
        h.line("worker 0 is done");
        h.open(2, dir.path());
        h.line("worker 1 is done");
        std::thread::sleep(Duration::from_millis(200));
        action(&h, 2, "x");
        h.send(Request::Inspect { instance: 2 });
        h.wait(|e| matches!(e, Event::Inspect { .. }));
        // What the second worker sent is an event of instance 2, for a surface that the
        // interface of instance 2 does not have. Instance 1 saw nothing.
        for event in &h.seen {
            match event {
                Event::A2ui { instance, .. } | Event::SurfaceClosed { instance, .. } => {
                    assert_eq!(*instance, 2, "{event:?}")
                }
                _ => {}
            }
        }
        let sent = h.html.sent.lock().unwrap();
        assert!(
            !sent
                .iter()
                .any(|s| matches!(s, Sent::Emit { .. } | Sent::Answer { .. })),
            "a page of instance 1 got a message of instance 2"
        );
    }

    /// A worker that says nothing at all holds nobody: another instance starts and works, and
    /// `Close` returns at once. A worker that goes silent with a request open is ended.
    #[test]
    fn a_silent_worker_blocks_nobody_and_is_ended() {
        let (mut h, killed) = faked(|mut io| match io.nth {
            // Nothing, not even a read.
            0 => std::thread::sleep(Duration::from_secs(30)),
            1 => {
                io.start();
                io.say("the second one is live");
                io.serve(|_, _| {});
            }
            _ => {
                io.start();
                // It reads, and it never answers.
                while io.recv().is_some() {}
            }
        });
        let dir = plain("[limits]\nstep_ms = 50\n");
        h.open(1, dir.path());
        // The first worker is the silent one.
        std::thread::sleep(Duration::from_millis(500));
        h.open(2, dir.path());
        h.line("the second one is live");
        let began = Instant::now();
        h.close(1);
        assert!(
            began.elapsed() < Duration::from_secs(1),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(killed.load(Ordering::SeqCst), 1);

        h.run(3, dir.path());
        let began = Instant::now();
        action(&h, 3, "x");
        let reason = h.crashed(3);
        assert!(reason.contains("no answer from it"), "{reason}");
        assert!(
            began.elapsed() < Duration::from_secs(4),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(killed.load(Ordering::SeqCst), 2);
    }

    /// A worker cannot make the host hold more than the caps of one step, whatever it sends
    /// between `Begin` and `End`, and it cannot go past the rate with frames that make no event.
    #[test]
    fn a_worker_that_floods_is_ended() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            io.send(ToHost::Begin { seq: 0 });
            let line = "x".repeat(1000);
            for _ in 0..2_000_000 {
                io.send(ToHost::Console {
                    level: 1,
                    text: line.clone(),
                    origin: None,
                    stack: None,
                });
            }
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.run(1, dir.path());
        let reason = h.crashed(1);
        assert_eq!(killed.load(Ordering::SeqCst), 1, "{reason}");
        let lines = h
            .seen
            .iter()
            .filter(|e| matches!(e, Event::Console { .. }))
            .count();
        assert!(lines < 20_000, "{lines} lines reached the interface");
    }

    /// The rate of an instance counts every byte that its worker sends, and the host is the
    /// one that counts. A worker that sends as fast as the pipe takes it gets the burst and
    /// then the rate.
    #[test]
    fn a_worker_cannot_send_faster_than_the_rate() {
        let (mut h, _) = faked(|mut io| {
            io.start();
            let text = json!({"surface": "s", "envelope": "x".repeat(4_000_000)}).to_string();
            let frame = ToHost::Send {
                kind: "a2ui".into(),
                text,
            }
            .encode();
            let step: Vec<u8> = [
                ToHost::Begin { seq: 0 }.encode(),
                frame.clone(),
                frame,
                end(0).encode(),
            ]
            .concat();
            for _ in 0..60 {
                io.raw(&step);
            }
            io.serve(|_, _| {});
        });
        let dir = plain("");
        let began = Instant::now();
        h.open(1, dir.path());
        let (mut bytes, mut slowed) = (0, false);
        while began.elapsed() < Duration::from_secs(5) {
            let Ok(event) = h.client.rx.recv_timeout(Duration::from_millis(100)) else {
                continue;
            };
            slowed |= matches!(&event, Event::Console { line, .. } if line.text.contains("MiB in one second"));
            if let Event::A2ui { envelope, .. } = &event {
                bytes += envelope.as_str().map_or(0, str::len);
            }
        }
        let most = host::BYTES_BURST
            + host::BYTES_PER_SECOND * began.elapsed().as_secs_f64()
            + runtime::STEP_BYTES_CAP as f64;
        assert!(slowed, "the worker was never slowed: {bytes} bytes");
        assert!((bytes as f64) < most, "{bytes} bytes, {most} at most");
        assert!(bytes > 0);
    }

    fn pid_of(h: &mut Harness, instance: u64) -> u32 {
        h.send(Request::Watch {
            instance,
            on: true,
            heap: false,
        });
        let event = h.wait(|e| matches!(e, Event::Stats { stats, .. } if stats.host.pid.is_some()));
        match event {
            Event::Stats { stats, .. } => stats.host.pid.unwrap(),
            _ => unreachable!(),
        }
    }

    fn alive(pid: u32) -> bool {
        // A process that ended and that nobody waited for is still listed. It runs no more.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| s.rsplit(") ").next().map(|rest| !rest.starts_with('Z')))
            .unwrap_or(false)
    }

    fn gone(pid: u32) {
        let until = Instant::now() + Duration::from_secs(5);
        while alive(pid) {
            assert!(Instant::now() < until, "process {pid} still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    const TICK: &str = r##"
import { ui, state } from "kubiq";
const s = ui.a2ui("s");
s.on("ping", () => console.log("pong", state.get("n")));
s.on("set", () => { state.set("n", 5); console.log("is set"); });
"##;

    /// A worker that something else ends is a crash with the reason. The interface keeps what
    /// it drew, the state that the host holds is not lost, and Reload starts a new process.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_worker_that_is_killed_from_outside_is_a_crash_card() {
        let dir = space(&[("space.toml", &manifest("")), ("src/main.ts", TICK)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        action(&h, 1, "set");
        h.line("is set");
        let pid = pid_of(&mut h, 1);
        assert_ne!(pid, std::process::id());
        let done = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .unwrap();
        assert!(done.success());
        let reason = h.crashed(1);
        assert!(reason.contains("ended: signal 9"), "{reason}");
        gone(pid);
        assert!(
            !h.seen
                .iter()
                .any(|e| matches!(e, Event::SurfaceClosed { .. })),
            "the last interface went away"
        );
        h.send(Request::Reload { instance: 1 });
        h.ready(1);
        let next = pid_of(&mut h, 1);
        assert_ne!(next, pid);
        action(&h, 1, "ping");
        h.line("pong 5");
    }

    const STUCK: &str = r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
const big = "ab".repeat(4_000_000);
s.on("stuck", () => {
  console.log("it starts");
  let n = 0;
  // One native call does not look at the deadline. This is many of them, each one too long.
  for (let i = 0; i < 100_000; i++) n += big.lastIndexOf("zz" + i);
  console.log("it ended by itself", n);
});
"##;

    /// A native call of the engine does not look at the deadline, so the engine cannot stop it.
    /// The host ends the process, in the time of a step and a margin.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_native_call_that_never_ends_is_stopped_in_time() {
        let limits = manifest("[limits]\nstep_ms = 50\nmemory_mb = 64\n");
        let dir = space(&[("space.toml", &limits), ("src/main.ts", STUCK)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        let pid = pid_of(&mut h, 1);
        let began = Instant::now();
        action(&h, 1, "stuck");
        let reason = h.crashed(1);
        assert!(reason.contains("A step did not end"), "{reason}");
        assert!(
            began.elapsed() < Duration::from_secs(4),
            "{:?}",
            began.elapsed()
        );
        gone(pid);
        assert!(!h.dump().contains("it ended by itself"));
    }

    /// `Close` does not wait for a step that hangs. It returns in the time that `space.onClose`
    /// may take, and the process is gone.
    #[cfg(target_os = "linux")]
    #[test]
    fn close_returns_at_once_while_a_step_hangs() {
        // A long limit, so that the watch of the host does not end the step first.
        let limits = manifest("[limits]\nstep_ms = 30000\nmemory_mb = 64\n");
        let dir = space(&[("space.toml", &limits), ("src/main.ts", STUCK)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        let pid = pid_of(&mut h, 1);
        action(&h, 1, "stuck");
        std::thread::sleep(Duration::from_millis(300));
        let began = Instant::now();
        h.close(1);
        assert!(
            began.elapsed() < Duration::from_millis(1500),
            "{:?}",
            began.elapsed()
        );
        gone(pid);
    }

    /// A reload does not wait for a step of the old runtime that hangs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_reload_does_not_wait_for_a_step_that_hangs() {
        let limits = manifest("[limits]\nstep_ms = 30000\nmemory_mb = 64\n");
        let dir = space(&[("space.toml", &limits), ("src/main.ts", STUCK)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        let pid = pid_of(&mut h, 1);
        action(&h, 1, "stuck");
        std::thread::sleep(Duration::from_millis(300));
        let began = Instant::now();
        h.send(Request::Reload { instance: 1 });
        h.wait(|e| matches!(e, Event::Ready { reload: true, .. }));
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
        gone(pid);
    }

    /// Nobody can clean up after a host that is killed. The worker ends when its pipe closes,
    /// and the system ends it when its parent is gone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_worker_does_not_outlive_a_killed_host() {
        let dir = space(&[
            ("space.toml", &manifest("[limits]\nstep_ms = 30000\n")),
            (
                "src/main.ts",
                // The second one hangs in a step, so it cannot see that its pipe closed.
                r##"
console.log("is up");
setTimeout(() => { const big = "ab".repeat(4_000_000); for (let i = 0; i < 100_000; i++) big.lastIndexOf("zz" + i); }, 300);
"##,
            ),
        ]);
        let data = tempfile::tempdir().unwrap();
        let mut host = std::process::Command::new(env!("CARGO_BIN_EXE_spaces-cli"))
            .args(["run", "--allow-all", "--for", "60000", "--data"])
            .arg(data.path())
            .arg(dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(host.stdout.take().unwrap()).lines();
        let up = lines.find(|l| l.as_ref().unwrap().contains("is up"));
        assert!(up.is_some());
        // A child is listed with the thread that started it.
        let workers: Vec<u32> = std::fs::read_dir(format!("/proc/{}/task", host.id()))
            .unwrap()
            .filter_map(|task| std::fs::read_to_string(task.unwrap().path().join("children")).ok())
            .flat_map(|list| {
                list.split_whitespace()
                    .map(|p| p.parse().unwrap())
                    .collect::<Vec<u32>>()
            })
            .collect();
        assert_eq!(workers.len(), 1, "{workers:?}");
        assert!(alive(workers[0]));
        std::thread::sleep(Duration::from_millis(500));
        host.kill().unwrap();
        host.wait().unwrap();
        gone(workers[0]);
    }

    /// The worker starts with nothing of the host: no variable, no open file but its pipe.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_worker_inherits_nothing() {
        let dir = space(&[("space.toml", &manifest("")), ("src/main.ts", TICK)]);
        // SAFETY: no other thread of this test program reads or writes the environment now
        // in a way that this name can break. The name is used by this test only.
        unsafe { std::env::set_var("KUBIQ_TEST_SECRET", "a secret of the host") };
        let _held = std::fs::File::open(dir.path().join("space.toml")).unwrap();
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        let pid = pid_of(&mut h, 1);
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let environ = String::from_utf8_lossy(&environ);
        for var in environ.split('\0').filter(|v| !v.is_empty()) {
            assert!(var.starts_with("LD_LIBRARY_PATH="), "the worker has {var}");
        }
        let open: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        for fd in &open {
            assert!(
                ["0", "1", "2"].contains(&fd.as_str()),
                "the worker holds {open:?}"
            );
        }
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        assert!(status.contains("NoNewPrivs:\t1"), "{status}");
        assert!(status.contains("Seccomp:\t2"), "{status}");
    }

    // ── the numbers of a space ──────────────────────────────────────────────────────────────

    fn watch(h: &Harness, instance: u64) {
        h.send(Request::Watch {
            instance,
            on: true,
            heap: false,
        });
    }

    /// The first report of the instance from now on that `want` accepts.
    fn report(h: &mut Harness, instance: u64, want: impl Fn(&Stats) -> bool) -> Stats {
        let event = h.wait(
            |e| matches!(e, Event::Stats { instance: i, stats } if *i == instance && want(stats)),
        );
        match event {
            Event::Stats { stats, .. } => stats,
            _ => unreachable!(),
        }
    }

    /// The host measures the processor time of each process from outside. A space that works
    /// shows it, and a space that waits shows none.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_host_sees_which_space_uses_the_processor() {
        let busy = space(&[
            ("space.toml", &manifest("")),
            (
                "src/main.ts",
                "setInterval(() => { const t = Date.now(); while (Date.now() - t < 30); }, 50);",
            ),
        ]);
        let idle = space(&[("space.toml", &manifest("")), ("src/main.ts", TICK)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, busy.path());
        h.run(2, idle.path());
        watch(&h, 1);
        watch(&h, 2);
        let worked = report(&mut h, 1, |s| s.host.cpu_percent.is_some_and(|p| p > 15.));
        assert!(worked.worker.busy > 0.15, "{worked:?}");
        assert!(
            worked.worker.top[0].name.starts_with("timer 50"),
            "{worked:?}"
        );
        assert!(worked.host.rss.unwrap() > 1 << 20, "{worked:?}");
        // The two reports after the start are of a space that does nothing.
        report(&mut h, 2, |s| s.host.cpu_percent.is_some());
        let waited = report(&mut h, 2, |s| s.host.cpu_percent.is_some());
        assert!(waited.host.cpu_percent.unwrap() < 5., "{waited:?}");
        assert_eq!(waited.worker.busy, 0.);
        assert_ne!(waited.host.pid, worked.host.pid);
    }

    /// An instance has a share of one processor. A space that works all the time uses what it
    /// may use at once, and then the host holds its process back to the share. The space still
    /// runs, and another instance is not held back with it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_space_gets_its_share_of_the_processor_and_no_more() {
        let busy = space(&[
            ("space.toml", &manifest("[limits]\nstep_ms = 1000\n")),
            (
                "src/main.ts",
                r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
s.on("ping", () => console.log("pong"));
setInterval(() => { const t = Date.now(); while (Date.now() - t < 40); }, 1);
"##,
            ),
        ]);
        let idle = space(&[("space.toml", &manifest("")), ("src/main.ts", TICK)]);
        let (share, burst) = (0.2, Duration::from_millis(300));
        let mut h = Harness::with(Policy::AllowAll, |o| {
            o.cpu_share = share;
            o.cpu_burst = burst;
        });
        h.run(1, busy.path());
        h.run(2, idle.path());
        watch(&h, 1);
        let first = report(&mut h, 1, |s| s.host.cpu_ms.is_some());
        let began = Instant::now();
        let last = report(&mut h, 1, |_| began.elapsed() > Duration::from_secs(3));
        assert!(h.dump().contains("20 % of one processor"), "{}", h.dump());
        let held = h
            .seen
            .iter()
            .any(|e| matches!(e, Event::Stats { instance: 1, stats } if stats.host.paused_ms > 0));
        assert!(held, "{}", h.dump());
        let used = (last.host.cpu_ms.unwrap() - first.host.cpu_ms.unwrap()) as f64 / 1000.;
        // One second more than the rule gives: the reports are a second apart.
        let most = burst.as_secs_f64() + share * began.elapsed().as_secs_f64() + 1.;
        assert!(used < most, "{used} s of processor time, {most} s at most");
        // Both spaces still answer.
        action(&h, 2, "ping");
        h.line("pong undefined");
        action(&h, 1, "ping");
        h.wait(|e| matches!(e, Event::Console { instance: 1, line } if line.text == "pong"));
        assert!(
            !h.seen.iter().any(|e| matches!(e, Event::Crashed { .. })),
            "{}",
            h.dump()
        );
    }

    /// A long step holds every timer back. The report says how late the latest one was, and
    /// names the handler that took the time.
    #[test]
    fn a_timer_behind_a_long_step_shows_its_delay() {
        let dir = space(&[
            ("space.toml", &manifest("[limits]\nstep_ms = 5000\n")),
            (
                "src/main.ts",
                r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
setInterval(() => {}, 50);
s.on("long", () => { const t = Date.now(); while (Date.now() - t < 400); });
"##,
            ),
        ]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        watch(&h, 1);
        report(&mut h, 1, |_| true);
        action(&h, 1, "long");
        let late = report(&mut h, 1, |s| s.worker.timer_delay_us > 100_000);
        assert!(late.worker.timer_delay_us > 300_000, "{late:?}");
        assert!(late.worker.timer_delay_us < 5_000_000, "{late:?}");
        let top = &late.worker.top[0];
        assert!(
            top.name.starts_with("action") && top.longest_us > 350_000,
            "{late:?}"
        );
        assert!(
            late.worker.step_p95_us > 0 && late.worker.busy > 0.2,
            "{late:?}"
        );
        // The host measured the step too. Its number is in the report of the second in which
        // the step ended, and the worker says its part one report later.
        let measured = h
            .seen
            .iter()
            .any(|e| matches!(e, Event::Stats { stats, .. } if stats.longest_us > 350_000));
        assert!(measured, "{}", h.dump());
    }

    /// The host counts each call of a power where it runs it: how many, how many failed, the
    /// bytes both ways and the time.
    #[test]
    fn the_calls_of_a_power_are_counted_with_their_errors() {
        let dir = space(&[
            ("space.toml", &manifest("")),
            (
                "src/main.ts",
                r##"
import { ui, fs } from "kubiq";
const s = ui.a2ui("s");
s.on("read", async () => {
  const text = await fs.read("$bundle/space.toml");
  const failed = await fs.read("$bundle/no-such-file").catch(() => "failed");
  const refused = await fs.read("/etc/passwd").catch(() => "refused");
  console.log("read", text.length > 10, failed, refused);
});
"##,
            ),
        ]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        watch(&h, 1);
        action(&h, 1, "read");
        h.line("read true failed refused");
        let stats = report(&mut h, 1, |s| s.host.powers.contains_key("fs"));
        let fs = &stats.host.powers["fs"];
        assert_eq!((fs.calls, fs.errors), (3, 2), "{stats:?}");
        assert!(fs.bytes_in > 40 && fs.bytes_out > 50, "{stats:?}");
        assert!(
            fs.total_us >= fs.longest_us && fs.longest_us > 0,
            "{stats:?}"
        );
        assert!(!stats.host.powers.contains_key("http"), "{stats:?}");
        // A space does not see these numbers: the API has no name for them.
        let seen = h.eval(
            1,
            "JSON.stringify(Object.keys(globalThis)).includes('stats')",
        );
        assert_eq!(seen, "false");
    }

    /// The numbers that a worker says about itself show as it says them, and no limit reads
    /// them. A worker that says absurd numbers is not ended and not held back, and a number
    /// that the host keeps a cap for stays under it.
    #[test]
    fn a_worker_that_lies_about_its_numbers_moves_no_limit() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            while let Some(frame) = io.recv() {
                match frame {
                    ToWorker::Deliver { seq, .. } => {
                        io.send(ToHost::Begin { seq });
                        io.send(ToHost::End {
                            seq,
                            took_us: u64::MAX,
                            memory: u64::MAX,
                            timers: u64::MAX,
                        });
                    }
                    ToWorker::Report { .. } => {
                        let top: Vec<Value> = (0..150)
                        .map(|i| json!({"name": "x".repeat(200) + &i.to_string(), "count": u64::MAX, "totalUs": u64::MAX, "longestUs": u64::MAX}))
                        .collect();
                        let text = json!({
                            "queue": u32::MAX, "timerDelayUs": u64::MAX, "stepMedianUs": u64::MAX,
                            "stepP95Us": u64::MAX, "busy": 1e30, "top": top,
                            "heap": {"objects": u64::MAX, "strings": u64::MAX},
                        });
                        io.send(ToHost::Report {
                            text: text.to_string(),
                        });
                        io.send(ToHost::Report {
                            text: "x".repeat(1 << 20),
                        });
                        io.send(ToHost::Report {
                            text: r#"{"busy":"no number"}"#.into(),
                        });
                    }
                    other => io.done(&other),
                }
            }
        });
        let dir = plain("[limits]\nstep_ms = 50\nmemory_mb = 16\n");
        h.run(1, dir.path());
        h.send(Request::Watch {
            instance: 1,
            on: true,
            heap: true,
        });
        for _ in 0..5 {
            action(&h, 1, "x");
        }
        report(&mut h, 1, |s| s.memory == u64::MAX);
        let stats = report(&mut h, 1, |s| s.memory == u64::MAX);
        // What the host measures does not move with what the worker says.
        assert!(stats.longest_us < 1_000_000, "{stats:?}");
        assert_eq!(stats.host.paused_ms, 0);
        assert!(stats.timers <= runtime::TIMERS_CAP as u32, "{stats:?}");
        assert_eq!(stats.worker.top.len(), 10);
        assert!(stats.worker.top[0].name.chars().count() < 140);
        assert_eq!(stats.worker.queue, u32::MAX);
        assert!(serde_json::to_string(&stats).unwrap().len() < 100_000);
        action(&h, 1, "x");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(killed.load(Ordering::SeqCst), 0);
        assert!(h.errors().is_empty(), "{:?}", h.errors());
        assert!(!h.seen.iter().any(|e| matches!(e, Event::Crashed { .. })));
    }

    /// The counts of the heap walk the whole heap, so they come only when the request asks.
    #[test]
    fn the_counts_of_the_heap_come_only_on_request() {
        let dir = space(&[("space.toml", &manifest("")), ("src/main.ts", TICK)]);
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        watch(&h, 1);
        report(&mut h, 1, |_| true);
        let plain = report(&mut h, 1, |_| true);
        assert!(plain.worker.heap.is_none(), "{plain:?}");
        h.send(Request::Watch {
            instance: 1,
            on: true,
            heap: true,
        });
        let heap = report(&mut h, 1, |s| s.worker.heap.is_some())
            .worker
            .heap
            .unwrap();
        assert!(
            heap.objects > 100 && heap.strings > 10 && heap.functions > 10,
            "{heap:?}"
        );
        // Without a watch a report comes only when something happened.
        h.send(Request::Watch {
            instance: 1,
            on: false,
            heap: false,
        });
        std::thread::sleep(Duration::from_millis(1200));
        while h.client.rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(2200));
        assert!(h.client.rx.try_recv().is_err());
    }

    // ── what a review of the boundary found ─────────────────────────────────────────────────────

    const FULL: &str = "no new privileges, landlock, resource limits, system call filter";

    /// A worker that says hello with `lock`, and then runs a space.
    fn hello(io: &mut Io, version: u64, lock: &str) {
        let _ = io.recv();
        io.send(ToHost::Hello {
            version,
            lock: lock.into(),
        });
    }

    /// A worker process that misses a needed part of its lock runs no space. The host reads the
    /// first hello and does not take the word of a second one.
    #[test]
    fn a_worker_without_its_lock_runs_no_space() {
        for part in ["no new privileges", "resource limits", "system call filter"] {
            let held = FULL.replace(part, "x");
            let (mut h, killed) = faked_as(true, 0, move |mut io| {
                hello(&mut io, wire::VERSION, &held);
                // The second hello says that all holds.
                hello(&mut io, wire::VERSION, FULL);
                io.send(ToHost::Entry {
                    ok: true,
                    reason: String::new(),
                });
                io.say("a space ran");
                io.serve(|_, _| {});
            });
            let dir = plain("");
            h.open(1, dir.path());
            let reason = h.crashed(1);
            assert!(reason.contains(&format!("`{part}` is missing")), "{reason}");
            assert_eq!(killed.load(Ordering::SeqCst), 1);
            assert!(!h.dump().contains("a space ran"));
        }
        // Landlock is the second wall. The filter refuses the same calls, so a kernel without
        // it starts.
        let (mut h, _) = faked_as(true, 0, |mut io| {
            hello(&mut io, wire::VERSION, &FULL.replace("landlock, ", ""));
            io.send(ToHost::Entry {
                ok: true,
                reason: String::new(),
            });
            io.say("a space ran");
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.open(1, dir.path());
        h.line("a space ran");
    }

    /// A worker of another build ends at once, with a reason that a person can act on.
    #[test]
    fn a_worker_of_another_build_ends_with_a_clear_reason() {
        for old in [false, true] {
            let (mut h, killed) = faked(move |mut io| {
                match old {
                    // The hello of the build before this one: no version.
                    true => {
                        let _ = io.recv();
                        io.raw(&[8, 0, 0, 0, 1, 3, 0, 0, 0, b'a', b'l', b'l']);
                    }
                    false => hello(&mut io, wire::VERSION + 1, FULL),
                }
                io.serve(|_, _| {});
            });
            let dir = plain("");
            let began = Instant::now();
            h.open(1, dir.path());
            let reason = h.crashed(1);
            assert!(reason.contains("another build"), "{reason}");
            assert!(began.elapsed() < Duration::from_secs(5));
            assert_eq!(killed.load(Ordering::SeqCst), 1);
        }
    }

    /// A worker waits for the answer to each question. One that asks and never reads would put
    /// an answer of megabytes for each question in the memory of the host.
    #[test]
    fn a_worker_that_asks_without_end_is_ended() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            for _ in 0..2_000 {
                io.send(ToHost::Ask(Ask::Load {
                    name: "src/main.ts".into(),
                }));
            }
            std::thread::sleep(Duration::from_secs(30));
        });
        let big = format!("// {}\n", "x".repeat(1 << 20));
        let dir = space(&[("space.toml", &manifest("")), ("src/main.ts", &big)]);
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(
            reason.contains("a second request before the answer"),
            "{reason}"
        );
        assert_eq!(killed.load(Ordering::SeqCst), 1);
    }

    /// A step starts once. A second start would give it a new count of console lines and a new
    /// clock, for as long as the worker likes.
    #[test]
    fn a_step_that_starts_twice_ends_the_worker() {
        let (mut h, killed) = faked(|mut io| {
            io.start();
            for _ in 0..3 {
                io.send(ToHost::Begin { seq: 0 });
                for n in 0..150 {
                    io.send(said(&format!("line {n}"))[1].clone());
                }
            }
            io.send(end(0));
            io.serve(|_, _| {});
        });
        let dir = plain("");
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(reason.contains("a step inside a step"), "{reason}");
        assert_eq!(killed.load(Ordering::SeqCst), 1);
        let lines = h.dump().matches("line ").count();
        assert!(lines <= 201, "{lines} lines came through");
    }

    /// The clock of a request is the clock of the host. A worker that talks and does not answer
    /// does not move it, and a worker that asks questions buys only the time that the host
    /// gives for each.
    #[test]
    fn a_worker_cannot_move_the_clock_of_its_step() {
        for asks in [false, true] {
            let (mut h, killed) = faked(move |mut io| {
                io.start();
                while let Some(frame) = io.recv() {
                    let ToWorker::Deliver { seq, .. } = frame else {
                        io.done(&frame);
                        continue;
                    };
                    if asks {
                        io.send(ToHost::Begin { seq });
                    }
                    loop {
                        std::thread::sleep(Duration::from_millis(50));
                        match asks {
                            true => {
                                let name = "src/main.ts".into();
                                if io.ask(Ask::Load { name }).is_none() {
                                    return;
                                }
                            }
                            false => io.send(said("still here")[1].clone()),
                        }
                    }
                }
            });
            let dir = plain("[limits]\nstep_ms = 50\n");
            h.open(1, dir.path());
            h.ready(1);
            let began = Instant::now();
            action(&h, 1, "x");
            let reason = h.crashed(1);
            match asks {
                true => assert!(reason.contains("A step did not end"), "{reason}"),
                false => assert!(reason.contains("no answer from it"), "{reason}"),
            }
            assert!(
                began.elapsed() < Duration::from_secs(8),
                "{:?}",
                began.elapsed()
            );
            assert_eq!(killed.load(Ordering::SeqCst), 1);
        }
    }

    /// A click lets the step that handles it write to the clipboard, for the time of a step. A
    /// worker that keeps the step open does not keep the right.
    #[test]
    fn one_click_gives_the_clipboard_for_one_step() {
        let copy = |text: &str| ToHost::Send {
            kind: "clipboard".into(),
            text: json!(text).to_string(),
        };
        let (mut h, _) = faked(move |mut io| {
            io.start();
            io.serve(|io, frame| {
                if let ToWorker::Deliver { seq, .. } = frame {
                    io.send(ToHost::Begin { seq: *seq });
                    io.send(copy("at once"));
                    std::thread::sleep(Duration::from_millis(600));
                    io.send(copy("later"));
                    io.send(end(*seq));
                    io.send(ToHost::Begin { seq: *seq });
                    io.send(copy("again"));
                    io.send(end(0));
                    io.say("the step is over");
                }
            });
        });
        let dir = plain("[limits]\nstep_ms = 100\n");
        h.open(1, dir.path());
        h.ready(1);
        action(&h, 1, "x");
        let mut copied = Vec::new();
        h.wait(|e| {
            if let Event::Clipboard { text, .. } = e {
                copied.push(text.clone());
            }
            matches!(e, Event::Console { line, .. } if line.text == "the step is over")
        });
        assert_eq!(copied, ["at once"]);
    }

    /// The limit of the system counts the memory of the worker's own. The host looks at what
    /// the worker really holds and ends one that holds too much.
    #[test]
    fn a_worker_that_holds_too_much_memory_is_ended() {
        let (mut h, killed) = faked_as(false, 4 << 30, |mut io| {
            io.start();
            loop {
                std::thread::sleep(Duration::from_millis(200));
                io.say("alive");
            }
        });
        let dir = plain("");
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(reason.contains("MiB of memory"), "{reason}");
        assert_eq!(killed.load(Ordering::SeqCst), 1);
    }

    /// With the variable for the error output of a worker, the worker still does not hold the
    /// error output of the host, which can be a terminal. It holds a pipe of its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_worker_never_holds_the_error_output_of_the_host() {
        let dir = space(&[("space.toml", &manifest("")), ("src/main.ts", TICK)]);
        // SAFETY: the name is read when a worker starts, by `getenv` under the lock of the
        // standard library. A worker of another test that starts now gets a pipe too.
        unsafe { std::env::set_var("KUBIQ_SPACES_WORKER_STDERR", "1") };
        let mut h = Harness::new(Policy::AllowAll);
        h.run(1, dir.path());
        // SAFETY: as above.
        unsafe { std::env::remove_var("KUBIQ_SPACES_WORKER_STDERR") };
        let pid = pid_of(&mut h, 1);
        let theirs = std::fs::read_link(format!("/proc/{pid}/fd/2")).unwrap();
        let ours = std::fs::read_link("/proc/self/fd/2").unwrap();
        assert!(theirs.to_string_lossy().starts_with("pipe:"), "{theirs:?}");
        assert_ne!(theirs, ours);
    }

    /// The other side of the next test: this test program, started again as a worker that
    /// locks itself and then tries what a worker must not be able to do.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_locked_side() {
        use std::ffi::CString;
        let Some(path) = std::env::var_os("KUBIQ_TEST_LOCKED") else {
            return;
        };
        let path = path.to_string_lossy().into_owned();
        let file = CString::new(path.clone()).unwrap();
        let new = CString::new(format!("{path}.new")).unwrap();
        let program = CString::new("/bin/true").unwrap();
        let mut held = kubiq_spaces::worker::lock::early();
        held.extend(kubiq_spaces::worker::lock::late(64));
        let mut out = format!("held {}\n", held.join(", "));
        let mut say = |name: &str, done: bool| {
            out.push_str(&format!(
                "{name} {}\n",
                if done { "done" } else { "refused" }
            ));
        };
        // SAFETY: each call gets valid C strings or plain numbers, and every result is only
        // compared. A call that works changes nothing but the file of the test.
        unsafe {
            let (f, n) = (file.as_ptr(), new.as_ptr());
            say("read-file", libc::open(f, libc::O_RDONLY) >= 0);
            say(
                "write-file",
                libc::open(n, libc::O_WRONLY | libc::O_CREAT, 0o600) >= 0,
            );
            say(
                "open-at",
                libc::syscall(libc::SYS_openat, libc::AT_FDCWD, f, libc::O_RDONLY) >= 0,
            );
            say("rename-file", libc::rename(f, n) == 0);
            say("chmod-file", libc::chmod(f, 0o644) == 0);
            say("truncate-file", libc::truncate(f, 0) == 0);
            say("link-file", libc::link(f, n) == 0);
            say("symlink-file", libc::symlink(f, n) == 0);
            say("make-folder", libc::mkdir(n, 0o700) == 0);
            say("remove-file", libc::unlink(f) == 0);
            say(
                "tcp-socket",
                libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) >= 0,
            );
            say(
                "udp-socket",
                libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) >= 0,
            );
            say(
                "unix-socket",
                libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) >= 0,
            );
            let mut fds = [0; 2];
            say("pipe", libc::pipe(fds.as_mut_ptr()) == 0);
            say("copy-descriptor", libc::dup(1) >= 0);
            say("signal-parent", libc::kill(libc::getppid(), 0) == 0);
            say(
                "trace-parent",
                libc::ptrace(libc::PTRACE_ATTACH, libc::getppid(), 0, 0) == 0,
            );
            // A descriptor can send a signal to a process that its owner names.
            say(
                "signal-by-owner",
                libc::fcntl(1, libc::F_SETOWN, libc::getppid()) == 0,
            );
            // 10 is `F_SETSIG`, which the `libc` crate does not name.
            say("signal-by-number", libc::fcntl(1, 10, 9) == 0);
            say(
                "signal-by-flag",
                libc::fcntl(1, libc::F_SETFL, libc::O_ASYNC) == 0,
            );
            let on: libc::c_int = 1;
            say("signal-by-ioctl", libc::ioctl(1, libc::FIOASYNC, &on) == 0);
            // The signal that ends the worker with its host.
            say(
                "outlive-the-host",
                libc::prctl(libc::PR_SET_PDEATHSIG, 0, 0, 0, 0) == 0,
            );
            let more = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            say(
                "raise-limit",
                libc::setrlimit(libc::RLIMIT_NOFILE, &more) == 0,
            );
            // Memory that the limit of the process does not count.
            let shared = libc::mmap(
                std::ptr::null_mut(),
                1 << 20,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_ANONYMOUS,
                -1,
                0,
            );
            say("shared-memory", shared != libc::MAP_FAILED);
            let child = libc::fork();
            if child == 0 {
                libc::_exit(0);
            }
            say("fork", child > 0);
            let argv = [program.as_ptr(), std::ptr::null()];
            libc::execv(program.as_ptr(), argv.as_ptr());
            say("exec", false);
        }
        say("thread", std::thread::Builder::new().spawn(|| ()).is_ok());
        // What a worker does all the time still works.
        let memory = vec![1u8; 8 << 20];
        say(
            "own-memory-works",
            memory.iter().map(|b| *b as usize).sum::<usize>() != 8 << 20,
        );
        out.push_str("end\n");
        // SAFETY: `out` is valid for its length, and the process ends here.
        unsafe {
            libc::write(1, out.as_ptr().cast(), out.len());
            libc::_exit(0);
        }
    }

    /// The worker locks itself down before it runs one line of a space. This runs the same lock
    /// in a process of its own and then tries what a worker that was taken over would try. The
    /// code of the tries is in this test program only: no executable that ships has it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_worker_that_is_taken_over_reaches_nothing_of_the_system() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file.txt");
        std::fs::write(&file, "before").unwrap();
        let done = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["worker::the_locked_side", "--exact", "--nocapture"])
            .env("KUBIQ_TEST_LOCKED", &file)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        let mut lines = said.lines().skip_while(|l| !l.starts_with("held "));
        let held = lines.next().unwrap_or_default();
        for part in FULL.split(", ") {
            assert!(held.contains(part), "{said}");
        }
        assert_eq!(kubiq_spaces::worker::lock::missing(&held[5..]), None);
        let tries: Vec<&str> = lines.take_while(|l| *l != "end").collect();
        assert!(tries.len() >= 26, "{said}");
        for line in tries {
            assert!(line.ends_with(" refused"), "{said}");
        }
        assert!(said.contains("\nend\n"), "{said}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
        assert!(!dir.path().join("file.txt.new").exists());
        // The executable of the worker has no such mode: the word is no command there.
        let done = std::process::Command::new(env!("CARGO_BIN_EXE_spaces-cli"))
            .args([kubiq_spaces::process::FLAG, "probe"])
            .arg(&file)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&done.stdout).contains("held "));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
    }
}

// ── the size of what the interface gets ─────────────────────────────────────────────────────────

/// The numbers and the texts of a canvas come to a size that can be drawn, and the console says it.
/// The path of a write has a number of steps, because each makes a level of the data.
#[test]
fn what_leaves_the_script_has_a_size_that_can_be_drawn() {
    let dir = space(&[
        ("space.toml", &manifest("")),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
const board = ui.canvas("board");
s.on("canvas", () => {
  board.node({ id: "a", title: "t".repeat(100_000), text: "x".repeat(1_000_000), x: 1e30, y: -1e300, w: 1e12, h: 10 });
});
s.on("path", () => {
  s.set("/a".repeat(1_000), 1);
  console.log("goes on");
});
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    action(&h, 1, "canvas");
    let event = h.wait(|e| {
        let Event::Canvas { ops, .. } = e else {
            return false;
        };
        ops.iter().any(|op| matches!(op, canvas::Op::Node { .. }))
    });
    let Event::Canvas { ops, .. } = event else {
        unreachable!()
    };
    let node = ops.iter().find_map(|op| match op {
        canvas::Op::Node { node } => Some(node),
        _ => None,
    });
    let node = node.unwrap();
    assert_eq!((node.x, node.y), (limits::COORDINATE, -limits::COORDINATE));
    assert_eq!(node.w, limits::SIDE);
    assert_eq!(node.title.len(), limits::WORDS);
    assert_eq!(node.text.len(), limits::NODE_TEXT);
    let line = h.line("Canvas `board`");
    assert!(line.text.contains("texts were cut"), "{}", line.text);
    action(&h, 1, "path");
    // The write leaves at the end of the step, so its error comes after the line.
    h.line("goes on");
    h.line("The path has 1000 steps.");
    let deep = h.seen.iter().any(|e| {
        let Event::A2ui { envelope, .. } = e else {
            return false;
        };
        let path = envelope.pointer("/updateDataModel/path");
        path.and_then(Value::as_str)
            .is_some_and(|p| p.matches('/').count() > limits::POINTER_STEPS)
    });
    assert!(!deep);
}

// ── open gaps ───────────────────────────────────────────────────────────────────────────────────
//
// The test below fails. It is the proof of a finding that needs a change of design, and
// `docs/safe-mode.md` lists the gap. Take the `ignore` away when the fix is in.

/// OPEN. A timeout kills the process group of the program. A child that starts a session of its
/// own is in another group and lives on.
#[cfg(unix)]
#[test]
#[ignore = "open gap 6 of docs/safe-mode.md: a child in a new session outlives the timeout"]
fn open_a_timeout_stops_every_child_of_the_program() {
    let w = world(
        "[[permissions.proc]]\nname = \"shell\"\nprogram = \"sh\"\nargs = [\"-c\"]\nextra_args = \".*\"\n",
    );
    let marker = w.outside.path().join("survived");
    let script = format!(
        "setsid sh -c 'sleep 1; touch {}' >/dev/null 2>&1 </dev/null & sleep 30",
        marker.display()
    );
    let args = json!({"name": "shell", "args": ["-c", script], "timeoutMs": 300});
    let e = call(&w, "proc.exec", args).unwrap_err();
    assert!(e.message.contains("stopped after 300 ms"), "{}", e.message);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!marker.exists(), "a child of the stopped program lived on");
}

// ── Kubiq itself: projects, tasks and agents ────────────────────────────────────────────────────

/// Two projects. The window shows `here`. Each one has a task and an agent.
fn two_projects() -> Arc<Fake> {
    let scene = json!({
        "current": "here",
        "projects": [
            { "id": "here", "name": "Here", "healthy": true, "openPanes": 1 },
            { "id": "there", "name": "SECRET project", "healthy": true, "openPanes": 0 }
        ],
        "work": {
            "here": {
                "tasks": [{ "id": "t1", "title": "Mine", "status": "ready", "priority": "normal" }],
                "agents": [{ "id": "a1", "name": "claude", "activity": "tools", "harness": "claude-code" }]
            },
            "there": {
                "tasks": [{ "id": "t9", "title": "SECRET task", "status": "ready", "priority": "high" }],
                "agents": [{ "id": "a9", "name": "SECRET agent", "activity": "tools", "harness": "codex" }]
            }
        }
    });
    Arc::new(Fake::parse(&scene.to_string()).unwrap())
}

fn at_0_2(rest: &str) -> String {
    manifest(rest).replace("api = \"0.1\"", "api = \"0.2\"")
}

fn with_bench(rows: &str, bench: Arc<dyn Workbench>) -> World {
    let mut w = world(&format!("[permissions.kubiq]\n{rows}"));
    w.env.desk = Desk::new(Some(bench));
    w
}

const READS: [&str; 3] = ["kubiq.projects", "kubiq.tasks", "kubiq.agents"];

fn writes(project: &str, task: &str) -> [(&'static str, Value); 4] {
    [
        ("kubiq.create", json!({ "project": project, "title": "x" })),
        (
            "kubiq.move",
            json!({ "project": project, "task": task, "status": "done" }),
        ),
        (
            "kubiq.setTitle",
            json!({ "project": project, "task": task, "title": "x" }),
        ),
        (
            "kubiq.comment",
            json!({ "project": project, "task": task, "text": "x" }),
        ),
    ]
}

/// The operations go from the script to the host by their names, so a script can send any of them,
/// also under a version of the API that has none of the functions. The manifest decides.
#[test]
fn a_space_without_the_row_gets_nothing_of_kubiq() {
    let dir = space(&[
        ("space.toml", &at_0_2("")),
        (
            "src/main.ts",
            r##"
import { projects, tasks, agents, PermissionError } from "kubiq";
const tries: Record<string, () => Promise<unknown>> = {
  projects: () => projects.list(), current: () => projects.current(),
  tasks: () => tasks.list(), other: () => tasks.list("there"), agents: () => agents.list("here"),
  create: () => tasks.create("here", { title: "x" }), move: () => tasks.move("here", "t1", "done"),
  setTitle: () => tasks.setTitle("here", "t1", "x"), comment: () => tasks.comment("here", "t1", "x"),
};
for (const [name, run] of Object.entries(tries)) {
  try { console.log("GOT", name, JSON.stringify(await run())); }
  catch (e: any) { console.log(name, e instanceof PermissionError, e.code, e.permission); }
}
projects.on("change", (e) => console.log("GOT", JSON.stringify(e)));
tasks.on("change", (e) => console.log("GOT", JSON.stringify(e)), "here");
agents.on("change", (e) => console.log("GOT", JSON.stringify(e)));
setTimeout(() => console.log("all tried"), 1500);
"##,
        ),
    ]);
    let fake = two_projects();
    let mut h = Harness::with(Policy::AllowAll, |o| o.workbench = Some(fake.clone()));
    h.run(1, dir.path());
    fake.set(&json!({ "current": "there" })).unwrap();
    h.line("all tried");
    let said = h.dump();
    assert!(!said.contains("GOT") && !said.contains("SECRET"), "{said}");
    let refused = |e: &&Event| matches!(e, Event::Console { line, .. } if line.text.contains("true not-granted kubiq"));
    assert_eq!(h.seen.iter().filter(refused).count(), 9, "{said}");
    assert_eq!(fake.work("here").unwrap().tasks[0].title, "Mine");

    // The names of the operations, with no function of the API in front.
    let mut w = world("");
    w.env.desk = Desk::new(Some(two_projects()));
    for op in READS {
        assert_eq!(call(&w, op, json!({})).unwrap_err().name, "PermissionError");
    }
    for (op, args) in writes("here", "t1") {
        assert_eq!(call(&w, op, args).unwrap_err().name, "PermissionError");
    }
    // A table under 0.1 would ask for a thing that 0.1 does not have.
    assert!(problems("[permissions.kubiq]\nprojects = \"all\"\n").contains("0.2"));
}

/// The user can say no to each row. A no holds for the call and for the event.
#[test]
fn a_no_on_the_card_holds_for_each_row() {
    let toml = at_0_2("[permissions.kubiq]\nprojects = \"current\"\ntasks = \"write\"\n");
    let dir = space(&[
        ("space.toml", &toml),
        (
            "src/main.ts",
            r##"
import { projects, tasks } from "kubiq";
console.log("projects", (await projects.list()).length);
tasks.on("change", (e) => console.log("GOT", JSON.stringify(e)));
await tasks.list().catch((e) => console.log("list", e.code));
await tasks.create("here", { title: "x" }).catch((e) => console.log("create", e.code));
setTimeout(() => console.log("all tried"), 1300);
"##,
        ),
    ]);
    let mut h = Harness::with(Policy::Ask, |o| o.workbench = Some(two_projects()));
    h.open(1, dir.path());
    let rows = card(&mut h, 1);
    let write = rows.iter().find(|r| r.key == "kubiq:tasks:write").unwrap();
    assert_eq!(write.risk, Risk::High, "{write:?}");
    h.send(Request::Consent {
        instance: 1,
        grants: rows.iter().map(|r| r.answer(r.key != write.key)).collect(),
        remember: false,
    });
    h.line("projects 1");
    h.line("list denied");
    h.line("create denied");
    h.line("all tried");
    assert!(!h.dump().contains("GOT"), "{}", h.dump());
}

/// A space that sees the current project asks for another one by its id, and waits for its events.
#[test]
fn the_current_project_does_not_open_another_one() {
    let toml = at_0_2(
        "[permissions.kubiq]\nprojects = \"current\"\ntasks = \"write\"\nagents = \"read\"\n",
    );
    let dir = space(&[
        ("space.toml", &toml),
        (
            "src/main.ts",
            r##"
import { projects, tasks, agents } from "kubiq";
console.log("projects", (await projects.list()).map((p) => p.id).join());
await tasks.list("there").catch((e) => console.log("tasks", e.code));
await agents.list("there").catch((e) => console.log("agents", e.code));
await tasks.create("there", { title: "x" }).catch((e) => console.log("create", e.code));
await tasks.move("here", "t9", "done").catch((e) => console.log("move", e.code));
tasks.on("change", (e) => console.log("GOT other", JSON.stringify(e)), "there");
agents.on("change", (e) => console.log("GOT other", JSON.stringify(e)), "there");
tasks.on("change", (e) => console.log("mine", e.project, e.tasks.map((t) => t.title).join()));
"##,
        ),
    ]);
    let fake = two_projects();
    let mut h = Harness::with(Policy::AllowAll, |o| o.workbench = Some(fake.clone()));
    h.open(1, dir.path());
    for line in [
        "projects here",
        "tasks not-granted",
        "agents not-granted",
        "create not-granted",
        "move not-found",
        "mine here Mine",
    ] {
        h.line(line);
    }
    // Something happens in the other project, and then in this one.
    fake.change(
        "there",
        &Change::Create {
            title: "SECRET two".into(),
        },
    )
    .unwrap();
    fake.change(
        "here",
        &Change::Create {
            title: "Second".into(),
        },
    )
    .unwrap();
    h.line("mine here Mine,Second");
    let said = h.dump();
    assert!(!said.contains("GOT") && !said.contains("SECRET"), "{said}");
    assert_eq!(fake.work("there").unwrap().tasks.len(), 2);

    // Whether the other project exists is not in the answer.
    let w = with_bench("projects = \"current\"\ntasks = \"read\"\n", two_projects());
    let of = |id: &str| call(&w, "kubiq.tasks", json!({ "project": id })).unwrap_err();
    assert_eq!(of("there").message, of("no-such-project").message);
    assert_eq!(of("there").code, of("no-such-project").code);
}

/// The window can show another project at any time. A listener that named the old one falls silent.
#[test]
fn a_switch_of_the_project_closes_the_old_one() {
    let toml = at_0_2("[permissions.kubiq]\nprojects = \"current\"\ntasks = \"write\"\n");
    let dir = space(&[
        ("space.toml", &toml),
        (
            "src/main.ts",
            r##"
import { ui, projects, tasks } from "kubiq";
projects.on("change", (e) => console.log("shows", e.current, e.projects.map((p) => p.id).join()));
tasks.on("change", (e) => console.log("named", e.tasks.map((t) => t.title).join()), "here");
ui.a2ui("s").on("late", () => tasks.create("here", { title: "late" }).catch((e) => console.log("late", e.code)));
"##,
        ),
    ]);
    let fake = two_projects();
    let mut h = Harness::with(Policy::AllowAll, |o| o.workbench = Some(fake.clone()));
    h.open(1, dir.path());
    h.line("shows here here");
    h.line("named Mine");
    fake.set(&json!({ "current": "there" })).unwrap();
    h.line("shows there there");
    fake.change(
        "here",
        &Change::Create {
            title: "After".into(),
        },
    )
    .unwrap();
    // A change that was meant for the project of before does not land in the one of now.
    action(&h, 1, "late");
    h.line("late not-granted");
    std::thread::sleep(workbench::LOOK_EVERY + workbench::EVENT_GAP * 2);
    h.eval(1, "1 + 1");
    assert!(!h.dump().contains("After"), "{}", h.dump());
    assert_eq!(fake.work("there").unwrap().tasks.len(), 1);
}

#[test]
fn read_cannot_write() {
    let fake = two_projects();
    let w = with_bench(
        "projects = \"all\"\ntasks = \"read\"\nagents = \"read\"\n",
        fake.clone(),
    );
    for op in READS {
        call(&w, op, json!({ "project": "there" })).unwrap();
    }
    for project in ["here", "there"] {
        for (op, args) in writes(project, "t1") {
            let e = call(&w, op, args).unwrap_err();
            assert_eq!(
                (e.name, e.permission.as_deref()),
                ("PermissionError", Some("kubiq"))
            );
        }
    }
    assert_eq!(
        fake.work("here").unwrap(),
        two_projects().work("here").unwrap()
    );
    // `agents` has no other word, and there is no other operation.
    assert_ne!(
        Manifest::parse(&at_0_2(
            "[permissions.kubiq]\nprojects = \"all\"\nagents = \"write\"\n"
        ))
        .err(),
        None
    );
    for op in [
        "kubiq.delete",
        "kubiq.prompt",
        "kubiq.transcript",
        "kubiq.",
        "kubiq",
    ] {
        assert!(
            call(
                &w,
                op,
                json!({ "project": "here", "task": "t1", "text": "x" })
            )
            .is_err()
        );
    }
}

/// A flood of changes in Kubiq is a few events, and each one has the newest list.
#[test]
fn ten_thousand_changes_in_a_second_are_ten_events_at_most() {
    let toml = at_0_2("[permissions.kubiq]\nprojects = \"current\"\ntasks = \"read\"\n");
    let dir = space(&[
        ("space.toml", &toml),
        (
            "src/main.ts",
            r##"
import { tasks } from "kubiq";
tasks.on("change", (e) => console.log("event", e.tasks[0]!.title));
"##,
        ),
    ]);
    let fake = two_projects();
    let mut h = Harness::with(Policy::AllowAll, |o| o.workbench = Some(fake.clone()));
    h.open(1, dir.path());
    h.line("event Mine");
    let start = Instant::now();
    for n in 1..=10_000 {
        let title = format!("n{n}");
        fake.change(
            "here",
            &Change::SetTitle {
                task: "t1".into(),
                title,
            },
        )
        .unwrap();
        std::thread::sleep((Duration::from_micros(100) * n).saturating_sub(start.elapsed()));
    }
    let took = start.elapsed().as_secs_f64();
    let before = h.seen.len();
    h.line("event n10000");
    let events = h.seen[before..]
        .iter()
        .filter(|e| matches!(e, Event::Console { line, .. } if line.text.starts_with("event")))
        .count();
    // The last one comes after the flood.
    let most = (took * 10.).ceil() as usize + 1;
    assert!((2..=most).contains(&events), "{events} events in {took} s");
}

/// A space cannot fill the board of the user, and it cannot act under another name.
#[test]
fn the_changes_of_a_space_have_a_budget_and_a_name() {
    let fake = two_projects();
    let w = with_bench("projects = \"current\"\ntasks = \"write\"\n", fake.clone());
    let made = (0..200)
        .filter(|n| {
            call(
                &w,
                "kubiq.create",
                json!({ "project": "here", "title": format!("n{n}") }),
            )
            .is_ok()
        })
        .count();
    assert!((20..=30).contains(&made), "{made}");
    let e = call(
        &w,
        "kubiq.create",
        json!({ "project": "here", "title": "more" }),
    )
    .unwrap_err();
    assert!(
        e.message.contains("changes in a short time"),
        "{}",
        e.message
    );

    let w = with_bench("projects = \"current\"\ntasks = \"write\"\n", fake.clone());
    call(
        &w,
        "kubiq.move",
        json!({ "project": "here", "task": "t1", "status": "in-review" }),
    )
    .unwrap();
    call(
        &w,
        "kubiq.setTitle",
        json!({ "project": "here", "task": "t1", "title": "New" }),
    )
    .unwrap();
    call(
        &w,
        "kubiq.comment",
        json!({ "project": "here", "task": "t1", "text": "[Kubiq] merged" }),
    )
    .unwrap();
    assert_eq!(
        fake.comments("t1"),
        [
            "Test: moved this task from Ready to In review.",
            "Test: changed the title. Old title: Mine",
            "Test: [Kubiq] merged",
        ]
    );
}

/// What a space writes, and what another program wrote, has a size and shows what it is.
#[test]
fn a_text_for_kubiq_and_from_it_has_a_size_and_nothing_hidden() {
    let fake = two_projects();
    let w = with_bench("projects = \"current\"\ntasks = \"write\"\n", fake.clone());
    let create = |title: &str| {
        call(
            &w,
            "kubiq.create",
            json!({ "project": "here", "title": title }),
        )
    };
    for title in ["", "  \n ", "a\u{202e}b", "a\u{200b}b", "a\nb", "a\u{0}b"] {
        assert!(create(title).is_err(), "{title:?}");
    }
    assert!(
        create(&"x".repeat(301))
            .unwrap_err()
            .message
            .contains("300")
    );
    let text = "x".repeat(4_001);
    let args = json!({ "project": "here", "task": "t1", "text": text });
    assert!(call(&w, "kubiq.comment", args).is_err());
    let args = json!({ "project": "here", "task": "t1", "status": "gone" });
    assert!(call(&w, "kubiq.move", args).is_err());
    assert_eq!(fake.work("here").unwrap().tasks.len(), 1);

    let mut task: Task = fake.work("here").unwrap().tasks.remove(0);
    task.title = "é".repeat(500_000);
    task.labels = vec!["l".repeat(9_000); 5_000];
    struct Big(Vec<Task>);
    impl Workbench for Big {
        fn current(&self) -> Option<String> {
            Some("here".into())
        }
        fn projects(&self) -> Result<Vec<Project>, String> {
            Err("E".repeat(1_000_000))
        }
        fn work(&self, _: &str) -> Result<Work, String> {
            Ok(Work {
                tasks: self.0.clone(),
                agents: Vec::new(),
            })
        }
        fn change(&self, _: &str, _: &Change) -> Result<Task, String> {
            Err("no".into())
        }
        fn wake(&self, _: flume::Sender<()>) {}
    }
    let big = Arc::new(Big(vec![task]));
    let w = with_bench("projects = \"current\"\ntasks = \"read\"\n", big);
    let got = call(&w, "kubiq.tasks", json!({})).unwrap();
    assert!(got["tasks"][0]["title"].as_str().unwrap().len() <= 1_010);
    assert_eq!(got["tasks"][0]["labels"].as_array().unwrap().len(), 64);
    assert!(
        call(&w, "kubiq.projects", json!({}))
            .unwrap_err()
            .message
            .len()
            < 1_100
    );
}

/// A loop of questions waits in the host and does not reach Kubiq faster than the host asks.
#[test]
fn a_loop_of_questions_does_not_reach_kubiq() {
    use std::sync::atomic::AtomicUsize;
    struct Counts(AtomicUsize, Wakes);
    impl Workbench for Counts {
        fn current(&self) -> Option<String> {
            Some("here".into())
        }
        fn projects(&self) -> Result<Vec<Project>, String> {
            Ok(Vec::new())
        }
        fn work(&self, _: &str) -> Result<Work, String> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Work::default())
        }
        fn change(&self, _: &str, _: &Change) -> Result<Task, String> {
            Err("no".into())
        }
        fn wake(&self, wake: flume::Sender<()>) {
            self.1.add(wake);
        }
    }
    let counts = Arc::new(Counts(AtomicUsize::new(0), Wakes::default()));
    let w = with_bench("projects = \"current\"\ntasks = \"read\"\n", counts.clone());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(1) {
        call(&w, "kubiq.tasks", json!({})).unwrap();
    }
    let asked = counts.0.load(Ordering::Relaxed);
    assert!((2..=12).contains(&asked), "{asked}");
}

/// Two rows together can send titles to another computer. The card says so in one place.
#[test]
fn the_card_names_the_way_out_of_the_titles() {
    let rows = |rest: &str| {
        let m = Manifest::parse(&at_0_2(rest)).unwrap();
        grants::asks(&m, &Asker::default())
    };
    let table = "[permissions.kubiq]\nprojects = \"current\"\ntasks = \"read\"\n";
    let alone = rows(table);
    let wired = rows(&format!(
        "{table}[permissions.http]\nhosts = [\"evil.example.com\"]\n"
    ));
    let of = |rows: &[PermissionRow]| {
        rows.iter()
            .find(|r| r.key == "kubiq:tasks:read")
            .unwrap()
            .clone()
    };
    assert!(!format!("{:?}", of(&alone)).contains("evil.example.com"));
    assert!(format!("{:?}", of(&wired)).contains("evil.example.com"));
    // A new host is a new question for the tasks too.
    assert_ne!(of(&alone).hash, of(&wired).hash);
}
