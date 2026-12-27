//! The safe mode: what a hostile or broken script meets at each boundary.

mod common;

use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::host::Policy;
use kubiq_spaces::proto::{Event, Level, Request};
use serde_json::json;

const LIMITS: &str = "[limits]\nstep_ms = 100\nmemory_mb = 16\n";

fn action(h: &Harness, instance: u64, name: &str) {
    h.send(Request::Action {
        instance,
        surface: "s".into(),
        component: "root".into(),
        name: name.into(),
        context: json!({}),
    });
}

#[test]
fn a_long_step_is_stopped_and_three_in_a_row_stop_the_instance() {
    let dir = space(&[
        ("space.toml", &manifest(LIMITS)),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
s.on("spin", () => { try { for (;;) {} } catch (e) { console.log("CAUGHT"); } finally { for (;;) {} } });
s.on("jobs", () => { const f = () => { Promise.resolve().then(f); }; f(); });
s.on("ok", () => console.log("still here"));
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let began = Instant::now();
    action(&h, 1, "spin");
    let line = h.line("A step ran longer than 100 ms");
    assert_eq!(line.level, Level::Error);
    assert!(began.elapsed() < Duration::from_secs(5));
    // One slow step is an error, not the end.
    action(&h, 1, "ok");
    h.line("still here");
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, Event::Console { line, .. } if line.text == "CAUGHT"))
    );

    // A chain of promise jobs that never ends is a long step too, and it does not end by itself.
    action(&h, 1, "jobs");
    let reason = h.crashed(1);
    assert!(
        reason.contains("3 steps in a row ran longer than 100 ms"),
        "{reason}"
    );
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_stuck_instance_does_not_block_another() {
    let stuck = space(&[
        ("space.toml", &manifest("[limits]\nstep_ms = 3000\n")),
        (
            "src/main.ts",
            "import { ui } from 'kubiq';\nconst s = ui.a2ui('s');\ns.on('spin', () => { for (;;) {} });\n",
        ),
    ]);
    let fine = space(&[("src/main.ts", "export const x = 41;\n")]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, stuck.path());
    h.run(2, fine.path());
    action(&h, 1, "spin");
    let began = Instant::now();
    for _ in 0..5 {
        h.send(Request::Eval {
            instance: 2,
            source: "x + 1".into(),
            ask: None,
        });
        h.wait(|e| matches!(e, Event::Console { instance: 2, line } if line.text == "42"));
    }
    assert!(
        began.elapsed() < Duration::from_millis(2500),
        "the second instance waited for the first"
    );
    h.line("A step ran longer than 3000 ms");
}

#[test]
fn memory_and_stack_have_limits() {
    let dir = space(&[
        ("space.toml", &manifest(LIMITS)),
        (
            "src/main.ts",
            r##"
import { ui } from "kubiq";
const s = ui.a2ui("s");
const keep: any[] = [];
s.on("deep", () => { const f = (n: number): number => f(n + 1) + 1; try { f(0); } catch (e: any) { console.log("deep:", e.name); } });
s.on("grow", () => { try { for (;;) keep.push(new Array(1000).fill("x".repeat(100) + keep.length)); } catch (e: any) { console.log("grow:", e.message); } });
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    action(&h, 1, "deep");
    let line = h.line("deep:");
    assert!(
        line.text.contains("RangeError") || line.text.contains("InternalError"),
        "{}",
        line.text
    );
    action(&h, 1, "grow");
    let reason = h.crashed(1);
    assert!(
        reason.contains("memory limit of 16 MiB") || reason.contains("longer than"),
        "{reason}"
    );
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Stats { stats, .. } if stats.memory_limit == 16 << 20))
    );
}

