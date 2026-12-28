//! Functions that agents call and events that they get, from a running space.

mod common;

use common::{Harness, manifest, space, worker, write};
use kubiq_spaces::host::Policy;
use kubiq_spaces::permissions::Risk;
use kubiq_spaces::proto::{Channel, Event, Level, Request};
use kubiq_spaces::scopes::{SpaceRules, SpaceScope, effective};
use kubiq_spaces::testing::{Setup, run as run_tests};
use serde_json::{Value, json};

const BOTH: &str = "[permissions.channel]\nfunctions = true\nevents = true\n";

const SCRIPT: &str = r##"
import { channel, editor, ui } from "kubiq";
const g = globalThis as any;
g.channel = channel;
const about = "For a test.";
g.off = channel.expose("sum", { about, input: { a: 1, b: 2 }, output: "The sum" }, ({ a, b }) => {
  if (typeof a !== "number") throw new TypeError("a must be a number.");
  return a + b;
});
channel.expose("later", { about }, async (args, call) => {
  await new Promise((r) => setTimeout(r, 5));
  if (args?.fail) throw new Error("Not now.");
  return { by: call.agent };
});
channel.expose("nothing", { about }, () => undefined);
channel.expose("never", { about }, () => new Promise(() => {}));
channel.expose("spin", { about }, () => { while (true) {} });
channel.expose("large", { about }, () => "x".repeat(256 * 1024));
channel.expose("acts", { about }, () => {
  const no = [];
  try { editor.open("a.ts"); no.push("editor"); } catch {}
  try { ui.clipboard.write("a"); no.push("clipboard"); } catch {}
  return no;
});
g.done = channel.event("build.done", { about, data: "The name of the build" });
g.done({ first: true });
console.log("loaded");
"##;

fn toml(rest: &str) -> String {
    manifest(rest).replace("api = \"0.1\"", "api = \"0.6\"")
}

fn talker(rest: &str) -> tempfile::TempDir {
    space(&[("space.toml", &toml(rest)), ("src/main.ts", SCRIPT)])
}

fn started() -> (tempfile::TempDir, Harness) {
    let dir = talker(&format!("[limits]\nstep_ms = 200\n{BOTH}"));
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    (dir, h)
}

fn ask(h: &Harness, ask: u64, function: &str, args: Value) {
    h.send(Request::Call {
        instance: 1,
        ask,
        function: function.into(),
        args,
        agent: "Ada\n\u{202e}".into(),
    });
}

#[track_caller]
fn answer(h: &mut Harness, wanted: u64) -> (bool, Value) {
    match h.wait(|e| matches!(e, Event::Called { ask, .. } if *ask == wanted)) {
        Event::Called { ok, value, .. } => (ok, value),
        _ => unreachable!(),
    }
}

#[track_caller]
fn call(h: &mut Harness, number: u64, function: &str, args: Value) -> (bool, Value) {
    ask(h, number, function, args);
    answer(h, number)
}

#[track_caller]
fn refused(h: &mut Harness, number: u64, function: &str, args: Value, why: &str) {
    let (ok, value) = call(h, number, function, args);
    assert!(!ok, "{value}");
    assert!(value.as_str().unwrap().contains(why), "{value}");
}

fn lists(h: &Harness) -> Vec<Channel> {
    let lists = h.seen.iter().filter_map(|e| match e {
        Event::Channel { channel, .. } => Some(channel.clone()),
        _ => None,
    });
    lists.collect()
}

fn emitted(h: &Harness) -> Vec<Value> {
    let events = h.seen.iter().filter_map(|e| match e {
        Event::Emitted { data, .. } => Some(data.clone()),
        _ => None,
    });
    events.collect()
}

