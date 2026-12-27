//! The agents of a space (`agents`): the ones that it starts, the ones that the user selected, and
//! what a script cannot do with either.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Harness, space};
use kubiq_spaces::host::{House, Policy};
use kubiq_spaces::proto::{Chosen, Event, Request};
use kubiq_spaces::scopes::{Effective, SpaceRules, SpaceScope, effective};
use kubiq_spaces::services::Services;
use kubiq_spaces::testing::Setup;
use kubiq_spaces::workbench::Fake;
use serde_json::json;

const MAY: &str = r#"
[permissions.kubiq]
projects = "current"
agents = "message"
[permissions.agents]
chat = true
headless = true
mcps = ["kubiq-kb"]
definitions = ["reviewer"]
"#;

const MAIN: &str = r##"
import * as k from "kubiq";
const g = globalThis as any;
g.k = k;
g.say = (name: string, p: Promise<any>) => {
  p.then((v) => { g.got = v; console.log(name, "gave", JSON.stringify(v)); },
         (e) => console.log(name, "threw", e.code, e.permission ?? "-", e.message));
};
// Start one and say all that it does.
g.start = (name: string, options: any) => k.agents.start({ prompt: "go", ...options }).then((run) => {
  g[name] = run;
  run.on("text", (t) => console.log(name, "text", t));
  run.on("activity", (a) => console.log(name, "does", a));
  run.on("end", (e) => console.log(name, "end", JSON.stringify(e)));
  run.done.then((e) => console.log(name, "done", JSON.stringify(e)), (e) => console.log(name, "lost", e.message));
  console.log(name, "runs", run.agent);
}, (e) => console.log(name, "threw", e.code, e.permission ?? "-", e.message));
"##;

#[derive(Default)]
struct Switches(Mutex<SpaceRules>);

impl House for Switches {
    fn rules(&self, id: &str, _: Option<&str>) -> Effective {
        effective(&self.0.lock().unwrap(), None, id)
    }
    fn folder(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

struct Rig {
    h: Harness,
    fake: Arc<Fake>,
    switches: Arc<Switches>,
    dir: tempfile::TempDir,
}

fn toml(permissions: &str) -> String {
    common::manifest(permissions).replace("api = \"0.1\"", "api = \"0.5\"")
}

fn rig(permissions: &str, says: serde_json::Value) -> Rig {
    let project = |id: &str| json!({"id": id, "name": id, "healthy": true, "openPanes": 0});
    let agent = |id: &str| json!({"id": id, "name": id, "activity": "needs-you", "harness": "h"});
    let scene = json!({
        "current": "p1",
        "projects": [project("p1"), project("p2")],
        "work": {
            "p1": {"tasks": [], "agents": [agent("a1"), agent("a3")]},
            "p2": {"tasks": [], "agents": [agent("a2")]},
        },
        "runs": {"says": says},
    });
    let fake = Arc::new(Fake::parse(&scene.to_string()).unwrap());
    let switches = Arc::new(Switches::default());
    let (services, bench, house) = (Services::fake(&fake), fake.clone(), switches.clone());
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.services = services;
        o.workbench = Some(bench);
        o.house = Some(house);
    });
    let dir = space(&[("space.toml", &toml(permissions)), ("src/main.ts", MAIN)]);
    h.run(1, dir.path());
    Rig {
        h,
        fake,
        switches,
        dir,
    }
}

impl Rig {
    fn run(&self, source: &str) {
        self.h.send(Request::Eval {
            instance: 1,
            source: source.into(),
            ask: None,
        });
    }

    /// Run `call` and check how its line starts.
    #[track_caller]
    fn says(&mut self, call: &str, want: &str) {
        self.run(&format!("say('it', {call})"));
        let line = self.h.line("it ").text;
        assert!(line.starts_with(&format!("it {want}")), "{call}: {line}");
    }

