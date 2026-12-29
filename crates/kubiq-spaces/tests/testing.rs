//! The tests of a space: what passes, what fails and why, and that a run leaves nothing.

mod common;

use common::{Harness, manifest, space, worker};
use kubiq_spaces::host::Policy;
use kubiq_spaces::proto::{Event, Request};
use kubiq_spaces::template::TEMPLATES;
use kubiq_spaces::testing::{Setup, run};
use kubiq_spaces::work::TestReport;

fn setup() -> Setup {
    Setup {
        worker: worker(),
        ..Setup::default()
    }
}

fn report(dir: &std::path::Path) -> TestReport {
    run(dir, None, &setup()).unwrap()
}

#[test]
fn each_template_passes_its_own_test() {
    for template in TEMPLATES {
        let dir = tempfile::tempdir().unwrap();
        let files = kubiq_spaces::template::files(template, "test.try", "Try it").unwrap();
        for (name, text) in files {
            common::write(dir.path(), &[(name, &text)]);
        }
        let report = report(dir.path());
        assert_eq!(report.cases.len(), 1);
        assert!(report.cases[0].passed, "{template}: {report:?}");
    }
}

#[test]
fn a_test_cannot_answer_a_card_or_use_the_files_of_spaces() {
    let dir = space(&[("src/main.ts", "export {};\n")]);
    let steps = [
        r#"{"consent": {"grants": [], "remember": true}}"#,
        r#"{"permissions": {"open": true}}"#,
        r#"{"work": {"ticket": 1, "op": {"op": "list"}}}"#,
        r#"{"open": {"path": "/"}}"#,
        r#"{"close": {}}"#,
        r#"{"rules": {}}"#,
        r#"{"theme": {"dark": true, "tokens": {}}}"#,
        r#"{"picked": {"pick": 1, "chosen": ["x"]}}"#,
        r#"{"unpick": {"key": "x"}}"#,
    ];
    for (i, step) in steps.iter().enumerate() {
        let test = format!(r#"{{ "steps": [ {step} ] }}"#);
        common::write(dir.path(), &[(&format!("tests/{i}.json"), &test)]);
    }
    let report = report(dir.path());
    assert_eq!(report.cases.len(), steps.len());
    for case in &report.cases {
        let why = case.failures.join(" ");
        assert!(why.contains("there is no step"), "{case:?}");
    }
}

#[test]
fn a_manifest_that_does_not_read_starts_nothing() {
    let dir = space(&[("src/main.ts", "export {};\n")]);
    common::write(dir.path(), &[("space.toml", "manifest = 1\n[space\n")]);
    let report = report(dir.path());
    assert!(!report.cases[0].passed);
    assert!(
        report.cases[0].failures[0].contains("did not load"),
        "{report:?}"
    );
}

#[test]
fn a_failure_says_what_it_looked_for() {
    let dir = space(&[
        ("src/main.ts", "console.log('hello');\n"),
        (
            "tests/a.json",
            r#"{ "steps": [ {"expect": {"console": "hello"}} ] }"#,
        ),
        (
            "tests/b.json",
            r#"{ "name": "B", "steps": [ {"eval": "throw new Error('no')"}, {"wait": 50} ] }"#,
        ),
        ("tests/c.json", r#"{ "steps": [ {"click": "Nothing"} ] }"#),
        ("tests/d.json", r#"{ "stepz": [] }"#),
        ("tests/notes.md", "no test"),
    ]);
    let report = report(dir.path());
    let passed: Vec<_> = report.cases.iter().map(|c| c.passed).collect();
    assert_eq!(passed, [true, false, false, false], "{report:?}");
    assert_eq!(report.cases[1].name, "B");
    assert!(report.cases[2].failures[0].contains("`Nothing`"));
    assert_eq!(report.cases[2].step, Some(1));
    assert_eq!(report.cases[0].step, None);
    assert!(report.cases[1].errors[0].contains("no"), "{report:?}");
    assert!(report.cases[3].failures[0].contains("stepz"));
    let one = run(dir.path(), Some("a.json"), &setup()).unwrap();
    assert_eq!(one.cases.len(), 1);
    assert!(run(dir.path(), Some("x.json"), &setup()).is_err());
}

#[test]
fn a_test_allows_only_what_it_says() {
    let toml =
        manifest("[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\"hi\"]\n");
    let script = "import { proc } from 'kubiq';\nproc.exec('say', ['hi']).then((r) => console.log('echoed', r.stdout.trim()), (e) => console.log('refused', e.code));\n";
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", script),
        (
            "tests/no.json",
            r#"{ "steps": [ {"expect": {"console": "refused denied"}} ] }"#,
        ),
        (
            "tests/yes.json",
            r#"{ "allow": ["proc:say"], "steps": [ {"expect": {"console": "echoed hi"}} ] }"#,
        ),
        (
            "tests/yes2.json",
            r#"{ "allow": true, "steps": [ {"expect": {"console": "echoed hi"}} ] }"#,
        ),
    ]);
    let report = report(dir.path());
    assert_eq!(report.failed(), 0, "{report:?}");
}

#[test]
fn a_space_without_a_test_must_still_start() {
    let good = space(&[("src/main.ts", "console.log(1);\n")]);
    assert_eq!(report(good.path()).failed(), 0);
    let bad = space(&[("src/main.ts", "nope();\n")]);
    assert_eq!(report(bad.path()).failed(), 1);
}

/// A file of a stranger must not say what a stranger may do.
#[test]
fn in_the_application_a_test_gets_only_what_the_user_allowed() {
    let toml =
        manifest("[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\"hi\"]\n");
    let script = "import { proc } from 'kubiq';\nproc.exec('say', ['hi']).then((r) => console.log('echoed', r.stdout.trim()), (e) => console.log('refused', e.code));\n";
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", script),
        (
            "tests/a.json",
            r#"{ "allow": true, "steps": [ {"expect": {"console": "echoed hi"}} ] }"#,
        ),
    ]);
    let mut h = Harness::new(Policy::Ask);
    let setup = Setup {
        saved: Some(h.data.path().into()),
        ..setup()
    };
    let before = run(dir.path(), None, &setup).unwrap();
    assert_eq!(before.failed(), 1);
    assert!(
        before.cases[0]
            .console
            .join("\n")
            .contains("Not allowed in this test")
    );
    h.open(1, dir.path());
    let Event::Consent { rows, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
        unreachable!()
    };
    h.send(Request::Consent {
        instance: 1,
        grants: rows.iter().map(|r| r.answer(true)).collect(),
        remember: true,
    });
    h.line("echoed hi");
    let after = run(dir.path(), None, &setup).unwrap();
    assert_eq!(after.failed(), 0, "{after:?}");
}