#[test]
fn an_agent_gets_the_list_and_the_results() {
    let (_dir, mut h) = started();
    // One turn of the script makes one list.
    let all = lists(&h);
    let whole = all.last().unwrap();
    assert_eq!(whole.functions.len(), 7, "{all:?}");
    assert_eq!(whole.functions[0].name, "sum");
    assert_eq!(whole.functions[0].about, "For a test.");
    assert_eq!(whole.functions[0].input, json!({"a": 1, "b": 2}));
    assert_eq!(whole.functions[0].output, json!("The sum"));
    assert_eq!(whole.events[0].name, "build.done");

    assert_eq!(
        call(&mut h, 1, "sum", json!({"a": 2, "b": 3})),
        (true, json!(5))
    );
    let line = h.seen.iter().find_map(|e| match e {
        Event::Console { line, .. } if line.text == "Agent Ada called sum." => Some(line),
        _ => None,
    });
    assert_eq!(line.unwrap().level, Level::System);
    assert_eq!(
        call(&mut h, 2, "later", json!({})),
        (true, json!({"by": "Ada"}))
    );
    assert_eq!(
        call(&mut h, u64::MAX, "nothing", Value::Null),
        (true, Value::Null)
    );
    // No action of the user, so nothing that needs one works.
    assert_eq!(call(&mut h, 3, "acts", Value::Null), (true, json!([])));

    // The same name again takes the place of the first one, and the older `off` does nothing then.
    h.eval(
        1,
        "channel.expose('sum', { about: 'New.' }, () => 'new'); off(); 1",
    );
    assert_eq!(call(&mut h, 4, "sum", json!({})), (true, json!("new")));
    h.eval(
        1,
        "const stop = channel.expose('sum', { about: 'New.' }, () => 'new'); stop(); 1",
    );
    refused(&mut h, 5, "sum", json!({}), "no function `sum`");
    let now = lists(&h).pop().unwrap();
    assert!(now.functions.iter().all(|f| f.name != "sum"));
}

#[test]
fn each_call_has_one_answer_also_when_it_fails() {
    let (_dir, mut h) = started();
    refused(&mut h, 1, "sum", json!({}), "TypeError: a must be a");
    refused(&mut h, 2, "later", json!({"fail": true}), "Error: Not now.");
    refused(&mut h, 3, "other", json!({}), "no function `other`");
    refused(&mut h, 4, "spin", json!({}), "longer than 200 ms");
    refused(&mut h, 5, "large", json!({}), "The limit is 256 KiB");
    let much = json!("x".repeat(256 << 10));
    refused(&mut h, 6, "sum", much, "`args` is 257 KiB");
    // The errors are for the agent. Only the step that was stopped is a line of the author.
    assert_eq!(h.errors().len(), 1, "{:?}", h.errors());

    ask(&h, 7, "never", json!({}));
    h.line("called never");
    h.send(Request::Reload { instance: 1 });
    let (ok, why) = answer(&mut h, 7);
    assert!(!ok && why.as_str().unwrap().contains("started again"));
    h.ready(1);
    assert_eq!(
        call(&mut h, 8, "sum", json!({"a": 1, "b": 1})),
        (true, json!(2))
    );
    ask(&h, 9, "never", json!({}));
    ask(&h, 10, "never", json!({}));
    h.send(Request::Close { instance: 1 });
    h.wait(|e| matches!(e, Event::Closed { .. }));
    refused(&mut h, 11, "sum", json!({}), "not open");
    for wanted in 1..=11 {
        let of = |e: &&Event| matches!(e, Event::Called { ask, .. } if *ask == wanted);
        assert_eq!(h.seen.iter().filter(of).count(), 1, "{wanted}");
    }
}