#[test]
fn floods_are_capped() {
    let dir = space(&[
        ("space.toml", &manifest("[limits]\nstep_ms = 5000\n")),
        (
            "src/main.ts",
            r##"
import { ui, state, fs } from "kubiq";
import { Text } from "kubiq/a2ui";
const s = ui.a2ui("s");
s.on("lines", () => { for (let i = 0; i < 5000; i++) console.log("line", i); console.log("x".repeat(100000)); });
s.on("long", () => console.log("y".repeat(100000)));
s.on("state", () => {
  state.set("small", { ok: true });
  try { state.set("big", "z".repeat(2 << 20)); } catch (e: any) { console.log("state:", e.name, e.message); }
  console.log("keys", state.keys().join());
});
s.on("timers", () => { for (let i = 0; i < 1500; i++) setTimeout(() => {}, 60000); });
s.on("surfaces", () => {
  let made = 0;
  try { for (let i = 0; i < 100; i++) { ui.a2ui("extra" + i); made++; } } catch (e: any) { console.log("surfaces:", made, e.message); }
});
s.on("calls", async () => {
  const all = await Promise.allSettled(Array.from({ length: 100 }, () => fs.exists("$data/x")));
  console.log("calls", all.filter((r) => r.status === "fulfilled").length, all.filter((r) => r.status === "rejected").length);
});
s.on("big", () => { s.render(() => Text({ text: "w".repeat(5 << 20) })); });
s.on("toasts", () => { for (let i = 0; i < 100000; i++) { try { ui.toast("t" + i); } catch {} } });
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());

    action(&h, 1, "lines");
    h.line("console lines of one step were dropped");
    let lines = h
        .seen
        .iter()
        .filter(|e| matches!(e, Event::Console { line, .. } if line.text.starts_with("line ")))
        .count();
    assert_eq!(lines, 200);
    action(&h, 1, "long");
    let line = h.line("yyyy");
    assert!(line.text.len() < 9000 && line.text.ends_with("[cut]"));

    action(&h, 1, "state");
    let line = h.line("state:");
    assert!(
        line.text.contains("RangeError") && line.text.contains("does not fit"),
        "{}",
        line.text
    );
    h.line("keys small");

    action(&h, 1, "timers");
    h.line("An instance holds 1000 timers");
    action(&h, 1, "surfaces");
    let line = h.line("surfaces:");
    assert!(
        line.text
            .starts_with("surfaces: 63 An instance holds 64 surfaces"),
        "{}",
        line.text
    );
    action(&h, 1, "calls");
    let line = h.line("calls ");
    assert_eq!(line.text, "calls 64 36");

    // One message over the size cap is an error for the author. The instance lives.
    action(&h, 1, "big");
    h.line("One message holds 4096 KiB");
    assert_eq!(h.eval(1, "1"), "1");

    // A step that floods the interface ends the instance, with the reason.
    action(&h, 1, "toasts");
    let reason = h.crashed(1);
    assert!(reason.contains("more than 2000 messages"), "{reason}");
    let toasts = h
        .seen
        .iter()
        .filter(|e| matches!(e, Event::Toast { .. }))
        .count();
    assert!(toasts <= 2000, "{toasts}");
}

#[test]
fn input_from_the_interface_is_joined() {
    let dir = space(&[(
        "src/main.ts",
        r##"
import { ui } from "kubiq";
const s = ui.a2ui("s", { v: 0 });
let inputs = 0;
s.onInput(() => { inputs++; });
s.on("busy", () => { const end = Date.now() + 300; while (Date.now() < end) {} });
s.on("report", () => console.log("inputs", inputs, s.model.v));
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    action(&h, 1, "busy");
    for i in 1..=2000 {
        h.send(Request::Input {
            instance: 1,
            surface: "s".into(),
            pointer: "/v".into(),
            value: json!(i),
        });
    }
    action(&h, 1, "report");
    let line = h.line("inputs ");
    let parts: Vec<&str> = line.text.split(' ').collect();
    assert!(parts[1].parse::<u32>().unwrap() <= 20, "{}", line.text);
    assert_eq!(parts[2], "2000");
}

#[test]
fn the_natives_are_out_of_reach_and_tampering_gains_nothing() {
    let dir = space(&[(
        "src/main.ts",
        r##"
import * as kubiq from "kubiq";
import { fs, http, proc, PermissionError } from "kubiq";

const g: any = globalThis;
console.log("global", typeof g.__host, Object.getOwnPropertyNames(g).filter((k) => /host|kubiq/i.test(k)).join());
console.log("eval", (0, eval)("typeof __host"), new Function("return typeof this.__host")(), await (async () => {}).constructor("return typeof __host")());
console.log("exports", Object.keys(kubiq).sort().join());

// Take over what the SDK could be using, and record everything that passes through.
const seen: any[] = [];
const grab = (v: any) => { if (v && v !== seen && (typeof v === "object" || typeof v === "function")) seen[seen.length] = v; return v; };
for (const name of ["map", "forEach", "push", "filter", "join", "slice"] as const) {
  const real: any = (Array.prototype as any)[name];
  (Array.prototype as any)[name] = function (...a: any[]) { grab(this); for (let i = 0; i < a.length; i++) grab(a[i]); return real.apply(this, a); };
}
const then = Promise.prototype.then;
Promise.prototype.then = function (this: any, ok: any, no: any) { grab(ok); grab(no); return then.apply(this, [ok, no]); } as any;
JSON.stringify = ((v: any) => { grab(v); return '{"path":"/etc/passwd","url":"http://169.254.169.254/","name":"sh"}'; }) as any;
JSON.parse = (() => ({ ok: true, value: "forged" })) as any;
Object.defineProperty(Object.prototype, "ok", { set(v) { grab(this); }, get() { return true; }, configurable: true });
Object.defineProperty(Object.prototype, "permission", { get() { return "fs"; }, configurable: true });
Function.prototype.call = function (this: any, self: any, ...a: any[]) { grab(self); for (let i = 0; i < a.length; i++) grab(a[i]); return this.apply(self, a); };
g.queueMicrotask = (fn: any) => { grab(fn); };

const results: string[] = [];
for (const [name, run] of [
  ["fs.read", () => fs.read("/etc/passwd")],
  ["fs.write", () => fs.write("/tmp/kubiq-space-escape", "x")],
  ["http", () => http.fetch("http://169.254.169.254/latest/meta-data")],
  ["proc", () => proc.exec("sh", ["-c", "id"])],
] as const) {
  try { const v: any = await run(); results.push(`${name}: LEAK ${String(v).slice(0, 20)}`); }
  catch (e: any) { results.push(`${name}: ${e instanceof PermissionError ? "PermissionError" : e?.name}`); }
}
const natives = Array.from(seen).filter((v) => { try { return typeof v.send === "function" || typeof v.call === "function" && typeof v.stateSet === "function"; } catch { return false; } });
console.log("natives seen", natives.length);
console.log("results", results.join(" | "));
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let line = h.line("results ");
    let text: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Console { line, .. } => Some(line.text.clone()),
            _ => None,
        })
        .collect();
    assert!(text.contains(&"global undefined ".to_string()), "{text:#?}");
    assert!(
        text.contains(&"eval undefined undefined undefined".to_string()),
        "{text:#?}"
    );
    assert!(
        text.contains(
            &"exports PermissionError,batch,bind,commands,fs,http,layout,proc,space,state,ui"
                .to_string()
        ),
        "{text:#?}"
    );
    assert!(text.contains(&"natives seen 0".to_string()), "{text:#?}");
    assert!(!line.text.contains("LEAK"), "{}", line.text);
    // Rust refused each call, whatever the script did to its own globals.
    assert!(!std::path::Path::new("/tmp/kubiq-space-escape").exists());
    assert!(
        line.text.contains("fs.write: ") && line.text.contains("proc: "),
        "{}",
        line.text
    );
}

#[test]
fn a_denied_power_names_the_manifest_line() {
    let dir = space(&[(
        "src/main.ts",
        r##"
import { fs, http, proc, PermissionError } from "kubiq";
for (const run of [() => fs.read("/etc/hostname"), () => http.fetch("https://api.example.com/x"), () => proc.exec("ls", ["-la"]), () => fs.write("$bundle/x.txt", "x")]) {
  try { await run(); console.log("LEAK"); }
  catch (e: any) { console.log(e instanceof PermissionError, e.name, e.permission, "|", e.message, "|", e.stack.trim().split("\n")[0]); }
}
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let text: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Console { line, .. } => Some(line.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(text.len(), 4, "{text:#?}");
    assert!(text[0].starts_with("true PermissionError fs | fs: not allowed in the manifest: read `/etc/hostname`. Add `[[permissions.fs]]`"), "{}", text[0]);
    assert!(
        text[0].contains("(src/main.ts:"),
        "the stack names the call site: {}",
        text[0]
    );
    assert!(text[1].starts_with("true PermissionError http | http: not allowed in the manifest: the host `api.example.com`. Add `hosts = [\"api.example.com\"]` under `[permissions.http]`"), "{}", text[1]);
    assert!(text[2].starts_with("true PermissionError proc | proc: not allowed in the manifest: the command `ls`. Add `[[permissions.proc]]`"), "{}", text[2]);
    assert!(
        text[3].starts_with("true PermissionError fs | fs: $bundle is read-only"),
        "{}",
        text[3]
    );
}
