//! The dialogs of Kubiq that a call waits for: what they give, how long it holds, and what a script
//! that opens one after the other gets.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Harness, space};
use kubiq_spaces::dialogs::{AskUser, Confirm};
use kubiq_spaces::host::{House, Policy};
use kubiq_spaces::powers::CallError;
use kubiq_spaces::proto::{Chosen, Event, Held, PickAsk, PickWhat, Request, Verb};
use kubiq_spaces::scopes::{Effective, SpaceRules, SpaceScope, effective};
use kubiq_spaces::services::{Caller, Services};
use kubiq_spaces::tools::{Tool, ToolHost};
use kubiq_spaces::workbench::Fake;
use serde_json::{Value, json};

const GITHUB: &str = "[[permissions.connections]]\nprovider = \"github\"\n";
const GITEA: &str = "[[permissions.connections]]\nprovider = \"gitea\"\n";
const TOOLS: &str = "[[permissions.tools]]\nserver = \"kubiq-kb\"\ntools = [\"write_kb_document\", \"read_kb_document\"]\n";
const SQL: &str = "[[permissions.tools]]\nserver = \"kubiq-sql-read\"\ntools = [\"query\"]\n";

fn bare(permissions: &str) -> tempfile::TempDir {
    let toml = common::manifest(permissions).replace("api = \"0.1\"", "api = \"0.5\"");
    space(&[
        ("space.toml", &toml),
        (
            "src/main.ts",
            r##"
import * as k from "kubiq";
const g = globalThis as any;
g.k = k;
g.say = (name: string, p: Promise<any>) => {
  p.then((v) => console.log(name, "gave", JSON.stringify(v)),
         (e) => console.log(name, "threw", e.code, e.permission ?? "-", e.message));
};
"##,
        ),
    ])
}

/// A tool that does its step only after a yes, with the texts of the script.
struct Asks {
    did: Arc<Mutex<Vec<String>>>,
}

