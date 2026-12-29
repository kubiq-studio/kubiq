//! The versions of the API: which one a space gets, two of them in one process, and a refusal.

mod common;

use common::*;
use kubiq_spaces::api;
use kubiq_spaces::host::Policy;
use kubiq_spaces::package;
use kubiq_spaces::proto::{Event, Level, Request};

fn at(api: &str, main: &str) -> tempfile::TempDir {
    let toml = manifest("").replace("api = \"0.1\"\n", api);
    space(&[("space.toml", &toml), ("src/main.ts", main)])
}

const LOOK: &str = "import * as k from 'kubiq';\nconsole.log(k.space.name, k.space.api, typeof (k as any).batch, typeof (k as any).join);\n";

#[test]
fn two_lines_run_side_by_side() {
    let old = at("api = \"0.1\"\n", LOOK);
    let new = at("api = \"1.0\"\n", LOOK);
    let mut h = Harness::with(Policy::AllowAll, |o| o.lines = two_lines());
    h.run(1, old.path());
    h.run(2, new.path());
    // Both are open now, and each one keeps its own modules.
    let lines: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Console { line, .. } if line.level == Level::Info => Some(line.text.clone()),
            _ => None,
        })
        .collect();
    let have = api::lines()[0].version;
    assert_eq!(
        lines,
        [
            format!("Test {have} function undefined"),
            "Test 1.0.0 undefined function".to_string()
        ]
    );
    assert_eq!(h.eval(1, "typeof k.batch"), "function");
    assert_eq!(h.eval(2, "typeof k.batch"), "undefined");
    assert_eq!(h.eval(2, "k.join(() => {}), typeof k.join"), "function");
}

#[test]
fn a_deprecated_name_says_so_once_in_a_run() {
    let main =
        "import { oldName } from 'kubiq';\nconsole.log(oldName());\nconsole.log(oldName());\n";
    let dir = at("api = \"1.0\"\n", main);
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.lines = two_lines();
        o.watch = false;
    });
    h.run(1, dir.path());
    let warnings = |h: &Harness| -> Vec<(String, Option<String>)> {
        h.seen
            .iter()
            .filter_map(|e| match e {
                Event::Console { line, .. } if line.level == Level::Warn => {
                    Some((line.text.clone(), line.origin.clone()))
                }
                _ => None,
            })
            .collect()
    };
    let want = (
        "oldName is deprecated since API 1.0. Use join.".to_string(),
        Some("src/main.ts:2:13".to_string()),
    );
    assert_eq!(warnings(&h), [want]);
    // A reload is another run.
    h.send(Request::Reload { instance: 1 });
    h.ready(1);
    assert_eq!(warnings(&h).len(), 2);
}

#[test]
fn a_space_for_another_version_does_not_run() {
    let main = "console.log('ran');";
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.lines = two_lines();
        o.watch = false;
    });
    let have = api::lines()[0].short();
    let newer = at("api = \"1.5\"\n", main);
    h.open(1, newer.path());
    assert_eq!(
        h.crashed(1),
        format!("API 1.5 required. This Kubiq has {have} and 1.0. Update Kubiq.")
    );
    let older = at("api = \"0.0\"\n", main);
    h.open(2, older.path());
    assert_eq!(
        h.crashed(2),
        format!("API 0.0 required. This Kubiq has {have} and 1.0. Update the space.")
    );
    let range = at("api = \"^0.1\"\n", main);
    h.open(3, range.path());
    assert!(h.crashed(3).contains("must be MAJOR.MINOR"));
    assert!(!h.dump().contains("\"ran\""));

    // A reload that asks for too much leaves the version that runs.
    let dir = at("api = \"0.1\"\n", "console.log('ran');");
    h.run(4, dir.path());
    write(
        dir.path(),
        &[(
            "space.toml",
            &manifest("").replace("api = \"0.1\"", "api = \"1.5\""),
        )],
    );
    h.send(Request::Reload { instance: 4 });
    assert!(h.line("The reload failed").text.contains("Update Kubiq."));
    assert_eq!(h.eval(4, "1 + 1"), "2");
}

#[test]
fn a_manifest_of_a_later_version_says_which_one_it_needs() {
    let dir = at("api = \"7.3\"\nshiny = true\n", "");
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let reason = h.crashed(1);
    assert!(
        reason.contains("API 7.3 required.") && reason.ends_with("Update Kubiq."),
        "{reason}"
    );
    // The same key in a version that this build has is a mistake of the author.
    let dir = at("api = \"0.1\"\nshiny = true\n", "");
    h.open(2, dir.path());
    assert!(h.crashed(2).contains("shiny"));
}

