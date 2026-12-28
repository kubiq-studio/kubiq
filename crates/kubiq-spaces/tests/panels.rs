//! Splits and docks of a layout, and the grant of a live page. Line 0.3 brought them.

mod common;

use common::*;
use kubiq_spaces::grants::LIVE;
use kubiq_spaces::host::Policy;
use kubiq_spaces::manifest::Pane;
use kubiq_spaces::proto::{Direction, Event, Layout, LayoutChange, Region, Request};

/// A space of line 0.3 with this script.
fn newest(more: &str, script: &str) -> tempfile::TempDir {
    let toml = manifest(more).replace("api = \"0.1\"", "api = \"0.3\"");
    space(&[
        ("space.toml", &toml),
        ("src/main.ts", script),
        ("web/index.html", "<h1>page</h1>"),
    ])
}

/// The last layout after the script said `word`.
fn layout_at(h: &mut Harness, word: &str) -> Layout {
    h.line(word);
    let last = |e: &Event| match e {
        Event::Layout { layout, .. } => Some(layout.clone()),
        _ => None,
    };
    h.seen.iter().rev().find_map(last).unwrap()
}

fn ids(region: &Region) -> Vec<Vec<&str>> {
    let stacks = region.stacks("");
    stacks
        .iter()
        .map(|(_, r)| r.panels.iter().map(|p| p.id.as_str()).collect())
        .collect()
}

#[test]
fn a_region_splits_and_heals() {
    let dir = newest(
        "",
        r##"
import { ui, layout } from "kubiq";
const [a, b, c, d] = ["a", "b", "c", "d"].map((id) => ui.a2ui(id));
const said = (word: string) => new Promise<void>((done) => setTimeout(() => { console.log(word); done(); }, 30));
layout.set({
  centre: { direction: "column", groups: [
    { share: 0.7, panels: [{ id: "a", surface: a }] },
    { share: 0.3, panels: [{ id: "b", surface: b, dock: 1 as any }] },
  ] },
});
await said("first");
layout.open("centre", { id: "c", surface: c }, { near: "a", split: "row" });
layout.open("centre", { id: "d", surface: d }, { near: "b" });
await said("second");
layout.close("c");
layout.close("b");
layout.close("d");
await said("third");
for (const wrong of [{ split: "up" }, { near: "a", split: "x" }]) {
  try { layout.open("centre", c, wrong as any); } catch (e: any) { console.log("wrong:", e.message); }
}
"##,
    );
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());

    let first = layout_at(&mut h, "first").centre.unwrap();
    assert_eq!(first.direction, Direction::Column);
    assert_eq!(first.groups[0].share, Some(0.7));
    assert_eq!(first.groups[1].panels[0].dock, Some(true));
    assert_eq!(ids(&first), [["a"], ["b"]]);

    // The new stack stands beside `a`, in the place where `a` alone was.
    let second = layout_at(&mut h, "second").centre.unwrap();
    assert_eq!(second.groups[0].direction, Direction::Row);
    assert_eq!(second.groups[0].share, Some(0.7));
    assert_eq!(ids(&second), [vec!["a"], vec!["c"], vec!["b", "d"]]);

    // No split stays with one group.
    let third = layout_at(&mut h, "third").centre.unwrap();
    assert!(third.groups.is_empty());
    assert_eq!(ids(&third), [["a"]]);
}

#[test]
fn a_share_that_the_user_gave_stays_in_the_script() {
    let dir = newest(
        "",
        r##"
import { ui, layout } from "kubiq";
const [a, b, c] = ["a", "b", "c"].map((id) => ui.a2ui(id));
layout.set({ centre: { groups: [{ panels: [a] }, { panels: [b] }] } });
layout.on("activate", () => { layout.open("centre", c, { near: "b" }); setTimeout(() => console.log("again"), 30); });
setTimeout(() => console.log("up"), 30);
"##,
    );
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    h.line("up");
    let changes = [
        LayoutChange::Share {
            group: "centre".into(),
            shares: vec![0.25, 0.75],
        },
        LayoutChange::Activate { panel: "a".into() },
    ];
    for change in changes {
        h.send(Request::Layout {
            instance: 1,
            change,
        });
    }
    let centre = layout_at(&mut h, "again").centre.unwrap();
    let shares: Vec<_> = centre.groups.iter().map(|g| g.share).collect();
    assert_eq!(shares, [Some(0.25), Some(0.75)]);
}

#[test]
fn a_split_has_a_limit() {
    let deep = |n: usize| {
        let mut region = "{ panels: [a] }".to_string();
        for _ in 0..n {
            region = format!("{{ groups: [{region}, {{ panels: [b] }}] }}");
        }
        format!("layout.set({{ centre: {region} }});")
    };
    let wide =
        "layout.set({ centre: { groups: Array.from({ length: 9 }, () => ({ panels: [a] })) } });";
    for (set, why) in [
        (deep(4), Some("stand at most 3 deep")),
        (wide.to_string(), Some("has 9 groups. It holds 8.")),
        (deep(3), None),
    ] {
        let script = format!(
            "import {{ ui, layout }} from 'kubiq';\nconst a = ui.a2ui('a'), b = ui.a2ui('b');\n{set}\nsetTimeout(() => console.log('done'), 30);\n"
        );
        let dir = newest("", &script);
        let mut h = Harness::new(Policy::AllowAll);
        h.open(1, dir.path());
        match why {
            None => assert!(layout_at(&mut h, "done").centre.is_some()),
            Some(why) => {
                h.wait(|e| match e {
                    Event::Console { line, .. } => line.text.contains(why),
                    Event::Crashed { reason, .. } => reason.contains(why),
                    _ => false,
                });
            }
        }
    }
}