impl ToolHost for Asks {
    fn describe(&self, server: &str, tool: &str) -> Option<Tool> {
        Some(Tool {
            server: server.into(),
            name: tool.into(),
            ..Tool::default()
        })
    }
    fn call(
        &self,
        _: &Caller,
        user: Arc<dyn AskUser>,
        _: Option<&str>,
        _: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, CallError> {
        if tool == "query" {
            let all = user.instances(kubiq_spaces::instances::InstanceKind::Database)?;
            return Ok(json!(all.iter().map(|one| &one.id).collect::<Vec<_>>()));
        }
        let body = match &args["big"] {
            Value::Number(n) => "x".repeat(n.as_u64().unwrap() as usize),
            _ => args["body"].as_str().unwrap_or_default().to_string(),
        };
        let step = Confirm {
            title: args["title"].as_str().unwrap_or("Write a document").into(),
            body: body.clone(),
            verb: Verb::Apply,
        };
        let asked = user.confirm(step);
        // As a handler of the host does: its error is only a text.
        asked.map_err(|e| CallError::fail(format!("tools: {}", e.message)))?;
        self.did.lock().unwrap().push(body);
        Ok(json!("done"))
    }
}

type Did = Arc<Mutex<Vec<String>>>;

fn harness() -> (Harness, Did) {
    let (harness, did, _) = with_settings();
    (harness, did)
}

/// The settings of the user.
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

fn with_settings() -> (Harness, Did, Arc<Switches>) {
    let switches = Arc::new(Switches::default());
    let house = switches.clone();
    let did = Did::default();
    let tools = Arc::new(Asks { did: did.clone() });
    let scene = json!({
        "current": "p1",
        "projects": [
            {"id": "p1", "name": "One", "healthy": true, "openPanes": 0},
            {"id": "p2", "name": "Two", "healthy": true, "openPanes": 0}
        ],
        "connections": {"list": [
            {"id": "c1", "provider": "github", "label": "Work", "account": "me"},
            {"id": "c2", "provider": "github", "label": "Home", "account": "me"},
            {"id": "g1", "provider": "gitea", "label": "Own", "account": "me"}
        ], "answers": {"GET /user": {"body": {"login": "me"}}}},
        "instances": {"database": [
            {"id": "d1#f00", "name": "Sales", "driver": "postgres", "project": "p1", "detail": "db.secret.example as admin"},
            {"id": "d2#f00", "name": "Pay", "driver": "postgres", "project": "p2", "detail": "of a project out of reach"}
        ]}
    });
    let fake = Arc::new(Fake::parse(&scene.to_string()).unwrap());
    let harness = Harness::with(Policy::AllowAll, move |options| {
        options.services = Services {
            tools: Some(tools),
            ..Services::fake(&fake)
        };
        options.workbench = Some(fake);
        options.house = Some(house);
    });
    (harness, did, switches)
}

fn run(h: &Harness, instance: u64, source: &str) {
    h.send(Request::Eval {
        instance,
        source: source.into(),
        ask: None,
    });
}

#[track_caller]
fn asked(h: &mut Harness) -> (u64, PickAsk) {
    match h.wait(|e| matches!(e, Event::Pick { .. })) {
        Event::Pick { pick, ask, .. } => (pick, *ask),
        _ => unreachable!(),
    }
}

/// The step that the dialog shows.
fn shown(ask: &PickAsk) -> String {
    match &ask.what {
        PickWhat::Confirm { body, .. } => body.0.clone(),
        other => panic!("no step: {other:?}"),
    }
}

fn give(h: &Harness, instance: u64, pick: u64, chosen: &[&str], remember: bool) {
    h.send(Request::Picked {
        instance,
        pick,
        chosen: Chosen(chosen.iter().map(|s| s.to_string()).collect()),
        remember,
        setup: None,
    });
}

fn opened(h: &Harness) -> usize {
    let picks = h.seen.iter().filter(|e| matches!(e, Event::Pick { .. }));
    picks.count()
}

fn held(h: &mut Harness, instance: u64) -> Vec<Held> {
    let permissions = |open| Request::Permissions { instance, open };
    h.send(permissions(true));
    let Event::Consent { held, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
        unreachable!()
    };
    h.send(permissions(false));
    held
}

/// Wait until everything that the script started has said something.
fn quiet(h: &mut Harness) {
    let end = std::time::Instant::now() + Duration::from_millis(300);
    while let Ok(event) = h.client.rx.recv_deadline(end) {
        h.seen.push(event);
    }
}

#[test]
fn a_selection_holds_until_the_space_closes() {
    let (mut h, _) = harness();
    let dir = bare(&format!(
        "{GITHUB}[permissions.kubiq]\nprojects = \"current\"\n"
    ));
    h.run(1, dir.path());
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, ask) = asked(&mut h);
    assert!(ask.what.keeps());
    give(&h, 1, pick, &["c1"], false);
    h.line("p gave");
    run(&h, 1, "say('p', k.projects.pick())");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["p2"], true);
    h.line("p gave");
    // It is not in the file, and a reload keeps it.
    let file = |h: &Harness| {
        let find = |dir: std::path::PathBuf| std::fs::read_to_string(dir.join("picks.json")).ok();
        let homes = std::fs::read_dir(h.data.path().join("test.space")).unwrap();
        homes.flatten().find_map(|e| find(e.path())).unwrap()
    };
    // With the marks, because a stamp is hexadecimal.
    assert!(file(&h).contains("\"p2\"") && !file(&h).contains("\"c1\""));
    h.send(Request::Reload { instance: 1 });
    h.ready(1);
    run(
        &h,
        1,
        "say('f', k.connections.fetch('c1', '/user').then((r) => r.status))",
    );
    h.line("f gave 200");

    let all = held(&mut h, 1);
    let shown: Vec<_> = all.iter().map(|x| (&*x.label, x.until_close)).collect();
    assert_eq!(shown, [("Work", true), ("Two", false)]);
    // The user takes the short one back, and it is gone at the next call.
    h.send(Request::Unpick {
        instance: 1,
        key: all[0].key.clone(),
    });
    run(&h, 1, "say('f', k.connections.fetch('c1', '/user'))");
    h.line("f threw not-granted");

    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["c1"], false);
    h.line("p gave");
    h.close(1);
    h.run(1, dir.path());
    run(&h, 1, "say('c', k.connections.list())");
    h.line("c gave []");
    run(&h, 1, "say('l', k.projects.list().then((l) => l.length))");
    h.line("l gave 2");
}

/// A changed ask has none of it, also when the space stays open.
#[test]
fn a_short_selection_is_bound_to_its_ask() {
    let (mut h, _) = harness();
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["c1"], false);
    h.line("p gave");
    let toml = std::fs::read_to_string(dir.path().join("space.toml")).unwrap();
    std::fs::write(
        dir.path().join("space.toml"),
        format!("{toml}access = \"write\"\n"),
    )
    .unwrap();
    h.send(Request::Reload { instance: 1 });
    h.ready(1);
    run(&h, 1, "say('f', k.connections.fetch('c1', '/user'))");
    h.line("f threw not-granted");
}