#[test]
fn a_space_without_the_key_runs_from_a_folder_and_not_from_a_package() {
    let dir = at("", "console.log('ran');");
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let line = h
        .seen
        .iter()
        .find_map(|e| match e {
            Event::Console { line, .. } if line.level == Level::System => Some(line.text.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        line.contains("has no `space.api`. Add `api = \"0.9\"`"),
        "{line}"
    );
    let out = dir.path().join("x.kubiqspace");
    let e = package::pack(dir.path(), Some(&out)).unwrap_err();
    assert!(e.to_string().contains("has no `space.api`"), "{e}");
    assert!(!out.exists());

    // An archive that `pack` did not write.
    let toml = manifest("").replace("api = \"0.1\"\n", "");
    let bytes = archive(
        &[("space.toml", toml.as_bytes()), ("src/main.ts", b"")],
        true,
    );
    std::fs::write(&out, bytes).unwrap();
    h.open(2, &out);
    assert!(h.crashed(2).contains("has no `space.api`"));
}

/// Each version of 0.x added names and changed none. A space for an older line does not see them, and says
/// the version of its line.
#[test]
fn a_space_for_an_older_line_runs_beside_a_new_one() {
    let look = "import * as k from 'kubiq';\nconsole.log(k.space.api, ['projects', 'tasks', 'agents'].map((n) => typeof (k as any)[n]).join());\n";
    let mut h = Harness::new(Policy::AllowAll);
    let old = at("api = \"0.1\"\n", look);
    let new = at("api = \"0.2\"\n", look);
    h.open(1, old.path());
    h.line("0.1.0 undefined,undefined,undefined");
    h.open(2, new.path());
    h.line("0.2.0 object,object,object");
    let kit = "import * as k from 'kubiq';\nimport * as a from 'kubiq/a2ui';\nconsole.log(k.space.api, typeof (a as any).Meter);\n";
    let (older, newest) = (at("api = \"0.2\"\n", kit), at("api = \"0.3\"\n", kit));
    h.open(4, older.path());
    h.line("0.2.0 undefined");
    h.open(5, newest.path());
    h.line("0.3.0 function");

    let scopes =
        "import * as k from 'kubiq';\nconsole.log(k.space.api, typeof (k as any).scopes);\n";
    let (older, newest) = (at("api = \"0.3\"\n", scopes), at("api = \"0.4\"\n", scopes));
    h.open(6, older.path());
    h.line("0.3.0 undefined");
    h.open(7, newest.path());
    h.line("0.4.0 object");

    let more = "import * as k from 'kubiq';\nconst all = k as any;\nconsole.log(k.space.api, ['connections', 'secrets', 'shell', 'tools'].map((n) => typeof all[n]).join(), typeof all.fs.pick, typeof all.fs.read, typeof all.projects.pick, typeof all.projects.list, typeof all.agents.start, typeof all.agents.on);\n";
    let (older, newest) = (at("api = \"0.4\"\n", more), at("api = \"0.5\"\n", more));
    h.open(8, older.path());
    h.line(
        "0.4.0 undefined,undefined,undefined,undefined undefined function undefined function undefined function",
    );
    h.open(9, newest.path());
    h.line(
        "0.5.0 object,object,object,object function function function function function function",
    );

    let more = "import * as k from 'kubiq';\nconst all = k as any;\nconsole.log(k.space.api, typeof all.oidc, typeof all.editor, typeof all.layout.dock, typeof all.channel, typeof all.tools);\n";
    let (older, newest) = (at("api = \"0.5\"\n", more), at("api = \"0.6\"\n", more));
    h.open(10, older.path());
    h.line("0.5.0 undefined undefined undefined undefined object");
    h.open(11, newest.path());
    h.line("0.6.0 object object function object object");

    let more = "import * as k from 'kubiq';\nconst all = k as any;\nconsole.log(k.space.api, typeof all.ui.html, typeof all.ui.nsh);\n";
    let (older, newest) = (at("api = \"0.6\"\n", more), at("api = \"0.7\"\n", more));
    h.open(12, older.path());
    h.line("0.6.0 function undefined");
    h.open(13, newest.path());
    h.line("0.7.0 function function");

    let more = "import * as k from 'kubiq';\nconst all = k as any;\nconsole.log(k.space.api, typeof all.editor, typeof all.links);\n";
    let (older, newest) = (at("api = \"0.8\"\n", more), at("api = \"0.9\"\n", more));
    h.open(14, older.path());
    h.line("0.8.0 object undefined");
    h.open(15, newest.path());
    h.line("0.9.0 object object");

    // The check of an import knows it too, and names the version that the space asked for.
    let wrong = at(
        "api = \"0.1\"\n",
        "import { tasks } from 'kubiq';\nconsole.log(tasks);\n",
    );
    h.open(3, wrong.path());
    let reason = h.crashed(3);
    assert!(reason.contains("tasks"), "{reason}");
}
