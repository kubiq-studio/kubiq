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