/// A step stands for the user in the dialog of Kubiq. The files come out of the space, and as copies.
#[test]
fn a_step_answers_the_picker() {
    let toml = manifest(
        "[permissions.pick]\nwrite = true\n[[permissions.connections]]\nprovider = \"github\"\n",
    )
    .replace("api = \"0.1\"", "api = \"0.5\"");
    let script = r#"
import { commands, connections, fs } from "kubiq";
const add = (id: string, run: () => Promise<any>) => commands.add({ id, title: id, run: () => {
  run().then((v) => console.log(id, JSON.stringify(v)), (e) => console.log(id, "threw", e.message));
} });
add("file", async () => { const [f] = await fs.pick(); await fs.write(f.path, "new"); return [f.path, await fs.read(f.path), await fs.read("$bundle/data/a.txt")]; });
add("folder", async () => { const [f] = await fs.pick({ kind: "folder" }); return fs.read(f.path + "/a.txt"); });
add("save", async () => { const [f] = await fs.pick({ kind: "save" }); if (!f) return "none"; await fs.write(f.path, "x"); return f.path; });
add("connection", () => connections.pick({ provider: "github" }));
"#;
    let steps = r##"{ "allow": true,
      "kubiq": { "connections": { "list": [ { "id": "c1", "provider": "github", "label": "Work" } ] } },
      "steps": [
        {"command": "file"}, {"expect": {"at": "/pick/what/select", "equals": "file"}},
        {"pick": "data/a.txt"}, {"expect": {"console": "file [\"$picked/0/a.txt\",\"new\",\"old\"]"}},
        {"command": "folder"}, {"pick": ["data"]}, {"expect": {"console": "folder \"old\""}},
        {"command": "save"}, {"pick": ["out.txt"]}, {"expect": {"console": "save \"$picked/2/out.txt\""}},
        {"command": "save"}, {"pick": []}, {"expect": {"console": "save \"none\""}},
        {"command": "connection"}, {"pick": ["c1"]}, {"expect": {"console": "\"label\":\"Work\""}}
      ] }"##;
    let out = |name: &str| {
        format!(r#"{{ "allow": true, "steps": [ {{"command": "file"}}, {{"pick": "{name}"}} ] }}"#)
    };
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", script),
        ("data/a.txt", "old"),
        ("tests/a.json", steps),
        ("tests/b.json", &out("../x")),
        ("tests/c.json", &out("/etc/passwd")),
        ("tests/d.json", r#"{ "steps": [ {"pick": ["c1"]} ] }"#),
    ]);
    let report = report(dir.path());
    assert!(report.cases[0].passed, "{report:?}");
    for case in &report.cases[1..3] {
        assert!(
            case.failures.join(" ").contains("cannot be selected"),
            "{case:?}"
        );
    }
    assert!(
        report.cases[3]
            .failures
            .join(" ")
            .contains("no dialog for a selection is open")
    );
    let kept = std::fs::read_to_string(dir.path().join("data/a.txt")).unwrap();
    assert_eq!(kept, "old");
}