#[test]
fn a_provider_uses_the_last_selected_connection_or_asks() {
    let (mut h, _) = harness();
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    // A request that cannot go opens nothing.
    for bad in [
        "'github', '/user', {method: 'POST'}",
        "'github', '/a/../b'",
        "'github', '/user', {headers: {cookie: 'x'}}",
        "'gitea', '/user'",
    ] {
        run(&h, 1, &format!("say('bad', k.connections.fetch({bad}))"));
        h.line("bad threw");
    }
    run(&h, 1, "say('bad', k.connections.use({provider: 'gitea'}))");
    h.line("bad threw not-granted connections");
    assert_eq!(opened(&h), 0);

    // Three calls that need the same answer, and one dialog.
    run(
        &h,
        1,
        "say('a', k.connections.fetch('github', '/user').then((r) => r.status)); \
         say('b', k.connections.fetch('github', '/user').then((r) => r.status)); \
         say('u', k.connections.use({provider: 'github', reason: 'For a list'}).then((c) => c.id))",
    );
    let (pick, _) = asked(&mut h);
    std::thread::sleep(Duration::from_millis(200));
    give(&h, 1, pick, &["c2"], false);
    let mut left = vec!["a gave 200", "b gave 200", "u gave \"c2\""];
    h.wait(|e| {
        if let Event::Console { line, .. } = e {
            left.retain(|text| !line.text.contains(text));
        }
        left.is_empty()
    });
    assert_eq!(opened(&h), 1);

    // `pick` asks each time, and what it gives is the one from then on.
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["c1"], false);
    h.line("p gave");
    run(
        &h,
        1,
        "say('u', k.connections.use({provider: 'github'}).then((c) => c.id))",
    );
    h.line("u gave \"c1\"");
    assert_eq!(opened(&h), 2);
}

/// The dialogs that the script writes itself have the calm rule too, and a count of their own.
#[test]
fn a_loop_of_own_dialogs_does_not_nag() {
    let (mut h, _) = harness();
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    let own = |h: &mut Harness, value: Value| {
        run(h, 1, "say('own', k.ui.prompt('Your password?'))");
        let Event::Dialog { dialog, .. } = h.wait(|e| matches!(e, Event::Dialog { .. })) else {
            unreachable!()
        };
        h.send(Request::Answer {
            instance: 1,
            dialog,
            value: Some(value).filter(|v| !v.is_null()),
        });
        h.line("own gave");
    };
    // An answer starts the count again.
    for value in [
        Value::Null,
        Value::Null,
        json!("x"),
        Value::Null,
        Value::Null,
        Value::Null,
    ] {
        own(&mut h, value);
    }
    let shown = |h: &Harness| {
        let all = h.seen.iter();
        all.filter(|e| matches!(e, Event::Dialog { .. })).count()
    };
    for call in ["prompt('Your password?')", "confirm({title: 'Yes?'})"] {
        run(&h, 1, &format!("say('own', k.ui.{call})"));
        h.line("own threw denied dialog");
    }
    assert_eq!(shown(&h), 6);
    // They stop no dialog of Kubiq.
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["c1"], false);
    h.line("p gave");
}

