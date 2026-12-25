//! One space with an A2UI surface and a canvas, from load to reload.

mod common;

use common::*;
use kubiq_spaces::canvas::{CanvasEvent, FitAlign, Moved, Op};
use kubiq_spaces::host::Policy;
use kubiq_spaces::proto::{Event, Request};
use serde_json::json;

#[test]
fn a_space_draws_and_answers() {
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, &fixture("basic"));
    let Event::Opened { manifest, .. } = h.wait(|e| matches!(e, Event::Opened { .. })) else {
        unreachable!()
    };
    assert_eq!(manifest.space.id, "test.basic");
    h.ready(1);
    assert!(h.errors().is_empty(), "{}", h.dump());

    // The first message of a surface is the whole tree.
    let created = h.seen.iter().find_map(|e| match e {
        Event::A2ui {
            surface, envelope, ..
        } if surface == "form" => envelope.get("createSurface").cloned(),
        _ => None,
    });
    let created = created.expect("createSurface");
    assert_eq!(created["surfaceId"], "form");
    assert_eq!(created["dataModel"]["name"], "Ada");
    let components = created["components"].as_array().unwrap();
    let by_id = |id: &str| {
        components
            .iter()
            .find(|c| c["id"] == id)
            .unwrap_or_else(|| panic!("no {id} in {components:#?}"))
    };
    assert_eq!(by_id("root")["component"], "Column");
    assert_eq!(by_id("root.0")["text"], "hello Ada");
    assert_eq!(by_id("root.1")["value"], json!({"path": "/name"}));
    assert_eq!(by_id("root.2.counter")["text"], "count 0");
    assert_eq!(
        by_id("root.2.1")["onClick"],
        json!({"event": {"name": "click", "context": {}}})
    );
    assert_eq!(by_id("root.2.2")["onClick"]["event"]["name"], "named");
    assert_eq!(by_id("root.3")["rows"].as_array().unwrap().len(), 3);
    assert_eq!(by_id("root.r1")["text"], "Row 1");
    assert!(
        components
            .iter()
            .any(|c| c["component"] == "Text" && c["text"] == "plain text")
    );

    // The canvas arrives as one batch, and the embedded surface is an id.
    let ops = h.seen.iter().find_map(|e| match e {
        Event::Canvas { surface, ops, .. } if surface == "board" => Some(ops.clone()),
        _ => None,
    });
    let ops = ops.expect("canvas ops");
    assert!(matches!(&ops[0], Op::Reset { doc } if doc.options.snap == 8.));
    assert!(ops.iter().any(|op| matches!(op, Op::Node { node } if node.id == "inner" && node.surface.as_deref() == Some("form") && node.w == 320.)));
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::Edge { edge } if edge.label == "then"))
    );
    let layout = h.seen.iter().find_map(|e| match e {
        Event::Layout { layout, .. } => Some(layout.clone()),
        _ => None,
    });
    let layout = layout.expect("layout");
    assert_eq!(layout.centre.unwrap().panels[0].title, "Board");
    assert_eq!(layout.right.unwrap().panels[0].surface, "form");
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Commands { commands, .. } if commands[0].id == "reset"))
    );

    // A click changes the model and one component. Only those cross.
    h.send(Request::Action {
        instance: 1,
        surface: "form".into(),
        component: "root.2.1".into(),
        name: "click".into(),
        context: json!({}),
    });
    assert_eq!(
        h.a2ui("form", "updateDataModel"),
        json!({"surfaceId": "form", "path": "/count", "value": 1})
    );
    let update = h.a2ui("form", "updateComponents");
    let changed: Vec<&str> = update["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(changed, vec!["root.2.counter"]);
    assert!(update.get("removed").is_none());

    // A named event reaches `surface.on`, and the grown list sends the new rows only.
    h.send(Request::Action {
        instance: 1,
        surface: "form".into(),
        component: "root.2.2".into(),
        name: "named".into(),
        context: json!({}),
    });
    let update = h.a2ui("form", "updateComponents");
    let changed: Vec<&str> = update["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(
        changed.contains(&"root.3") && changed.contains(&"root.r3") && changed.contains(&"root"),
        "{changed:?}"
    );
    assert!(!changed.contains(&"root.r0"));

    // Two-way input: the model follows, the handler hears, and the title is drawn again.
    h.send(Request::Input {
        instance: 1,
        surface: "form".into(),
        pointer: "/name".into(),
        value: json!("Grace"),
    });
    h.line("input /name Grace");
    let update = h.a2ui("form", "updateComponents");
    assert_eq!(update["components"][0]["text"], "hello Grace");

    // A move is in the document before the handler runs.
    h.send(Request::Canvas {
        instance: 1,
        surface: "board".into(),
        event: CanvasEvent::Move {
            nodes: ["a", "b"]
                .into_iter()
                .zip(0..)
                .map(|(id, index)| Moved {
                    id: id.into(),
                    x: 5.,
                    y: 6.,
                    group: Some("done".into()),
                    index: Some(index),
                })
                .collect(),
            groups: Vec::new(),
        },
    });
    // Both moves are in the document when the one handler call reads it.
    let line = h.line("moved 2 a");
    assert_eq!(line.text, "moved 2 a to done 0 from todo 0 a,b,c,inner");
    assert!(
        line.origin
            .as_deref()
            .unwrap()
            .starts_with("src/main.tsx:45:"),
        "{:?}",
        line.origin
    );
    let Event::Canvas { ops, .. } = h.wait(|e| matches!(e, Event::Canvas { .. })) else {
        unreachable!()
    };
    assert!(
        matches!(&ops[0], Op::Node { node } if node.id == "a" && node.x == 5. && node.group.as_deref() == Some("done"))
    );

    // The view of the user reaches the handler. What the script's own `fit` gave does not, and the
    // script can still read it.
    let view = |x: f32, own: bool| Request::Canvas {
        instance: 1,
        surface: "board".into(),
        event: CanvasEvent::View {
            x,
            y: 0.,
            w: 800.,
            h: 400.,
            zoom: 0.5,
            resized: !own,
            own,
        },
    };
    h.send(view(1., false));
    let line = h.line("view");
    assert_eq!(
        line.text,
        r#"view true {"x":1,"y":0,"w":800,"h":400,"zoom":0.5}"#
    );
    let Event::Canvas { ops, .. } = h.wait(|e| matches!(e, Event::Canvas { .. })) else {
        unreachable!()
    };
    assert!(matches!(&ops[..], [Op::Fit { ids, align: FitAlign::Top }] if ids.is_empty()));
    h.send(view(2., true));
    assert_eq!(h.eval(1, "board.viewport.x"), "2");
    assert_eq!(
        h.eval(1, "board.view({ zoom: 1 }), board.viewport.w"),
        "400"
    );

    h.send(Request::Command {
        instance: 1,
        id: "reset".into(),
    });
    h.wait(|e| matches!(e, Event::Toast { text, .. } if text == "reset"));
    assert_eq!(h.eval(1, "form.model.count"), "0");
    assert_eq!(h.eval(1, "items.length + 1"), "5");
    assert_eq!(h.eval(1, "({a: 1, b: [1, 2]})"), "{ a: 1, b: [1, 2] }");
    assert_eq!(h.eval(1, "await Promise.resolve(space.name)"), "Basic");

    h.send(Request::Inspect { instance: 1 });
    let Event::Inspect { value, .. } = h.wait(|e| matches!(e, Event::Inspect { .. })) else {
        unreachable!()
    };
    assert_eq!(value["script"]["surfaces"].as_array().unwrap().len(), 2);
    assert_eq!(value["modules"], json!(["src/main.tsx", "src/data.ts"]));
    assert!(value["stats"]["memory"].as_u64().unwrap() > 0);

    h.send(Request::Close { instance: 1 });
    h.wait(|e| matches!(e, Event::Closed { .. }));
    // The state went to the disk on the way out.
    let state = std::fs::read_to_string(
        data_of(h.data.path(), "test.basic", &fixture("basic")).join("state.json"),
    )
    .unwrap();
    assert_eq!(state, r#"{"count":1}"#);
}