#[test]
fn a_space_that_stops_or_loads_answers_too() {
    let (_dir, mut h) = started();
    ask(&h, 1, "never", json!({}));
    for _ in 0..3 {
        ask(&h, 2, "spin", json!({}));
        h.wait(|e| matches!(e, Event::Called { ask: 2, .. }));
    }
    h.crashed(1);
    let lost = |e: &&Event| matches!(e, Event::Called { ask: 1, ok, .. } if !ok);
    assert_eq!(h.seen.iter().filter(lost).count(), 1);
    assert!(lists(&h).last().unwrap().is_empty());
    refused(&mut h, 3, "sum", json!({}), "does not run");

    let slow = space(&[
        ("space.toml", &toml(BOTH)),
        (
            "src/main.ts",
            "console.log('in');\nawait new Promise(() => {});\n",
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, slow.path());
    h.line("in");
    refused(&mut h, 1, "sum", json!({}), "not ready");
}

#[test]
fn a_no_of_the_user_and_a_scope_that_is_off_leave_nothing() {
    let dir = talker(BOTH);
    let mut denied = Harness::new(Policy::DenyAll);
    denied.run(1, dir.path());
    let mut off = Harness::with(Policy::AllowAll, |o| {
        let mut rules = SpaceRules::default();
        rules.set_scope(None, SpaceScope::Channel, Some(false));
        o.house = Some(std::sync::Arc::new(Rules(rules)));
    });
    off.run(1, dir.path());
    for (h, why) in [
        (&mut denied, "denied by the user"),
        (&mut off, "the scope `channel` is off"),
    ] {
        h.eval(1, "done(1); off(); 1");
        refused(h, 1, "later", json!({}), "not allowed");
        assert!(lists(h).iter().all(Channel::is_empty));
        assert!(emitted(h).is_empty());
        let warns = h.seen.iter().filter(|e| {
            matches!(e, Event::Console { line, .. } if line.level == Level::Warn && line.text.contains(why))
        });
        // One for the functions and one for the events.
        assert_eq!(warns.count(), 2, "{}", h.dump());
        assert!(h.errors().is_empty());
        assert!(!h.dump().contains("called later"));
    }
}

struct Rules(SpaceRules);

impl kubiq_spaces::host::House for Rules {
    fn rules(&self, id: &str, _: Option<&str>) -> kubiq_spaces::scopes::Effective {
        effective(&self.0, None, id)
    }
    fn folder(&self, _: &str) -> Option<std::path::PathBuf> {
        None
    }
}

#[test]
fn the_manifest_must_have_the_table() {
    let none = talker("");
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, none.path());
    let reason = h.crashed(1);
    assert!(
        reason.contains("channel.expose: not in the manifest"),
        "{reason}"
    );
    let functions = talker("[permissions.channel]\nfunctions = true\n");
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, functions.path());
    let reason = h.crashed(1);
    assert!(reason.contains("Add `events = true`"), "{reason}");

    for (text, why) in [
        (toml("[permissions.channel]\n"), "write `functions = true`"),
        (
            toml(BOTH).replace("api = \"0.6\"", "api = \"0.5\""),
            "permissions.channel needs API 0.6",
        ),
    ] {
        let dir = space(&[("space.toml", &text), ("src/main.ts", "")]);
        let mut h = Harness::new(Policy::AllowAll);
        h.open(1, dir.path());
        let reason = h.crashed(1);
        assert!(reason.contains(why), "{reason}");
    }
}

#[test]
fn the_card_has_a_row_for_each_half() {
    let dir = talker(BOTH);
    let mut h = Harness::new(Policy::Ask);
    h.open(1, dir.path());
    let rows = h.card(1).unwrap();
    let keys: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["channel:functions", "channel:events"]);
    for row in &rows {
        assert_eq!(row.risk, Risk::High);
        assert_eq!(row.scopes, [SpaceScope::Channel]);
    }
    // A yes to one of them gives that one.
    let mut grants: Vec<_> = rows.iter().map(|r| r.answer(true)).collect();
    grants[0].allow = false;
    h.send(Request::Consent {
        instance: 1,
        grants,
        remember: false,
    });
    h.ready(1);
    let now = lists(&h).pop().unwrap();
    assert!(now.functions.is_empty() && now.events.len() == 1);
    refused(&mut h, 1, "sum", json!({}), "not allowed");
    assert_eq!(emitted(&h), [json!({"first": true})]);
}