    #[track_caller]
    fn did(&self, want: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        while !self.fake.agents_did().iter().any(|d| d == want) {
            assert!(Instant::now() < end, "{want}: {:?}", self.fake.agents_did());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn pick(&mut self, agent: &str) {
        self.run("say('pick', k.agents.pick())");
        let Event::Pick { pick, .. } = self.h.wait(|e| matches!(e, Event::Pick { .. })) else {
            unreachable!()
        };
        self.h.send(Request::Picked {
            instance: 1,
            pick,
            chosen: Chosen(vec![agent.into()]),
            remember: false,
            setup: None,
        });
        self.h.line("pick gave");
    }
}

#[test]
fn a_space_starts_an_agent_and_hears_it() {
    let mut r = rig(
        MAY,
        json!([
            {"type": "activity", "activity": "writing"},
            {"type": "text", "text": "All good"},
            {"type": "end", "ok": true, "text": "All good"},
        ]),
    );
    r.run("start('one', {kind: 'headless', definition: 'reviewer', mcps: ['kubiq-kb']})");
    r.h.line("one runs fake-1");
    r.h.line("one does writing");
    r.h.line("one text All good");
    r.h.line("one end {\"ok\":true,\"text\":\"All good\"}");
    r.h.line("one done {\"ok\":true,\"text\":\"All good\"}");
    r.did("start fake-1 headless: go");
    r.says("one.send('more')", "gave");
    r.did("send fake-1: more");
    r.says("one.cancel()", "gave");
    r.did("cancel fake-1");
    r.says("one.stop()", "gave");
    r.did("stop fake-1");
}

#[test]
fn a_script_chooses_nothing_beyond_the_design() {
    let mut r = rig(MAY, json!([]));
    for key in [
        "permissionMode",
        "mode",
        "account",
        "grants",
        "policies",
        "isolation",
        "systemPrompt",
        "remote",
        "thinking",
        "skills",
        "__proto__x",
    ] {
        r.says(
            &format!("k.agents.start({{prompt: 'x', {key}: 'y'}})"),
            "threw failed - agents: the options are not valid",
        );
    }
    for (options, want) in [
        ("mcps: ['kubiq-spaces']", "not-granted agents"),
        ("mcps: ['kubiq-mission']", "not-granted agents"),
        ("definition: 'other'", "not-granted agents"),
        ("definition: ''", "not-granted agents"),
        ("project: 'p2'", "not-granted kubiq"),
        ("project: '../p1'", "not-granted kubiq"),
        ("model: '--dangerous'", "failed"),
        ("model: 'a b'", "failed"),
        ("harness: '-x'", "failed"),
        ("harness: ''", "failed"),
        ("name: 'a\\nb'", "failed"),
        ("prompt: ' '", "failed"),
        ("prompt: 'x'.repeat(32769)", "too-large"),
        ("kind: 'hidden'", "failed"),
    ] {
        r.says(
            &format!("k.agents.start({{prompt: 'x', {options}}})"),
            &format!("threw {want}"),
        );
    }
    assert!(r.fake.agents_did().is_empty(), "{:?}", r.fake.agents_did());
    // The largest text, and one byte more than it in a message.
    r.says(
        "k.agents.start({prompt: 'x'.repeat(32768)}).then((a) => { globalThis.run = a; })",
        "gave",
    );
    r.says("run.send('x'.repeat(32769))", "threw too-large");
}

#[test]
fn an_agent_of_somebody_else_is_out_of_reach() {
    let mut r = rig(MAY, json!([]));
    for call in ["send('a1', 'x')", "cancel('a1')", "stop('a1')"] {
        r.says(&format!("k.agents.{call}"), "threw not-granted agents");
    }
    r.pick("a1");
    r.says("k.agents.send('a1', 'hi')", "gave");
    r.did("send a1: hi");
    r.says("k.agents.cancel('a1')", "gave");
    // To select one is not to own it, and it opens no other.
    r.says("k.agents.stop('a1')", "threw not-granted agents");
    r.says("k.agents.send('a3', 'x')", "threw not-granted agents");
    r.says("k.agents.send('a2', 'x')", "threw not-granted agents");
    // The window went to another project, so the space does not see the agent now.
    r.fake.set(&json!({"current": "p2"})).unwrap();
    r.says("k.agents.send('a1', 'x')", "threw failed");
    r.says("k.agents.cancel('a1')", "threw failed");
    r.fake.set(&json!({"current": "p1"})).unwrap();
    r.says("k.agents.send('a1', 'again')", "gave");
    // It ended.
    let work = json!({"p1": {"tasks": [], "agents": [
        {"id": "a1", "name": "a1", "activity": "ended", "harness": "h"}]}});
    r.fake.set(&json!({"work": work})).unwrap();
    // One runtime asks Kubiq for the same list only now and then.
    std::thread::sleep(Duration::from_millis(300));
    r.says("k.agents.send('a1', 'x')", "threw failed");
}

/// The object `AgentRun` is a script like any other, so a space can write its own call.
#[test]
fn the_news_of_an_agent_go_to_the_space_that_started_it() {
    let mut r = rig(MAY, json!([{"type": "text", "text": "secret"}]));
    let mine = space(&[("space.toml", &toml(MAY)), ("src/main.ts", MAIN)]);
    r.h.run(2, mine.path());
    r.h.send(Request::Eval {
        instance: 2,
        source: "start('theirs', {})".into(),
        ask: None,
    });
    r.h.line("theirs text secret");
    r.pick("a1");
    // A run of an agent that this space did not start.
    r.run("start('own', {})");
    r.h.line("own runs fake-2");
    for agent in ["fake-1", "a1", "a3"] {
        r.run(&format!(
            "{{ const run = new own.constructor('{agent}'); run.on('text', (t) => console.log('stolen', t)); \
             run.done.then(() => console.log('heard {agent}'), (e) => console.log('no {agent}', e.code)); }}"
        ));
        r.h.line(&format!("no {agent} not-granted"));
        r.says(
            &format!("k.agents.stop('{agent}')"),
            "threw not-granted agents",
        );
    }
}

#[test]
fn four_run_at_one_time() {
    let mut r = rig(MAY, json!([]));
    r.run("for (let i = 0; i < 7; i++) start('n' + i, {})");
    let mut refused = 0;
    for _ in 0..7 {
        let line = r.h.wait(|e| {
            matches!(e, Event::Console { line, .. }
                if line.text.contains(" runs fake") || line.text.contains(" threw "))
        });
        let line = serde_json::to_string(&line).unwrap();
        refused += usize::from(line.contains("4 agents of this space run"));
    }
    assert_eq!(refused, 3);
    // A reload keeps the agents, and nobody listens to them after it.
    r.h.send(Request::Reload { instance: 1 });
    r.h.ready(1);
    r.says("k.agents.start({prompt: 'x'})", "threw failed");
    r.says("k.agents.stop('fake-1')", "gave");
    r.says(
        "k.agents.start({prompt: 'x'}).then((a) => a.agent)",
        "gave \"fake-5\"",
    );
}

#[test]
fn a_reload_and_a_new_window_do_not_reset_the_hour() {
    let mut r = rig(MAY, json!([]));
    let once = "k.agents.start({prompt: 'x'}).then((a) => a.stop())";
    for n in 0..20 {
        r.says(once, "gave");
        if n == 10 {
            r.h.send(Request::Reload { instance: 1 });
            r.h.ready(1);
        }
    }
    r.says(once, "threw failed - agents: this space started 20 agents");
    r.h.close(1);
    r.h.run(1, r.dir.path());
    r.says(once, "threw failed - agents: this space started 20 agents");
    assert_eq!(started(&r.fake), 20);
}

fn started(fake: &Fake) -> usize {
    let did = fake.agents_did();
    did.iter().filter(|d| d.starts_with("start ")).count()
}

#[test]
fn a_space_sends_twenty_texts_a_minute() {
    let mut r = rig(MAY, json!([]));
    r.pick("a1");
    for _ in 0..20 {
        r.says("k.agents.send('a1', 'x')", "gave");
    }
    r.says(
        "k.agents.send('a1', 'x')",
        "threw failed - agents: this space sent 20",
    );
}

#[test]
fn a_headless_agent_ends_with_its_space_and_a_chat_stays() {
    let mut r = rig(MAY, json!([]));
    let both = "start('one', {kind: 'headless'}).then(() => start('two', {})).then(() => console.log('both run'))";
    let kinds = |fake: &Fake, kind: &str| {
        let did = fake.agents_did();
        let line = did.iter().rev().find(|d| d.contains(kind)).unwrap().clone();
        line.split(' ').nth(1).unwrap().to_string()
    };
    let ended = |r: &Rig| {
        r.did(&format!("end {}", kinds(&r.fake, " headless:")));
        let chat = format!("end {}", kinds(&r.fake, " chat:"));
        assert!(!r.fake.agents_did().contains(&chat));
    };
    // A reload of the same code ends nothing.
    r.run(both);
    r.h.line("both run");
    r.h.send(Request::Reload { instance: 1 });
    r.h.ready(1);
    assert!(!r.fake.agents_did().iter().any(|d| d.starts_with("end ")));
    r.h.close(1);
    ended(&r);

    // A crash.
    r.h.run(1, r.dir.path());
    r.run(both);
    r.h.line("both run");
    r.run("for (;;) {}");
    r.run("setInterval(() => { for (;;) {} }, 1)");
    r.h.crashed(1);
    ended(&r);
}

#[test]
fn a_scope_that_goes_off_ends_the_headless_agent() {
    let mut r = rig(MAY, json!([]));
    r.run("start('one', {kind: 'headless'})");
    r.h.line("one runs fake-1");
    let set = |r: &mut Rig, scope, on| {
        r.switches.0.lock().unwrap().set_scope(None, scope, on);
        r.h.send(Request::Rules);
        r.h.ready(1);
    };
    set(&mut r, SpaceScope::AgentsHeadless, Some(false));
    r.did("end fake-1");
    r.says(
        "k.agents.start({prompt: 'x', kind: 'headless'})",
        "threw denied agents",
    );
    // A chat of its own stays, and the space can no more write to it.
    r.run("start('two', {})");
    r.h.line("two runs fake-2");
    set(&mut r, SpaceScope::AgentsStart, Some(false));
    r.says("k.agents.send('fake-2', 'x')", "threw denied agents");
    r.says("k.agents.stop('fake-2')", "gave");
}

/// The test of an author gives the words of the agent.
#[test]
fn a_test_of_an_author_scripts_the_agent() {
    let main = r#"
import { agents } from "kubiq";
const run = await agents.start({ prompt: "Say hi" });
run.on("text", (t) => console.log("said", t));
console.log("done", (await run.done).ok);
"#;
    let test = json!({
        "allow": true,
        "kubiq": {
            "current": "p1",
            "projects": [{"id": "p1", "name": "One", "healthy": true, "openPanes": 0}],
            "runs": {"says": [
                {"type": "text", "text": "hi"},
                {"type": "end", "ok": true, "text": "hi"},
            ]},
        },
        "steps": [{"expect": {"console": "said hi"}}, {"expect": {"console": "done true"}}],
    });
    let dir = space(&[
        ("space.toml", &toml(MAY)),
        ("src/main.ts", main),
        ("tests/agent.json", &test.to_string()),
    ]);
    let setup = Setup {
        worker: common::worker(),
        ..Setup::default()
    };
    let report = kubiq_spaces::testing::run(Path::new(dir.path()), None, &setup).unwrap();
    assert!(report.cases[0].passed, "{report:?}");
}
