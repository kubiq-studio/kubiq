use crate::state::a2ui::live::Live;
use crate::state::a2ui::{Kind, Scope};
use crate::ui::a2ui::registry::{self, ExtCtx};
use crate::ui::a2ui::{Ctx, Hooks};
use serde_json::{Value, json};

use super::diff::{self, Diff};
use super::meter::parts;
use super::parts::State;
use super::steps::first;
use super::{COMPONENTS, DRAWN, PARTS};
use crate::ui::spaces::limits;

fn form(mut component: Value, model: Value) -> Live {
    component["id"] = json!("root");
    let mut live = Live::default();
    live.apply(
        &json!({"createSurface": {"surfaceId": "s1", "components": [component],
        "dataModel": model}}),
    )
    .expect("made");
    live
}

/// Make the elements of the one component of a form.
fn draws(live: &Live) {
    super::register();
    let ctx = Ctx::new(live, Hooks::none()).expect("a surface");
    let Kind::Extension { component, props } = &ctx.surface.by_id["root"].kind else {
        panic!("not an extension");
    };
    let ext = ExtCtx {
        id: "root",
        key: "root@",
        props,
        ctx: &ctx,
        depth: 0,
        scope: Scope::default(),
        across: true,
    };
    registry::lookup(component).expect("registered")(&ext);
}

const GIT: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,3 +10,4 @@ fn main() {
 let a = 1;
--- a comment that went
+let b = 2;
+let c = 3;
 }
\\ No newline at end of file
diff --git a/old.txt b/old.txt
deleted file mode 100644
--- a/old.txt
+++ /dev/null
@@ -1 +0,0 @@
-gone
";

fn kinds(diff: &Diff) -> String {
    let sign = |line: &diff::Line| match line.kind {
        diff::Kind::File(_) => 'F',
        diff::Kind::Hunk => '@',
        diff::Kind::Added => '+',
        diff::Kind::Removed => '-',
        diff::Kind::Context => ' ',
        diff::Kind::Note => '#',
    };
    diff.lines.iter().map(sign).collect()
}

#[test]
fn a_diff_of_git_has_files_hunks_and_numbers() {
    let diff = Diff::read(GIT);
    assert_eq!(kinds(&diff), "F@ -++ #F@-");
    let numbers: Vec<_> = diff.lines[2..7].iter().map(|l| (l.old, l.new)).collect();
    assert_eq!(
        numbers,
        [
            (Some(10), Some(10)),
            (Some(11), None),
            (None, Some(11)),
            (None, Some(12)),
            (Some(12), Some(13)),
        ]
    );
    assert_eq!(diff.text(&diff.lines[3]), "-- a comment that went");
    let (a, old) = (&diff.files[0], &diff.files[1]);
    assert_eq!((a.name.as_str(), a.added, a.removed), ("src/a.rs", 2, 1));
    assert_eq!((old.name.as_str(), old.state), ("old.txt", "deleted"));
}

#[test]
fn a_diff_that_is_not_quite_one_is_still_read() {
    // No `diff` line, and the counts are wrong, as a model writes them.
    let two = "--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n-a\n+b\n+c\n--- a/y\n+++ b/y\n@@ ... @@\n+d\n";
    let diff = Diff::read(two);
    assert_eq!(kinds(&diff), "F@-++F@+");
    assert_eq!(diff.lines.last().unwrap().new, None);
    assert_eq!(diff.files[1].name, "y");

    assert_eq!(kinds(&Diff::read("+a\n-b\nwords")), "+-#");
    assert_eq!(kinds(&Diff::read("")), "");
    assert_eq!(
        kinds(&Diff::read("@@ -4294967295,2 +1,2 @@\r\n é\r\n\r\n")),
        "@  "
    );
    assert_eq!(
        Diff::read("diff --git a/n b/n\nnew file mode 1\n").files[0].state,
        "new"
    );
    for odd in [
        "--- ",
        "+++ ",
        "@@ ",
        "diff ",
        "\\",
        "-",
        "\n\n",
        "--- a\n+++ ",
        "é",
    ] {
        Diff::read(odd);
    }
}

#[test]
fn a_long_plan_shows_what_goes_on() {
    let mut states = vec![State::Done; 400];
    assert_eq!(first(&states), 300);
    states[200] = State::Active;
    assert_eq!(first(&states), 195);
    states[2] = State::Failed;
    assert_eq!(first(&states), 0);
    assert_eq!(first(&[]), 0);
}

#[test]
fn a_meter_has_no_part_under_zero_and_adds_up_the_rest() {
    let bad = json!([{"label": "a", "value": -4}, {"value": "3"}, 7, {"value": 1e308}, null]);
    let values: Vec<f64> = parts(&bad).0.iter().map(|part| part.value).collect();
    assert_eq!(values, [0.0, 3.0, 0.0, 1e200, 0.0]);
    let many = json!(vec![json!({"label": "x", "value": 1}); 100]);
    let (parts, more) = parts(&many);
    assert_eq!((parts.len(), more), (PARTS, 101 - PARTS));
    assert_eq!(parts.last().unwrap().value, more as f64);
}

#[test]
fn whatever_a_script_sends_is_drawn() {
    let odd = [
        json!(null),
        json!(true),
        json!(-1),
        json!(1e308),
        json!("NaN"),
        json!("two\nlines\t\u{1f980}"),
        json!([]),
        json!([null, 1, "a", [1], {"title": [], "state": 3, "value": {}, "id": {}}]),
        json!({"path": "/not/there"}),
        json!({"path": "/list"}),
        json!({"call": "nothing"}),
        json!({"a": 1}),
    ];
    let props = [
        "name",
        "title",
        "harness",
        "model",
        "branch",
        "activity",
        "contextPercent",
        "note",
        "selected",
        "code",
        "status",
        "priority",
        "labels",
        "assignee",
        "progress",
        "items",
        "axis",
        "text",
        "max",
        "unit",
        "legend",
        "tone",
        "icon",
        "child",
        "height",
        "fill",
        "follow",
        "label",
        "onSelect",
        "onClick",
    ];
    for (name, _) in COMPONENTS {
        draws(&form(json!({"component": name}), json!({})));
        for value in &odd {
            for prop in props {
                let list = json!({"list": vec![json!({"title": "t"}); 300]});
                let mut component = json!({"component": name, "items": [{"title": "a"}]});
                component[prop] = value.clone();
                draws(&form(component, list));
            }
        }
    }
}

#[test]
fn the_items_of_the_kit_are_rows_of_a_form() {
    let items = vec![json!({"title": "t", "label": "l", "value": 1}); 300];
    for name in ["Steps", "Timeline", "Meter"] {
        let component = json!({"component": name, "items": {"path": "/items"}});
        let size = limits::form(&form(component, json!({"items": items}))).expect(name);
        assert_eq!(size.rows, 300, "{name}");
        assert!(size.components <= DRAWN + 1, "{name}");
        let many = json!({"component": name, "items": vec![json!("a"); 100_000]});
        assert!(limits::form(&form(many, json!({}))).is_err(), "{name}");
    }
    let size = limits::form(&form(json!({"component": "Diff", "text": GIT}), json!({}))).unwrap();
    assert_eq!(size.rows, GIT.lines().count());
    let long = json!({"component": "Diff", "text": "+a\n".repeat(100_000)});
    assert!(limits::form(&form(long, json!({}))).is_err());
}