#[test]
fn what_is_too_much_is_an_error_at_its_line() {
    let (_dir, mut h) = started();
    let expose = |name: &str, options: &str| format!("channel.expose({name}, {options}, () => 1)");
    for (code, why) in [
        (expose("'Bad'", "{ about: 'a' }"), "is not a name"),
        (expose("'a b'", "{ about: 'a' }"), "is not a name"),
        (expose("'a'", "{}"), "about must be a string"),
        (expose("'a'", "{ about: ' ' }"), "about is empty"),
        (
            expose("'a'", "{ about: 'a'.repeat(1001) }"),
            "longer than 1000 characters",
        ),
        (
            expose("'a'", "{ about: 'a', input: 'é'.repeat(4096) }"),
            "input is larger than 8 KiB",
        ),
        (
            "channel.expose('a', { about: 'a' })".into(),
            "run must be a function",
        ),
        ("done('x'.repeat(65536))".into(), "The limit is 64 KiB"),
        (
            "for (let i = 0; i < 64; i++) channel.expose('f' + i, { about: 'a' }, () => i)".into(),
            "a space has 64 functions at most",
        ),
        (
            "for (let i = 0; i < 64; i++) channel.event('e' + i, { about: 'a' })".into(),
            "a space has 32 events at most",
        ),
    ] {
        let said = h.eval(1, &code);
        assert!(said.contains(why), "{code}: {said}");
    }
    // The list leaves at the end of its turn.
    h.eval(1, "1");
    let now = lists(&h).pop().unwrap();
    assert_eq!((now.functions.len(), now.events.len()), (64, 32));
}

#[test]
fn events_leave_in_their_order_and_at_a_rate() {
    let (_dir, mut h) = started();
    // The first one was sent in the turn that declared it, so the list came before it.
    let at = |h: &Harness, want: fn(&Event) -> bool| h.seen.iter().position(want).unwrap();
    let list = at(&h, |e| matches!(e, Event::Channel { .. }));
    let first = at(&h, |e| matches!(e, Event::Emitted { .. }));
    assert!(list < first);
    assert_eq!(emitted(&h), [json!({"first": true})]);

    h.eval(1, "for (let i = 0; i < 200; i++) done(i); 1");
    h.eval(1, "done(); 1");
    let sent = emitted(&h);
    assert!((40..60).contains(&sent.len()), "{}", sent.len());
    assert_eq!(sent[1..4], [json!(0), json!(1), json!(2)]);
    let warns = h.seen.iter().filter(|e| {
        matches!(e, Event::Console { line, .. } if line.text.contains("events for agents in one second"))
    });
    assert_eq!(warns.count(), 1);
    assert!(h.errors().is_empty());
}

#[test]
fn a_test_of_the_author_calls_a_function() {
    let dir = talker(BOTH);
    write(
        dir.path(),
        &[
            (
                "tests/a.json",
                r#"{ "allow": ["channel:functions", "channel:events"], "steps": [
                  { "expect": { "at": "/channel/functions/0/name", "equals": "sum" } },
                  { "call": { "function": "sum", "args": { "a": 1, "b": 2 } } },
                  { "expect": { "at": "/returned/0", "equals": { "ok": true, "value": 3 } } },
                  { "call": { "function": "later", "agent": "Ada" } },
                  { "expect": { "at": "/returned/1/value/by", "equals": "Ada" } },
                  { "call": { "function": "sum" } },
                  { "expect": { "at": "/returned/2/ok", "equals": false } },
                  { "expect": { "at": "/emitted/0", "equals": { "event": "build.done", "data": { "first": true } } } }
                ] }"#,
            ),
            (
                "tests/b.json",
                r#"{ "steps": [
                  { "call": { "function": "sum" } },
                  { "expect": { "at": "/returned/0/ok", "equals": false } },
                  { "expect": { "at": "/emitted", "equals": null } }
                ] }"#,
            ),
        ],
    );
    let setup = Setup {
        worker: worker(),
        ..Setup::default()
    };
    let report = run_tests(dir.path(), None, &setup).unwrap();
    let failures: Vec<_> = report.cases.iter().flat_map(|c| &c.failures).collect();
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(report.cases.len(), 2);
    // An agent has a tool of its own for this, so it is no step for a space that runs.
    let step = json!({"call": {"function": "sum"}});
    assert!(kubiq_spaces::testing::act(&Default::default(), 1, &step).is_err());
}