const LIVE_PAGE: &str = "import { ui } from 'kubiq';\nui.html('p', 'web/index.html', { render: 'live' });\nui.html('q', 'web/index.html');\n";

fn live(h: &Harness, id: &str) -> bool {
    let find = |e: &Event| match e {
        Event::Html { surface, live, .. } if surface == id => Some(*live),
        _ => None,
    };
    h.seen.iter().find_map(find).unwrap()
}

#[test]
fn a_live_page_needs_the_manifest_and_the_user() {
    let dir = newest("[web]\nlive = true\n", LIVE_PAGE);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    assert!(live(&h, "p") && !live(&h, "q"));

    // The user is asked, and a no gives pictures.
    for allowed in [true, false] {
        let mut h = Harness::new(Policy::Ask);
        h.open(1, dir.path());
        let Event::Consent { rows, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
            unreachable!()
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, LIVE);
        h.send(Request::Consent {
            instance: 1,
            grants: rows.iter().map(|r| r.answer(allowed)).collect(),
            remember: false,
        });
        h.ready(1);
        assert_eq!(live(&h, "p"), allowed);
    }

    // The manifest does not say so: there is nothing to ask, and the script hears it.
    let dir = newest("", LIVE_PAGE);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    assert!(h.crashed(1).contains("live = true"));
}

/// The protocol finds the outer element by the id `root`, whatever id the script gave it.
#[test]
fn the_outer_element_keeps_the_id_root() {
    let dir = newest(
        "",
        r##"
import { ui } from "kubiq";
import { Column, Text } from "kubiq/a2ui";
ui.a2ui("a").render(Column({ id: "mine", children: [Text({ id: "own", text: "x" })] }));
setTimeout(() => console.log("up"), 30);
"##,
    );
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    h.line("up");
    let sent = h.seen.iter().find_map(|e| match e {
        Event::A2ui { envelope, .. } => Some(envelope.to_string()),
        _ => None,
    });
    let sent = sent.unwrap();
    assert!(
        sent.contains("\"root\"") && sent.contains("\"own\""),
        "{sent}"
    );
    assert!(!sent.contains("\"mine\""), "{sent}");
}

#[test]
fn a_panel_opens_in_the_docks_on_demand() {
    let toml = manifest("").replace("api = \"0.1\"", "api = \"0.6\"");
    let dir = space(&[
        ("space.toml", &toml),
        (
            "src/main.ts",
            r##"
import { ui, layout } from "kubiq";
const g = globalThis as any;
g.layout = layout;
const [main, side, log] = ["main", "side", "log"].map((id) => ui.a2ui(id));
g.side = side; g.log = log; g.main = main;
layout.set({ centre: main, left: side });
layout.on("close", (id) => console.log("closed", id));
g.many = () => { for (let i = 0; i < 9; i++) layout.dock("right", { id: "p" + i, surface: log }); };
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let mut after = |code: &str| {
        h.send(Request::Eval {
            instance: 1,
            source: code.into(),
            ask: None,
        });
        match h.wait(|e| matches!(e, Event::Layout { .. })) {
            Event::Layout { layout, .. } => layout,
            _ => unreachable!(),
        }
    };
    let docks = |l: &Layout| -> Vec<(Pane, String, bool)> {
        let all = l.docks.iter();
        all.map(|d| (d.side, d.panel.id.clone(), d.panel.closable))
            .collect()
    };
    let one = after("layout.dock('bottom', { id: 'log', title: 'Log', surface: log })");
    assert_eq!(docks(&one), [(Pane::Bottom, "log".into(), true)]);
    assert!(one.centre.is_some() && one.left.is_some());

    // The same panel again comes to the front, and a new layout does not close it.
    let raise = one.docks[0].raise;
    let two = after("layout.dock('right', { id: 'log', surface: log, closable: false })");
    assert_eq!(docks(&two), [(Pane::Right, "log".into(), false)]);
    assert!(two.docks[0].raise > raise);
    let three = after("layout.set({ centre: main })");
    assert_eq!(three.docks, two.docks);
    let four = after("layout.focus('log')");
    assert!(four.docks[0].raise > two.docks[0].raise);
    let five = after("layout.update('log', { title: 'New' })");
    assert_eq!(five.docks[0].panel.title, "New");
    assert_eq!(five.docks[0].raise, four.docks[0].raise);

    // A panel stands in one place.
    let six = after("layout.dock('left', main)");
    assert_eq!(docks(&six).len(), 2);
    assert!(six.centre.is_none());
    let seven = after("layout.open('centre', { id: 'main', surface: main })");
    assert_eq!(docks(&seven), [(Pane::Right, "log".into(), false)]);
    assert!(after("layout.close('log')").docks.is_empty());

    let full = after("many()");
    assert_eq!(full.docks.len(), 8);
    h.send(Request::Layout {
        instance: 1,
        change: LayoutChange::Close { panel: "p3".into() },
    });
    h.line("closed p3");
    assert!(h.errors().iter().any(|e| e.contains("RangeError")));
    let left = h.eval(
        1,
        "layout.update('p3', { title: 'x' }), layout.dock('right', { id: 'p9', surface: log })",
    );
    assert_eq!(left, "undefined");
}