#[test]
fn a_cancel_is_an_error_and_a_loop_does_not_nag() {
    let (mut h, _) = harness();
    let dir = bare(&format!("{GITHUB}{GITEA}"));
    h.run(1, dir.path());
    run(&h, 1, "say('f', k.connections.fetch('github', '/user'))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &[], true);
    h.line("f threw denied dialog");
    // The next ones are refused with no dialog, and another provider can still ask.
    run(
        &h,
        1,
        "say('all', (async () => { let n = 0; for (let i = 0; i < 50; i++) await k.connections.fetch('github', '/user').catch((e) => { n += e.code === 'denied' ? 1 : 0; }); return n; })())",
    );
    h.line("all gave 50");
    assert_eq!(opened(&h), 1);
    run(&h, 1, "say('u', k.connections.use({provider: 'gitea'}))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &[], false);
    h.line("u threw denied dialog");
    // The script can ask itself, and the third cancel in a row ends that too.
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &[], false);
    h.line("p gave null");
    assert_eq!(opened(&h), 3);
    for reload in [false, true] {
        if reload {
            h.send(Request::Reload { instance: 1 });
            h.ready(1);
        }
        for call in [
            "k.connections.pick({provider: 'github'})",
            "k.connections.pick({provider: 'gitea'})",
            "k.connections.use({provider: 'gitea'})",
        ] {
            run(&h, 1, &format!("say('it', {call})"));
            h.line("it threw denied dialog");
        }
    }
    // A second window of the same code has the same count.
    h.run(2, dir.path());
    run(&h, 2, "say('it', k.connections.pick({provider: 'gitea'}))");
    h.line("it threw denied dialog");
    assert_eq!(opened(&h), 3);
    // Other code with the same id is not a part of it.
    let other = bare(GITHUB);
    h.run(3, other.path());
    run(&h, 3, "say('it', k.connections.pick({provider: 'github'}))");
    asked(&mut h);
}

const WRITE: &str = "k.tools.call('kubiq-kb', 'write_kb_document', ";

#[test]
fn a_step_runs_only_after_a_yes_and_as_it_was_shown() {
    let (mut h, did) = harness();
    let dir = bare(TOOLS);
    h.run(1, dir.path());
    let evil = "rm a\\n\\u202erm b\\u200b\\r\\n\\n\\nrm c\\t#";
    run(
        &h,
        1,
        &format!("say('w', {WRITE}{{title: 'Write \\u202e“x”', body: '{evil}'}}))"),
    );
    let (pick, ask) = asked(&mut h);
    let PickWhat::Confirm { title, body, verb } = &ask.what else {
        panic!("{ask:?}")
    };
    assert!(!ask.what.keeps());
    assert_eq!((title.as_str(), *verb), ("Write “x”", Verb::Apply));
    // Each character that nobody can see has a mark, and no line is missing.
    assert_eq!(
        body.0,
        "rm a\n\u{27e8}U+202E\u{27e9}rm b\u{27e8}U+200B\u{27e9}\n\n\nrm c\t#"
    );
    assert!(did.lock().unwrap().is_empty());
    // An answer of a script to its own dialogs is not one.
    h.send(Request::Answer {
        instance: 1,
        dialog: pick,
        value: Some(json!(true)),
    });
    quiet(&mut h);
    assert!(did.lock().unwrap().is_empty());
    give(&h, 1, pick, &["yes"], true);
    h.line("w gave \"done\"");
    assert_eq!(
        *did.lock().unwrap(),
        ["rm a\n\u{202e}rm b\u{200b}\r\n\n\nrm c\t#"]
    );

    // The yes was for one step, whatever the answer said about remembering it.
    run(&h, 1, &format!("say('w', {WRITE}{{body: 'two'}}))"));
    let (second, _) = asked(&mut h);
    give(&h, 1, pick, &["yes"], false);
    give(&h, 1, second, &[], false);
    h.line("w threw denied dialog");
    // Too much to read is refused, and never cut.
    run(&h, 1, &format!("say('w', {WRITE}{{big: 262145}}))"));
    h.line("w threw too-large");
    assert_eq!(did.lock().unwrap().len(), 1);
    assert_eq!(opened(&h), 2);
}

/// The dialog of a confirm waits for its turn. One that the script asks for fails instead.
#[test]
fn one_dialog_is_open_at_a_time() {
    let (mut h, did) = harness();
    let dir = bare(&format!("{GITHUB}{TOOLS}"));
    h.run(1, dir.path());
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    let (pick, _) = asked(&mut h);
    // Each call works on its own thread until it needs its dialog, so either one can be the first.
    run(&h, 1, &format!("say('one', {WRITE}{{body: '1'}}))"));
    run(&h, 1, &format!("say('two', {WRITE}{{body: '2'}}))"));
    quiet(&mut h);
    assert_eq!(opened(&h), 1);
    give(&h, 1, pick, &["c1"], false);
    let (one, first) = asked(&mut h);
    run(&h, 1, "say('p', k.connections.pick({provider: 'github'}))");
    h.line("p threw failed - connections.pick: another dialog of Kubiq is open");
    assert_eq!(opened(&h), 2);
    give(&h, 1, one, &["yes"], false);
    let (two, second) = asked(&mut h);
    assert_ne!(shown(&first), shown(&second));
    let early = did.lock().unwrap().contains(&shown(&second));
    assert!(!early, "a step ran before its yes");
    give(&h, 1, two, &["yes"], false);
    // The step of the first dialog runs beside the second dialog, so its end can come at any time.
    let mut ended = 0;
    let gave = |e: &Event| matches!(e, Event::Console { line, .. } if line.text.contains(" gave \"done\""));
    ended += h.seen.iter().filter(|e| gave(e)).count();
    while ended < 2 {
        h.wait(gave);
        ended += 1;
    }
    let mut did = did.lock().unwrap().clone();
    did.sort();
    assert_eq!(did, ["1", "2"]);
}

/// Nobody can answer a dialog of code that is gone, and its step does not run.
#[test]
fn a_step_does_not_run_when_the_space_goes() {
    let (mut h, did) = harness();
    let dir = bare(TOOLS);
    let ask = |h: &mut Harness| {
        run(h, 1, &format!("say('w', {WRITE}{{body: 'x'}}))"));
        // This one waits in the line.
        run(h, 1, &format!("say('w', {WRITE}{{body: 'y'}}))"));
        asked(h).0
    };
    h.run(1, dir.path());
    let pick = ask(&mut h);
    h.send(Request::Reload { instance: 1 });
    h.wait(|e| matches!(e, Event::PickOver { pick: over, .. } if *over == pick));
    h.ready(1);
    give(&h, 1, pick, &["yes"], false);

    let pick = ask(&mut h);
    // Three steps in a row that hang end the space.
    run(&h, 1, "setInterval(() => { for (;;) {} }, 1)");
    h.wait(|e| matches!(e, Event::PickOver { pick: over, .. } if *over == pick));
    h.crashed(1);
    give(&h, 1, pick, &["yes"], false);
    h.send(Request::Reload { instance: 1 });
    h.ready(1);

    let pick = ask(&mut h);
    h.close(1);
    give(&h, 1, pick, &["yes"], false);
    std::thread::sleep(Duration::from_millis(300));
    assert!(did.lock().unwrap().is_empty());
}

#[test]
fn a_scope_that_goes_off_closes_the_dialog() {
    let (mut h, did, switches) = with_settings();
    let dir = bare(TOOLS);
    h.run(1, dir.path());
    run(&h, 1, &format!("say('w', {WRITE}{{body: 'x'}}))"));
    let (pick, _) = asked(&mut h);
    let mut rules = switches.0.lock().unwrap();
    rules.set_scope(None, SpaceScope::ToolsWrite, Some(false));
    drop(rules);
    h.send(Request::Rules);
    h.wait(|e| matches!(e, Event::PickOver { pick: over, .. } if *over == pick));
    h.ready(1);
    give(&h, 1, pick, &["yes"], false);
    run(&h, 1, &format!("say('w', {WRITE}{{body: 'x'}}))"));
    h.line("w threw denied tools tools.call: the scope `tools-write` is off");
    assert_eq!(opened(&h), 1);
    assert!(did.lock().unwrap().is_empty());
}

#[test]
fn a_database_is_selected_for_the_tools() {
    let (mut h, _) = harness();
    let (dir, none) = (bare(SQL), bare(TOOLS));
    h.run(1, dir.path());
    // The tool needs one, so Kubiq asks.
    run(
        &h,
        1,
        "say('q', k.tools.call('kubiq-sql-read', 'query', {}))",
    );
    let (pick, ask) = asked(&mut h);
    assert_eq!(ask.what, PickWhat::Database);
    assert_eq!(ask.candidates.len(), 1, "only the project of the space");
    assert_eq!(ask.candidates[0].detail, "db.secret.example as admin");
    give(&h, 1, pick, &["d2#f00"], false);
    h.line("q threw failed");
    run(
        &h,
        1,
        "say('p', k.tools.pick({kind: 'database', reason: 'To count'}))",
    );
    let (pick, ask) = asked(&mut h);
    assert_eq!(ask.reason.as_deref(), Some("To count"));
    give(&h, 1, pick, &["d1#f00"], false);
    let line = h.line("p gave");
    assert!(
        line.text.contains("Sales")
            && !line.text.contains("secret.example")
            && !line.text.contains("f00"),
        "{}",
        line.text
    );
    run(
        &h,
        1,
        "say('q', k.tools.call('kubiq-sql-read', 'query', {}))",
    );
    h.line("q gave [\"d1#f00\"]");
    let all = held(&mut h, 1);
    assert_eq!((&*all[0].kind, all[0].until_close), ("Database", true));

    for (kind, code) in [
        ("store", "not-granted"),
        ("tab", "not-granted"),
        ("x", "failed"),
    ] {
        run(
            &h,
            1,
            &format!("say('p', k.tools.pick({{kind: '{kind}'}}))"),
        );
        h.line(&format!("p threw {code}"));
    }
    h.run(2, none.path());
    run(&h, 2, "say('p', k.tools.pick({kind: 'database'}))");
    h.line("p threw not-granted tools");
    assert_eq!(opened(&h), 2);
}
