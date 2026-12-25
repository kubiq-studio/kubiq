//! The switches of the settings: a scope that is off, a space that is off, and a change under a
//! running space.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::{Harness, manifest, space};
use kubiq_spaces::host::{House, Policy};
use kubiq_spaces::proto::{Event, Level, Request};
use kubiq_spaces::scopes::{Effective, SpaceRules, SpaceScope, effective};

#[derive(Default)]
struct Settings {
    app: Mutex<SpaceRules>,
    project: Mutex<SpaceRules>,
    folder: Option<PathBuf>,
}

impl House for Settings {
    fn rules(&self, id: &str, project: Option<&str>) -> Effective {
        let of = self.project.lock().unwrap();
        effective(&self.app.lock().unwrap(), project.map(|_| &*of), id)
    }
    fn folder(&self, project: &str) -> Option<PathBuf> {
        self.folder.clone().filter(|_| project == "p1")
    }
}

fn house(policy: Policy, settings: &Arc<Settings>) -> Harness {
    let settings = settings.clone();
    Harness::with(policy, |o| o.house = Some(settings))
}

const ASKS: &str = r#"
[permissions.http]
hosts = ["api.example.com"]
[[permissions.fs]]
root = "$project"
write = true
[[permissions.proc]]
name = "say"
program = "echo"
args = ["hi"]
"#;

const TRY: &str = r#"
import { scopes, fs, proc, http } from "kubiq";
const code = (p: Promise<unknown>) => p.then(() => "ok", (e) => `${e.code}: ${e.message}`);
const run = async () => {
  console.log("proc", await code(proc.exec("say")));
  console.log("read", await code(fs.read("$project/a.txt")));
  console.log("write", await code(fs.write("$project/b.txt", "b")));
  console.log("http", await code(http.fetch("https://api.example.com/")));
  console.log("state", await scopes.state("proc"), await scopes.has("fs-read"));
  console.log("end");
};
run();
"#;

fn asks() -> tempfile::TempDir {
    let toml = manifest(ASKS).replace("api = \"0.1\"", "api = \"0.4\"");
    space(&[("space.toml", &toml), ("src/main.ts", TRY)])
}

fn off(rules: &Mutex<SpaceRules>, space: Option<&str>, scope: SpaceScope) {
    rules.lock().unwrap().set_scope(space, scope, Some(false));
}

fn text(h: &Harness) -> String {
    let lines = h.seen.iter().filter_map(|e| match e {
        Event::Console { line, .. } => Some(line.text.clone()),
        _ => None,
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn a_scope_that_is_off_leaves_the_card_and_each_call_fails() {
    let project = space(&[("a.txt", "a")]);
    let settings = Arc::new(Settings {
        folder: Some(project.path().into()),
        ..Settings::default()
    });
    off(&settings.app, None, SpaceScope::Proc);
    off(&settings.app, Some("test.space"), SpaceScope::Http);
    let dir = asks();
    let mut h = house(Policy::Ask, &settings);
    h.send(Request::Open {
        instance: 1,
        path: dir.path().to_string_lossy().into_owned(),
        project: Some("p1".into()),
    });
    let Event::Consent { rows, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
        unreachable!()
    };
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|r| r.namespace == "fs"), "{rows:?}");
    h.send(Request::Consent {
        instance: 1,
        grants: rows.iter().map(|r| r.answer(true)).collect(),
        remember: false,
    });
    h.line("end");
    let text = text(&h);
    assert!(text.contains("proc denied"), "{text}");
    assert!(text.contains("http denied"), "{text}");
    assert!(text.contains("read ok"), "{text}");
    assert!(text.contains("write ok"), "{text}");
    assert!(text.contains("state off true"), "{text}");
    assert!(text.contains("the scope `proc` is off"), "{text}");
}

#[test]
fn an_answer_for_a_scope_that_is_off_does_not_turn_it_on() {
    // `AllowAll` says yes to each row, as a person who allowed all of it earlier.
    let settings = Arc::new(Settings::default());
    for scope in [SpaceScope::Proc, SpaceScope::FsWrite, SpaceScope::Http] {
        off(&settings.app, None, scope);
    }
    let project = space(&[("a.txt", "a")]);
    let dir = asks();
    let (house, folder) = (settings.clone(), project.path().to_path_buf());
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.house = Some(house);
        o.project = Some(folder);
    });
    h.open(1, dir.path());
    h.line("end");
    let text = text(&h);
    for want in ["proc denied", "write denied", "http denied"] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert!(!project.path().join("b.txt").exists());
}

#[test]
fn a_change_ends_the_runtime_and_starts_it_under_the_new_rules() {
    let settings = Arc::new(Settings::default());
    let toml =
        manifest("[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\"hi\"]\n");
    let script = "import { proc } from 'kubiq';\nproc.exec('say', ['hi']).then((r) => console.log('echoed', r.stdout.trim()), (e) => console.log('refused', e.code));\n";
    let dir = space(&[("space.toml", &toml), ("src/main.ts", script)]);
    let mut h = house(Policy::AllowAll, &settings);
    h.open(1, dir.path());
    h.line("echoed hi");
    off(&settings.app, None, SpaceScope::Proc);
    h.send(Request::Rules);
    h.line("refused denied");
    // The space is off as a whole, and then on again.
    settings.app.lock().unwrap().set_enabled(None, Some(false));
    h.send(Request::Rules);
    assert!(h.crashed(1).contains("off in the settings"));
    *settings.app.lock().unwrap() = SpaceRules::default();
    h.send(Request::Rules);
    h.line("echoed hi");
    // The same rules again are no reason to start again.
    h.send(Request::Rules);
    assert_eq!(h.eval(1, "1 + 1"), "2");
    let last = h.seen.iter().rev().take(3);
    assert!(!last.into_iter().any(
        |e| matches!(e, Event::Console { line, .. } if line.level == Level::System && line.text.contains("changed"))
    ));
}

#[test]
fn a_project_can_turn_on_what_the_application_turned_off() {
    let settings = Arc::new(Settings::default());
    settings.app.lock().unwrap().set_enabled(None, Some(false));
    let dir = space(&[("src/main.ts", "console.log('here');\n")]);
    let mut h = house(Policy::AllowAll, &settings);
    h.open(1, dir.path());
    assert!(h.crashed(1).contains("off in the settings"));
    settings
        .project
        .lock()
        .unwrap()
        .set_enabled(None, Some(true));
    h.send(Request::Open {
        instance: 2,
        path: dir.path().to_string_lossy().into_owned(),
        project: Some("p1".into()),
    });
    h.line("here");
}