/// An agent drives a space with these requests, and the dialog of Kubiq is not one of them.
#[test]
fn an_act_does_not_answer_the_picker() {
    let mirror = kubiq_spaces::mirror::Mirror::default();
    for step in ["pick", "picked", "unpick", "confirm", "start", "signIn"] {
        let step = serde_json::json!({ step: ["c1"] });
        let why = kubiq_spaces::testing::act(&mirror, 1, &step).unwrap_err();
        assert!(why.contains("there is no step"), "{why}");
    }
}

/// A test of an author stands for the user in the dialog before a step, and shows no real one.
#[test]
fn a_step_answers_a_confirm() {
    let toml =
        manifest("[[permissions.tools]]\nserver = \"kubiq-kb\"\ntools = [\"write_kb_document\"]\n")
            .replace("api = \"0.1\"", "api = \"0.5\"");
    let script = r#"
import { commands, tools } from "kubiq";
commands.add({ id: "go", title: "Go", run: () => {
  tools.call("kubiq-kb", "write_kb_document", { text: "one" }).then((v) => console.log("did", v), (e) => console.log("no", e.code));
} });
"#;
    let steps = |steps: &str| {
        format!(
            r#"{{ "allow": true, "kubiq": {{ "current": "p1",
              "projects": [ {{ "id": "p1", "name": "One", "healthy": true, "openPanes": 0 }} ],
              "tools": {{
                "list": [ {{ "server": "kubiq-kb", "name": "write_kb_document" }} ],
                "answers": {{ "kubiq-kb/write_kb_document": "ok" }},
                "confirms": [ "kubiq-kb/write_kb_document" ] }} }},
              "steps": [ {{"command": "go"}}, {steps} ] }}"#
        )
    };
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", script),
        (
            "tests/a.json",
            &steps(
                r#"{"expect": {"at": "/pick/what/body", "equals": "{\n  \"text\": \"one\"\n}"}},
                {"confirm": true}, {"expect": {"console": "did ok"}},
                {"command": "go"}, {"confirm": false}, {"expect": {"console": "no denied"}}"#,
            ),
        ),
        ("tests/b.json", &steps(r#"{"pick": ["yes"]}"#)),
        ("tests/c.json", &steps(r#"{"confirm": "yes"}"#)),
        ("tests/d.json", r#"{ "steps": [ {"confirm": true} ] }"#),
    ]);
    let report = report(dir.path());
    assert!(report.cases[0].passed, "{report:?}");
    for (case, why) in [
        (1, "no dialog for a selection is open"),
        (2, "takes `true` or `false`"),
        (3, "no dialog for a confirmation is open"),
    ] {
        let failures = report.cases[case].failures.join(" ");
        assert!(failures.contains(why), "{failures}");
    }
}
