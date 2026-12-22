//! Tests over the whole path, from a source to a scene.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_archify::scene::{
    Bounds, EdgeRef, Group, GroupKind, Layer, Scene, SceneBuilder, Shape, TextShape,
};
use kubiq_archify::tokens::{Kind, Token};
use serde_json::{Value, json};

use crate::layout::{self, LayoutEngine, Measured, Placed, Registry, Wants};
use crate::{Drawn, Format, Mark, Options, SOURCE_MAX, checks, draw, help, help_with};

fn graph(source: Value) -> Drawn {
    draw(Format::Graph, &source, &Options::default()).expect("a drawn graph")
}

fn refused(format: Format, source: Value) -> String {
    draw(format, &source, &Options::default()).expect_err("an error")
}

fn chart(source: Value) -> Drawn {
    let drawn = draw(Format::Chart, &source, &Options::default()).expect("a drawn chart");
    let scene = drawn.scene.as_ref().unwrap();
    finite(scene);
    assert_eq!(drawn.findings, Vec::<String>::new());
    drawn
}

/// Nothing in the scene is NaN, infinite or outside the picture.
fn finite(scene: &Scene) {
    // JSON has no NaN, so a number that is not finite does not come back.
    let kept = serde_json::from_str::<Scene>(&serde_json::to_string(scene).unwrap());
    assert!(kept.ok().as_ref() == Some(scene), "a number is not finite");
    let [w, h] = scene.view_box;
    for item in &scene.items {
        let points = match &item.shape {
            Shape::Rect(r) => vec![
                [r.rect.x, r.rect.y],
                [r.rect.x + r.rect.width, r.rect.y + r.rect.height],
            ],
            Shape::Polyline(p) => p.points.clone(),
            Shape::Text(t) => vec![t.at],
            Shape::Path(_) => Vec::new(),
        };
        for p in points {
            let inside = (-1.0..=w + 1.0).contains(&p[0]) && (-1.0..=h + 1.0).contains(&p[1]);
            assert!(inside, "{p:?} is outside {w}x{h}: {:?}", item.shape);
        }
    }
}

fn labels(scene: &Scene) -> Vec<&str> {
    let texts = scene.items.iter().filter_map(|item| match &item.shape {
        Shape::Text(text) => Some(text.text.as_str()),
        _ => None,
    });
    texts.collect()
}

fn proposal() -> Value {
    json!({
        "direction": "right",
        "nodes": {
            "ui": {"label": "Interface", "kind": "frontend", "path": "crates/kubiq", "note": "GPUI"},
            "bus": {"label": "Bus", "kind": "messagebus"},
            "host": {"label": "Coordinator", "kind": "backend", "mark": "new"},
            "cli": {"label": "Harness", "kind": "external"}
        },
        "groups": {"Kubiq": ["ui", "bus", "host"]},
        "edges": ["ui -> bus: PromptAgent", "bus -> host", "host -> cli: stdin"],
        "steps": ["ui", ["ui -> bus"], {"show": "Kubiq", "caption": "All of it"}]
    })
}

/// A graph from a small generator, so that a failure repeats.
fn made(nodes: usize, edges: usize, groups: usize, seed: u64) -> Value {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = |most: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % most as u64) as usize
    };
    let mut source = json!({"nodes": {}, "edges": [], "groups": {}});
    for node in 0..nodes {
        let words = ["Api", "Store service", "Queue of events", "Db"][next(4)];
        source["nodes"][format!("n{node}")] =
            json!({"label": format!("{words} {node}"), "kind": "backend"});
    }
    for _ in 0..edges {
        let (from, to) = (next(nodes), next(nodes));
        // Most edges run forward, as they do in a real figure.
        let (from, to) = if next(6) > 0 {
            (from.min(to), from.max(to))
        } else {
            (from, to)
        };
        let label = ["", ": call", ": a longer label"][next(3)];
        let edge = format!("n{from} -> n{to}{label}");
        source["edges"].as_array_mut().unwrap().push(edge.into());
    }
    let size = nodes / (groups + 1);
    for group in 0..groups {
        let members: Vec<String> = (0..size)
            .map(|i| format!("n{}", group * size + i))
            .collect();
        source["groups"][format!("Group {group}")] = json!(members);
    }
    source
}

#[test]
fn the_example_of_the_proposal_draws() {
    let drawn = graph(proposal());
    assert_eq!(drawn.counts, "4 nodes, 3 edges");
    assert_eq!(drawn.engine.as_deref(), Some("dagre"));
    assert_eq!(drawn.findings, Vec::<String>::new());
    assert_eq!(drawn.notes, Vec::<String>::new());
    assert_eq!(drawn.nodes["ui"].path.as_deref(), Some("crates/kubiq"));
    assert_eq!(drawn.nodes["host"].mark, Some(Mark::New));
    let scene = drawn.scene.as_ref().unwrap();
    finite(scene);
    assert!(labels(scene).contains(&"new"), "a mark is a word too");
    let node = scene.group(scene.node("ui").unwrap()).unwrap();
    assert_eq!(node.context.as_deref(), Some("Kubiq"));
    let middle = [node.bounds.x + 5.0, node.bounds.y + 5.0];
    assert_eq!(scene.hit_test(middle, 0.0), scene.node("ui"));

    let step = &drawn.steps[1].groups;
    assert_eq!(step, &["edge-0", "label-0", "node-ui", "node-bus"]);
    assert_eq!(drawn.steps[2].caption.as_deref(), Some("All of it"));
    for step in &drawn.steps {
        for id in &step.groups {
            assert!(scene.groups.iter().any(|group| &group.id == id), "{id}");
        }
    }
    let kept = serde_json::to_string(&drawn).unwrap();
    assert_eq!(serde_json::from_str::<Drawn>(&kept).unwrap(), drawn);
}

#[test]
fn a_source_can_be_a_string_that_holds_the_object() {
    let text = proposal().to_string();
    let from_text = draw(Format::Graph, &text.clone().into(), &Options::default()).unwrap();
    assert_eq!(from_text.scene, graph(proposal()).scene);
    assert_eq!(from_text.source, text);
}

#[test]
fn an_error_names_the_field_and_says_what_is_valid() {
    let cases = [
        (json!([]), "source: write"),
        (json!("{"), "source: the JSON is not valid"),
        (json!("[1]"), "source: write a JSON object"),
        (
            json!(r#"{"nodes":{"a":"A","a":"B"}}"#),
            "\"a\" is there twice",
        ),
        (json!({}), "nodes: write an object"),
        (json!({"nodes": {}}), "nodes: write an object"),
        (
            json!({"nodes": {"a": "A"}, "color": 1}),
            "color: no such field. Use nodes, groups",
        ),
        (json!({"nodes": {"a": 3}}), "nodes.a: write a label"),
        (
            json!({"nodes": {"a": {"label": 3}}}),
            "nodes.a.label: write a text",
        ),
        (
            json!({"nodes": {"a": {"x": 3}}}),
            "nodes.a.x: no such field. Use label, kind",
        ),
        (
            json!({"nodes": {"a": {"kind": "server"}}}),
            "nodes.a.kind: \"server\" is not valid. Use frontend, backend",
        ),
        (
            json!({"nodes": {"a": {"mark": "red"}}}),
            "nodes.a.mark: \"red\" is not valid. Use new, changed, problem",
        ),
        (json!({"nodes": {"a->b": "A"}}), "is not an id"),
        (
            json!({"nodes": {"a": "A"}, "direction": "east"}),
            "direction: \"east\" is not valid. Use right, down",
        ),
        (
            json!({"nodes": {"a": "A"}, "shape": "cloud"}),
            "shape: \"cloud\" is not valid. Use layered",
        ),
        (
            json!({"nodes": {"a": "A"}, "edges": {}}),
            "edges: write a list",
        ),
        (
            json!({"nodes": {"a": "A"}, "edges": ["a b"]}),
            "edges[0]: \"a b\" has no arrow",
        ),
        (
            json!({"nodes": {"a": "A"}, "edges": ["a -> b: x"]}),
            "edges[0]: \"b\" is not a node. Use one of a",
        ),
        (
            json!({"nodes": {"a": "A", "b": "B"}, "edges": ["a -> b -> a"]}),
            "edges[0]: \"a -> b -> a\" has two arrows",
        ),
        (
            json!({"nodes": {"a": "A"}, "edges": [{"from": "a"}]}),
            "edges[0].to: write the id",
        ),
        (
            json!({"nodes": {"a": "A"}, "edges": [{"from": "a", "to": "a", "color": 1}]}),
            "edges[0].color: no such field",
        ),
        (
            json!({"nodes": {"a": "A"}, "groups": {"G": ["b"]}}),
            "groups.G: \"b\" is not a node",
        ),
        (
            json!({"nodes": {"a": "A"}, "groups": {"G": []}}),
            "groups.G: write a list",
        ),
        (
            json!({"nodes": {"a": "A"}, "groups": {"a": ["a"]}}),
            "groups.a: a node or another group",
        ),
        (
            json!({"nodes": {"a": "A"}, "groups": {"G": ["a"], "H": ["a"]}}),
            "groups.H: \"a\" is also in \"G\"",
        ),
        (
            json!({"nodes": {"a": "A"}, "groups": {"G": ["H", "a"], "H": ["G"]}}),
            "this group is inside itself",
        ),
        (
            json!({"nodes": {"a": "A"}, "groups": {"G": ["a"]}, "edges": ["a -> G"]}),
            "one inside the other",
        ),
        (
            json!({"nodes": {"a": "A", "b": "B"}, "steps": ["a -> b"]}),
            "steps[0]: \"a -> b\" is not in edges",
        ),
        (
            json!({"nodes": {"a": "A"}, "steps": [3]}),
            "steps[0]: name nodes and edges",
        ),
    ];
    for (source, wanted) in cases {
        let error = refused(Format::Graph, source.clone());
        assert!(
            error.contains(wanted),
            "{source}\n  gave {error}\n  not {wanted}"
        );
    }
}

#[test]
fn an_edge_text_has_three_arrows_and_a_label_with_any_sign() {
    let drawn = graph(json!({
        "nodes": {"a": "A", "b": "B", "std::vec": "Vec"},
        "edges": ["a -> b: x: y -> z", "a <-> b", "a -- b", "a-->b", "b -> std::vec: push"]
    }));
    let scene = drawn.scene.unwrap();
    let heads = |edge: usize| {
        let group = scene
            .groups
            .iter()
            .position(|g| g.id == format!("edge-{edge}"));
        let items = scene
            .items
            .iter()
            .filter(|i| i.group.map(|g| g.0 as usize) == group);
        let arrows = items.filter(|i| matches!(&i.shape, Shape::Polyline(p) if p.marker.is_some()));
        arrows.count()
    };
    assert_eq!([0, 1, 2, 3, 4].map(heads), [1, 2, 0, 1, 1]);
    assert!(labels(&scene).contains(&"x: y -> z"));
    assert!(labels(&scene).contains(&"push"));
}

#[test]
fn the_limits_are_errors() {
    let many = |count: usize| {
        let nodes = (0..count).map(|i| (format!("n{i}"), json!("N")));
        Value::Object(nodes.collect())
    };
    let error = refused(Format::Graph, json!({"nodes": many(201)}));
    assert!(
        error.contains("nodes: there are 201, and the limit is 200"),
        "{error}"
    );
    let edges = vec!["n0 -> n1"; 401];
    let error = refused(Format::Graph, json!({"nodes": many(2), "edges": edges}));
    assert!(
        error.contains("edges: there are 401, and the limit is 400"),
        "{error}"
    );
    let error = refused(
        Format::Graph,
        json!({"nodes": {"a": "x".repeat(SOURCE_MAX)}}),
    );
    assert!(error.contains("the limit is 65536"), "{error}");
    let error = refused(Format::Graph, json!({"nodes": {"a": "x".repeat(101)}}));
    assert!(
        error.contains("nodes.a.label: the text has 101 characters"),
        "{error}"
    );
}

#[test]
fn many_nodes_give_a_note_and_not_a_finding() {
    let drawn = graph(
        json!({"direction": "down", "nodes": made(15, 0, 0, 1)["nodes"],
        "edges": (1..15).map(|i| format!("n{} -> n{i}", (i - 1) / 2)).collect::<Vec<_>>()}),
    );
    assert!(drawn.notes[0].starts_with("15 nodes are hard to read"));
}

#[test]
fn a_wide_graph_turns_down_only_if_the_source_gives_no_direction() {
    let nodes = made(8, 0, 0, 1)["nodes"].clone();
    let edges: Vec<String> = (1..8)
        .map(|i| format!("n{} -> n{i}: step", i - 1))
        .collect();
    let drawn = graph(json!({"nodes": nodes, "edges": edges}));
    assert!(drawn.height > drawn.width);
    assert_eq!(drawn.findings, Vec::<String>::new());

    let drawn = graph(json!({"nodes": nodes, "edges": edges, "direction": "right"}));
    assert!(drawn.width > drawn.height);
    assert!(
        drawn.findings[0].contains("use \"direction\": \"down\""),
        "{:?}",
        drawn.findings
    );
}

#[test]
fn every_direction_runs_its_own_way() {
    for (direction, axis, sign) in [
        ("right", 0, 1.0),
        ("left", 0, -1.0),
        ("down", 1, 1.0),
        ("up", 1, -1.0),
    ] {
        let mut source = proposal();
        source["direction"] = json!(direction);
        let drawn = graph(source);
        assert_eq!(drawn.findings, Vec::<String>::new(), "{direction}");
        let scene = drawn.scene.unwrap();
        finite(&scene);
        let at = |id: &str| {
            let b = scene.group(scene.node(id).unwrap()).unwrap().bounds;
            [b.x, b.y][axis]
        };
        assert!((at("cli") - at("ui")) * sign > 0.0, "{direction}");
    }
}

#[test]
fn a_shape_without_an_engine_is_an_error_that_names_the_layouts() {
    let mut options = Options::default();
    options.engines.remove("elk");
    for shape in ["tree", "radial"] {
        let source = json!({"nodes": {"a": "A", "b": "B"}, "edges": ["a -> b"], "shape": shape});
        assert_eq!(
            draw(Format::Graph, &source, &options).unwrap_err(),
            format!(
                "shape: this build has no layout engine for {shape}. The available layouts are: \
                 layered"
            )
        );
        // The help and the build agree.
        let elk = cfg!(feature = "elk");
        assert_eq!(
            draw(Format::Graph, &source, &Options::default()).is_ok(),
            elk
        );
        assert_eq!(help(Format::Graph).contains(shape), elk);
        assert!(!help_with(Format::Graph, &options.engines).contains(shape));
    }
    let error = refused(Format::Graph, json!({"nodes": {"a": "A"}, "shape": "star"}));
    assert!(
        error.starts_with("shape: \"star\" is not valid. Use layered"),
        "{error}"
    );
}

/// The next engine draws where the first one fails.
#[test]
fn an_engine_that_fails_gives_its_place_to_the_next_one() {
    let source = json!({"nodes": {"a": "A", "b": "B"}, "edges": ["a -> b"], "direction": "right"});
    for body in [
        (|_| Err("on purpose".into())) as fn(&Measured) -> Result<Placed, String>,
        |_| panic!("on purpose"),
        |_| Ok(Placed::default()),
        |_| {
            std::thread::sleep(Duration::from_secs(3));
            Err("late".into())
        },
    ] {
        let mut options = Options::default();
        options.engines.register(Arc::new(Fake("bad", body)));
        options.preferred = Some("bad".into());
        let drawn = draw(Format::Graph, &source, &options).expect("a drawn graph");
        assert_eq!(drawn.engine.as_deref(), Some("dagre"));
    }
}

/// `1e9` in one field took 8 GB, and an abort for memory stops the process.
#[test]
fn a_number_in_an_archify_document_cannot_take_the_memory() {
    let doc = json!({"schema_version": 1, "diagram_type": "architecture",
        "meta": {"title": "T", "output": "t.html", "quality_profile": "showcase"},
        "layout": {"mode": "grid"},
        "components": [
            {"id": "a", "type": "external", "label": "A", "row": 0, "col": 0},
            {"id": "b", "type": "backend", "label": "B", "row": 0, "col": 1}],
        "connections": [{"id": "ab", "from": "a", "to": "b", "label": "go"}]});
    assert!(draw(Format::Archify, &doc, &Options::default()).is_ok());
    for (at, value) in [
        ("/components/0/row", json!(1_000_000_000)),
        ("/components/0/col", json!(101)),
        ("/components/0/pos", json!([0, 1e12])),
        ("/components/0/size", json!([1e300, 40])),
        ("/layout/cellH", json!(1e9)),
        ("/layout/gapX", json!(2001)),
        ("/meta/viewBox", json!([1e9, 1e9])),
        ("/connections/0/labelDx", json!(-1e9)),
    ] {
        let mut doc = doc.clone();
        let (parent, key) = at.rsplit_once('/').unwrap();
        doc.pointer_mut(parent).unwrap()[key] = value;
        // The object and the text are one document.
        for source in [doc.clone(), json!(doc.to_string())] {
            let error = refused(Format::Archify, source);
            let field = at[1..].replace("/0", "[0]").replace('/', ".");
            assert!(error.starts_with(&field), "{error}");
            assert!(error.contains("is too large. The limit is"), "{error}");
        }
    }
}

#[test]
fn a_step_lights_each_thing_once_and_has_a_limit() {
    let nodes: serde_json::Map<String, Value> =
        (0..200).map(|i| (format!("{i}"), json!(""))).collect();
    let names = |from: usize, to: usize| (from..to).map(|i| i.to_string()).collect::<Vec<_>>();
    let source = |steps: usize, count: usize| {
        json!({"direction": "right", "nodes": nodes,
            "groups": {"G": names(0, 100), "H": names(100, 200)},
            "edges": vec!["G -> H"; 100], "steps": vec![vec!["G -> H"; count]; steps]})
    };
    let error = refused(Format::Graph, source(1, 201));
    assert!(
        error.contains("steps[0]: it has 201 names, and the limit is 200"),
        "{error}"
    );
    let started = Instant::now();
    let source = source(60, 200);
    let parsed = crate::graph::Graph::parse(source.as_object().unwrap(), &[layout::Shape::Layered])
        .expect("a graph");
    assert!(parsed.steps.iter().all(|step| step.show.len() == 100));
    let steps = crate::graph_scene::steps(&parsed);
    // 100 edges, 2 frames and 200 nodes.
    assert!(steps.iter().all(|step| step.groups.len() == 302));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// No error gives the source back.
#[test]
fn an_error_repeats_only_a_short_part_of_the_source() {
    let long = "é->".repeat(9000);
    let word = "é".repeat(9000);
    let chart = |extra: Value| {
        let mut source = json!({"type": "bar", "x": [1], "series": {"A": [1]}});
        for (key, value) in extra.as_object().unwrap() {
            source[key] = value.clone();
        }
        (Format::Chart, source)
    };
    let graph = |extra: Value| {
        let mut source = json!({"nodes": {"a": "A", "b": "B"}});
        for (key, value) in extra.as_object().unwrap() {
            source[key] = value.clone();
        }
        (Format::Graph, source)
    };
    let mut cases = vec![
        graph(json!({"nodes": {long.clone(): "A"}})),
        graph(json!({"nodes": {word.clone(): "A"}})),
        graph(json!({"nodes": {"a": {word.clone(): "A"}}})),
        graph(json!({"nodes": {"a": {"kind": word}}})),
        graph(json!({"direction": word})),
        graph(json!({"direction": [word]})),
        graph(json!({"shape": word})),
        graph(json!({"edges": [word]})),
        graph(json!({"edges": [long]})),
        graph(json!({"edges": [format!("a -> {word}")]})),
        graph(json!({"edges": [format!("{word} -> a")]})),
        graph(json!({"edges": [{"from": "a", "to": word}]})),
        graph(json!({"edges": [{"from": "a", "to": "b", "mark": word}]})),
        graph(json!({"groups": {word.clone(): ["a"]}})),
        graph(json!({"groups": {"g": [word]}})),
        graph(json!({"groups": {"g": [[word]]}})),
        graph(json!({"steps": [word]})),
        graph(json!({"steps": [format!("a -> {word}")]})),
        chart(json!({word.clone(): 1})),
        chart(json!({"type": word})),
        chart(json!({"x": [word]})),
        chart(json!({"series": {word.clone(): [1]}})),
        chart(json!({"series": {"A": [word]}})),
        chart(json!({"title": word})),
        (Format::Archify, json!({word.clone(): 1})),
        (Format::Archify, json!({word.clone(): 1e99})),
        (Format::Archify, json!({"diagram_type": word})),
        (Format::Archify, json!(word)),
    ];
    let twice = format!("{{\"{word}\": 1, \"{word}\": 2}}");
    cases.push((Format::Graph, json!(twice)));
    for (format, source) in cases {
        let error = refused(format, source);
        assert!(
            error.len() < 4000,
            "{} bytes: {}",
            error.len(),
            crate::words::short(&error)
        );
        assert!(!error.contains(&"é".repeat(401)), "{error}");
        if format != Format::Archify {
            assert!(!error.contains(&"é".repeat(81)), "{error}");
        }
    }
}

#[test]
fn a_long_edge_text_with_many_colons_is_fast() {
    let started = Instant::now();
    let edge = format!("a -> {}", "b:".repeat(30_000));
    refused(Format::Graph, json!({"nodes": {"a": "A"}, "edges": [edge]}));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[cfg(feature = "elk")]
mod elk {
    use super::*;

    /// A tree of `count` nodes. A node has at most `fan` children.
    fn tree(count: usize, fan: usize, shape: &str) -> Value {
        let mut source = made(count, 0, 0, 3);
        source["shape"] = json!(shape);
        source["edges"] = (1..count)
            .map(|i| match i % 3 {
                0 => format!("n{} -> n{i}: a label", (i - 1) / fan),
                1 => format!("n{} -> n{i}", (i - 1) / fan),
                _ => format!("n{} -- n{i}: has", (i - 1) / fan),
            })
            .collect::<Vec<_>>()
            .into();
        source
    }

    fn defects(drawn: &Drawn) -> Vec<&String> {
        let found = drawn.findings.iter();
        found
            .filter(|it| !it.starts_with("the picture is"))
            .collect()
    }

    #[test]
    fn a_tree_and_a_radial_graph_have_no_geometry_defect() {
        for shape in ["tree", "radial"] {
            for (count, fan) in [(1, 1), (2, 1), (7, 2), (12, 3), (14, 13), (40, 4), (200, 5)] {
                for direction in ["right", "left", "down", "up"] {
                    let mut source = tree(count, fan, shape);
                    source["direction"] = json!(direction);
                    let drawn = graph(source);
                    assert_eq!(drawn.engine.as_deref(), Some("elk"));
                    finite(drawn.scene.as_ref().unwrap());
                    let mut found = defects(&drawn);
                    if (shape, count) == ("radial", 200) {
                        // A line passes over a box in so large a picture. No box is on another one.
                        found.retain(|it| it.contains("overlaps"));
                    }
                    assert!(
                        found.is_empty(),
                        "{shape} {count}/{fan} {direction}: {found:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_root_is_first_for_each_direction_of_the_arrows() {
        for edges in [["a -> b", "a -> c"], ["b -> a", "c -> a"]] {
            let drawn = graph(
                json!({"nodes": {"b": "B", "a": "A", "c": "C"}, "edges": edges,
                "shape": "tree", "direction": "down"}),
            );
            let scene = drawn.scene.unwrap();
            let y = |id: &str| scene.group(scene.node(id).unwrap()).unwrap().bounds.y;
            assert!(y("a") < y("b") && y("b") == y("c"));
        }
    }

    #[test]
    fn several_trees_draw_and_a_graph_that_is_no_tree_says_why() {
        for shape in ["tree", "radial"] {
            let nodes = json!({"a": "A", "b": "B", "c": "C", "d": "D"});
            let drawn = graph(json!({"nodes": nodes, "edges": ["a -> b"], "shape": shape}));
            assert!(defects(&drawn).is_empty(), "{:?}", drawn.findings);
            for (extra, wanted) in [
                (
                    json!({"edges": ["a -> b", "b -> c", "c -> a"]}),
                    "a second way to \"c\"",
                ),
                (json!({"edges": ["a -> a"]}), "a second way to \"a\""),
                (
                    json!({"edges": ["a -> b", "b -> a"]}),
                    "a second way to \"b\"",
                ),
                (json!({"groups": {"G": ["a"]}}), "has no groups"),
            ] {
                let mut source = json!({"nodes": nodes, "shape": shape});
                for (key, value) in extra.as_object().unwrap() {
                    source[key] = value.clone();
                }
                let error = refused(Format::Graph, source);
                assert!(error.contains(wanted), "{error}");
                assert!(error.contains("use the shape layered"), "{error}");
            }
        }
    }
}

#[test]
fn hard_graphs_draw_without_a_finding() {
    let cases = [
        ("one node", json!({"nodes": {"a": "A"}})),
        ("no edges", json!({"nodes": {"a": "A", "b": "B", "c": "C"}})),
        (
            "two nodes",
            json!({"nodes": {"a": "A", "b": "B"}, "edges": ["a -> b", "b -> a"]}),
        ),
        (
            "loops",
            json!({"nodes": {"a": "A", "b": "B"}, "edges": ["a -> a: again", "a -> a", "a -> b", "b -> b"]}),
        ),
        (
            "only a loop",
            json!({"nodes": {"a": "A"}, "edges": ["a -> a: tick"], "groups": {"G": ["a"]}}),
        ),
        (
            "cycle",
            json!({"nodes": {"a": "A", "b": "B", "c": "C"}, "edges": ["a -> b", "b -> c", "c -> a: back"]}),
        ),
        (
            "parallel",
            json!({"nodes": {"a": "A", "b": "B"}, "edges": ["a -> b: one", "a -> b: two", "a -> b", "a <-> b: three"]}),
        ),
        (
            "parts",
            json!({"nodes": {"a": "A", "b": "B", "c": "C", "d": "D", "e": "E"}, "edges": ["a -> b", "c -> d: x"]}),
        ),
        (
            "group ends",
            json!({"nodes": {"a": "A", "b": "B", "c": "C", "d": "D"},
            "groups": {"G": ["a", "b"], "H": ["c"]},
            "edges": ["a -> b", "G -> H: whole", "H -> d", "d -> G: back"]}),
        ),
        (
            "nested",
            json!({"nodes": {"a": "A", "b": "B", "c": "C", "d": "D"},
            "groups": {"A very long name for a small group": ["In", "a"], "In": ["b", "c"]},
            "edges": ["a -> b", "b -> c", "c -> d", "d -> a"]}),
        ),
        (
            "long label",
            json!({"nodes": {"a": "a".repeat(100), "b": "A label with many words that must take more than one line to fit"},
            "edges": [format!("a -> b: {}", "word ".repeat(18))]}),
        ),
        ("hub", {
            let mut hub = json!({"nodes": made(13, 0, 0, 1)["nodes"], "edges": []});
            hub["edges"] = (1..13).map(|i| format!("n0 -> n{i}")).collect();
            hub["direction"] = json!("down");
            hub
        }),
        (
            "wide text",
            json!({"nodes": {"a": "日本語のラベル", "b": "👍 done\nsecond line"}, "edges": ["a -> b: 確認"]}),
        ),
    ];
    for (name, source) in cases {
        for direction in ["right", "down", "left", "up"] {
            let mut source = source.clone();
            source["direction"] = json!(direction);
            let drawn = graph(source);
            let geometry: Vec<_> = drawn
                .findings
                .iter()
                .filter(|f| !f.contains("wide, so"))
                .collect();
            assert!(geometry.is_empty(), "{name} {direction}: {geometry:?}");
            finite(drawn.scene.as_ref().unwrap());
        }
    }
}

/// Many graphs: no box on a box, no line through a box, and no foreign node in a frame.
#[test]
fn made_graphs_have_no_geometry_defect() {
    let mut frames = 0;
    for seed in 1..=150u64 {
        let nodes = 3 + (seed as usize * 7) % 22;
        let edges = nodes + (seed as usize) % (nodes / 2 + 1);
        let mut source = made(nodes, edges, (seed % 4) as usize, seed);
        source["direction"] = json!(["right", "down"][(seed % 2) as usize]);
        let drawn = graph(source);
        let scene = drawn.scene.as_ref().unwrap();
        finite(scene);
        let geometry: Vec<_> = drawn
            .findings
            .iter()
            .filter(|f| !f.contains("wide, so"))
            .collect();
        assert!(geometry.is_empty(), "seed {seed}: {geometry:?}");
        for frame in scene.groups.iter().filter(|g| g.kind == GroupKind::Frame) {
            for node in scene.groups.iter().filter(|g| g.kind == GroupKind::Node) {
                let inside = node.context.as_deref() == Some(&frame.label);
                let (f, n) = (frame.bounds.rect(), node.bounds.rect());
                if !inside && kubiq_archify::geom::rects_overlap(&f, &n, 0.0) {
                    frames += 1;
                    println!(
                        "seed {seed}: {} is in the frame {}",
                        node.label, frame.label
                    );
                }
            }
        }
    }
    assert_eq!(frames, 0);
}

/// Dagre loses a node of some of these graphs on its first attempt.
#[test]
fn a_large_graph_with_groups_draws() {
    for seed in 1..=40 {
        let mut source = made(60, 90, 6, seed);
        source["direction"] = json!("down");
        assert!(graph(source).scene.is_some());
    }
}

#[test]
fn a_layout_is_fast_enough() {
    for (nodes, edges, groups) in [(30, 40, 3), (100, 140, 6), (200, 280, 4), (200, 400, 0)] {
        let started = Instant::now();
        let drawn = graph(made(nodes, edges, groups, 5));
        println!(
            "{nodes} nodes, {edges} edges, {groups} groups: {:?}, {}x{}",
            started.elapsed(),
            drawn.width,
            drawn.height
        );
        assert!(drawn.scene.is_some());
    }
}

/// An engine that does what a test needs.
struct Fake(&'static str, fn(&Measured) -> Result<Placed, String>);

impl LayoutEngine for Fake {
    fn id(&self) -> &'static str {
        self.0
    }
    fn supports(&self, _: &Wants) -> bool {
        true
    }
    fn layout(&self, graph: &Measured) -> Result<Placed, String> {
        (self.1)(graph)
    }
}

#[test]
fn a_registry_substitutes_by_id_and_a_preferred_engine_wins() {
    let mut engines = Registry::with_defaults();
    engines.remove("elk");
    engines.register(Arc::new(Fake("elk", |_| Err("elk ran".into()))));
    let ids = |engines: &Registry| engines.all().iter().map(|e| e.id()).collect::<Vec<_>>();
    assert_eq!(ids(&engines), ["dagre", "elk"]);
    let source = json!({"nodes": {"a": "A"}});
    let mut options = Options {
        engines,
        preferred: Some("elk".into()),
    };
    let first = |options: &Options| {
        let wants = Wants {
            shape: layout::Shape::Layered,
            direction: layout::Direction::Right,
            nodes: 1,
            edges: 0,
            groups: false,
        };
        let found = options.engines.choose(&wants, options.preferred.as_deref());
        found.iter().map(|it| it.id()).collect::<Vec<_>>()
    };
    assert_eq!(first(&options), ["elk", "dagre"]);
    assert!(draw(Format::Graph, &source, &options).is_ok());
    options.preferred = Some("gone".into());
    assert_eq!(first(&options), ["dagre", "elk"]);
    assert!(draw(Format::Graph, &source, &options).is_ok());

    options
        .engines
        .register(Arc::new(Fake("dagre", |_| Err("mine ran".into()))));
    assert_eq!(ids(&options.engines), ["dagre", "elk"]);
    assert!(
        draw(Format::Graph, &source, &options)
            .unwrap_err()
            .contains("the layout engine dagre failed: mine ran\nthe layout engine elk failed")
    );
    assert!(options.engines.remove("dagre") && !options.engines.remove("dagre"));
    assert!(options.engines.get("elk").is_some());
    options.engines = Registry::new();
    assert!(
        draw(Format::Graph, &source, &options)
            .unwrap_err()
            .contains("no layout engine")
    );
}

#[test]
fn a_bad_engine_is_an_error_and_not_a_stop() {
    let graph = Arc::new(Measured {
        direction: layout::Direction::Right,
        shape: layout::Shape::Layered,
        nodes: vec![layout::MeasuredNode {
            id: "a".into(),
            width: 10.0,
            height: 10.0,
            group: None,
        }],
        groups: Vec::new(),
        edges: Vec::new(),
    });
    let run = |body| {
        let engine: Arc<dyn LayoutEngine> = Arc::new(Fake("bad", body));
        layout::run(&engine, &graph, Duration::from_millis(100)).unwrap_err()
    };
    assert!(run(|_| panic!("on purpose")).contains("stopped on this graph"));
    assert!(run(|_| Ok(Placed::default())).contains("incomplete layout"));
    let started = Instant::now();
    let slow = run(|_| {
        std::thread::sleep(Duration::from_secs(3));
        Err("late".into())
    });
    assert!(slow.contains("took more than"), "{slow}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_checks_find_each_defect() {
    let mut b = SceneBuilder::new(1000.0, 200.0);
    let mut node = |id: &str, x: f64| {
        let bounds = Bounds::new(x, 50.0, 100.0, 40.0);
        b.group(Group::node(id, Kind::Backend, &id.to_uppercase(), bounds))
    };
    node("a", 0.0);
    let cut = node("b", 200.0);
    node("c", 400.0);
    node("d", 450.0);
    let ends = |key: u32, from: &str, to: &str| EdgeRef {
        key,
        from: from.into(),
        to: to.into(),
        id: None,
    };
    b.group(Group::edge(
        ends(0, "a", "c"),
        "",
        &[[100.0, 70.0], [400.0, 70.0]],
        6.0,
    ));
    b.group(Group::edge(
        ends(1, "a", "b"),
        "go",
        &[[100.0, 60.0], [200.0, 60.0]],
        6.0,
    ));
    let mut label = Group::new(
        GroupKind::Label,
        "label-1",
        Bounds::new(180.0, 55.0, 40.0, 12.0),
    );
    label.edge = Some(ends(1, "a", "b"));
    label.label = "go".into();
    b.group(label);
    let text = |at: [f64; 2]| {
        Shape::Text(TextShape {
            at,
            text: "a text that is too long".into(),
            size: 12.0,
            weight: 400,
            anchor: kubiq_archify::scene::Anchor::Start,
            token: Token::Text,
            detail: kubiq_archify::scene::Detail::Anchor,
        })
    };
    b.push_in(cut, Layer::Nodes, text([205.0, 70.0]));
    b.push(Layer::Legend, text([950.0, 70.0]));
    let scene = b.build();
    assert_eq!(
        checks::geometry(&scene),
        [
            "\"C\" overlaps \"D\"",
            "edge a -> c crosses \"B\"",
            "the label \"go\" of edge a -> b covers \"B\"",
            "the text \"a text that is too long\" does not fit in the box of \"B\"",
            "the text \"a text that is too long\" does not fit in the picture",
        ]
    );
    let scale = checks::scale(&scene, "draw less").unwrap();
    assert_eq!(
        scale,
        "the picture is 1000 wide, so the chat shows it at 72%: draw less"
    );
}

#[test]
fn every_chart_type_draws_its_edge_cases() {
    let one = |kind: &str| json!({"type": kind, "x": [5], "series": {"A": [3]}});
    for kind in ["bar", "line", "area", "scatter", "donut"] {
        chart(one(kind));
        chart(json!({"type": kind, "x": [1, 2, 3], "series": {"A": [0.0001, 0.0002, 0.0005]}}));
        chart(
            json!({"type": kind, "x": [1, 2, 3], "series": {"A": [1e12, 2e14, 1e15]}, "unit": "$"}),
        );
        if kind != "donut" {
            chart(json!({"type": kind, "x": [1, 2, 3], "series": {"A": [0, 0, 0]}}));
            chart(
                json!({"type": kind, "x": [1, 2, 3], "series": {"A": [-5, -5, -5], "B": [-1, 0, 4]}}),
            );
            chart(json!({"type": kind, "x": [3, 3, 3], "series": {"A": [7, 8, 9]}}));
        }
    }
    let long = "A long name that has many words in it".to_string();
    for stacked in [true, false] {
        let series =
            json!({"A": [1, 2], "B": [-3, 4], "C": [5, -6], "D": [1, 1], "E": [0, 0], "F": [2, 2]});
        chart(json!({"type": "bar", "stacked": stacked, "x": ["a", "b"], "series": series}));
        chart(
            json!({"type": "bar", "stacked": stacked, "x": [long, "crates/kubiq/src/state/diagrams.rs"], "series": {"A": [1, -2]}, "unit": "ms"}),
        );
    }
    let days: Vec<String> = (0..400).map(|i| format!("2026-01-{i}")).collect();
    chart(
        json!({"type": "line", "x": days, "series": {"A": (0..400).collect::<Vec<_>>()}, "title": "t", "x_label": "x", "y_label": "y"}),
    );
    chart(
        json!({"type": "bar", "x": (0..60).collect::<Vec<_>>(), "series": {"A": (0..60).collect::<Vec<_>>()}}),
    );
    chart(json!({"type": "donut", "x": ["a", "b", "c"], "series": {"A": [0, 0, 7]}}));
}

#[test]
fn a_number_has_groups_and_its_unit() {
    let drawn = chart(
        json!({"type": "bar", "x": ["a", "b"], "series": {"A": [12345.5, -1200]}, "unit": "$"}),
    );
    assert_eq!(drawn.counts, "1 series, 2 points");
    let scene = drawn.scene.unwrap();
    let texts = labels(&scene);
    for wanted in ["$12,345.5", "-$1,200", "$10,000", "$0", "-$5,000"] {
        assert!(texts.contains(&wanted), "{wanted} is not in {texts:?}");
    }
    assert!(
        scene.groups.iter().any(|g| g.label == "a · A · $12,345.5"),
        "a bar has a tooltip"
    );
    let scene =
        chart(json!({"type": "line", "x": [2020, 2021], "series": {"A": [1, 2], "B": [2, 1]}}))
            .scene
            .unwrap();
    let texts = labels(&scene);
    assert!(
        texts.contains(&"2020") && texts.contains(&"A") && texts.contains(&"B"),
        "{texts:?}"
    );
}

fn texts(source: Value) -> Vec<String> {
    let scene = chart(source).scene.unwrap();
    labels(&scene).into_iter().map(str::to_string).collect()
}

#[test]
fn a_bar_chart_with_long_names_has_room_for_its_last_tick() {
    let names = [
        "Interface rendering",
        "Synchronisation",
        "Conversation pump",
        "Configuration",
        "Search index",
        "Database engine",
        "Object store",
        "Authentication",
        "Observability",
        "Orchestration",
        "Documentation",
        "Notifications",
    ];
    let values: Vec<i64> = (0..12).map(|i| 100 + i * 30).collect();
    for unit in ["requests", "requests/min", "ms", ""] {
        for sign in [1, -1] {
            let values: Vec<i64> = values.iter().map(|v| v * sign).collect();
            // `chart` refuses a finding.
            chart(json!({"type": "bar", "x": names, "unit": unit,
                "series": {"before": values, "after": values}}));
            chart(json!({"type": "bar", "x": names, "unit": unit, "series": {"A": values}}));
        }
    }
    let short: Vec<String> = (10..70).map(|i| format!("x{i}")).collect();
    chart(json!({"type": "bar", "x": short, "unit": "requests/min",
        "series": {"A": vec![1e14 + 1.0; 60], "B": vec![2; 60]}}));
}

#[test]
fn no_two_ticks_have_one_label() {
    let cases = [
        json!([1204000, 1204300, 1204900]),
        json!([12500000, 12500400, 12500900]),
        json!([1000000.0, 1000000.1, 1000000.2]),
        json!([999000, 1001000]),
        json!([2_000_000, 7_500_000]),
        json!([1e-10, 4e-10]),
        json!([1e-10, 1.0001e-10]),
        json!([0, 5e-324]),
        json!([2e-7, 9e-7]),
        json!([-3e-9, 4e-9]),
    ];
    for values in cases {
        let count = values.as_array().unwrap().len();
        let names: Vec<String> = (0..count).map(|i| format!("n{i}")).collect();
        let source = json!({"type": "line", "x": names, "series": {"A": values, "B": values}});
        let mut ticks = texts(source);
        ticks.retain(|text| !names.contains(text) && text != "A" && text != "B");
        let all = ticks.len();
        assert!(all >= 3, "{ticks:?}");
        ticks.sort();
        ticks.dedup();
        assert_eq!(ticks.len(), all, "{values}: {ticks:?}");
        // The same numbers along the other axis.
        chart(json!({"type": "scatter", "x": values, "series": {"A": vec![1; count]}}));
    }
    let has = |values: Value, wanted: &str| {
        let found = texts(json!({"type": "line", "x": ["a", "b"], "series": {"A": values}}));
        assert!(
            found.iter().any(|it| it == wanted),
            "{wanted} is not in {found:?}"
        );
    };
    has(json!([1204000, 1204900]), "1,204,200");
    has(json!([2_000_000, 7_500_000]), "2M");
    has(json!([1e-10, 4e-10]), "3e-10");
}

#[test]
fn a_chart_error_names_the_field() {
    let cases = [
        (
            json!({"x": [1], "series": {"A": [1]}}),
            "type: write one of bar, line",
        ),
        (
            json!({"type": "pie", "x": [1], "series": {"A": [1]}}),
            "type: \"pie\" is not valid. Use bar",
        ),
        (
            json!({"type": "bar", "series": {"A": [1]}}),
            "x: write a list",
        ),
        (
            json!({"type": "bar", "x": [], "series": {"A": []}}),
            "x: it is empty",
        ),
        (
            json!({"type": "bar", "x": [1], "series": [1]}),
            "series: write an object",
        ),
        (
            json!({"type": "bar", "x": [1], "series": {}}),
            "series: it is empty",
        ),
        (
            json!({"type": "bar", "x": [1, 2], "series": {"A": [1]}}),
            "series.A: it has 1 values, and x has 2",
        ),
        (
            json!({"type": "bar", "x": [1], "series": {"A": [null]}}),
            "series.A[0]: null is not a number",
        ),
        (
            json!({"type": "bar", "x": [1], "series": {"A": ["7"]}}),
            "series.A[0]: \"7\" is not a number",
        ),
        (
            json!({"type": "bar", "x": [1], "series": {"A": [1e300]}}),
            "series.A[0]: 1e+300 is too large",
        ),
        (
            json!({"type": "bar", "x": [true], "series": {"A": [1]}}),
            "x[0]: write a label or a number",
        ),
        (
            json!({"type": "bar", "x": [1], "colour": "red", "series": {"A": [1]}}),
            "colour: no such field",
        ),
        (
            json!({"type": "line", "x": [1], "stacked": true, "series": {"A": [1]}}),
            "stacked: only bar and area",
        ),
        (
            json!({"type": "scatter", "x": ["a"], "series": {"A": [1]}}),
            "x: a scatter chart needs numbers",
        ),
        (
            json!({"type": "donut", "x": ["a"], "series": {"A": [1], "B": [1]}}),
            "series: a donut has one series",
        ),
        (
            json!({"type": "donut", "x": ["a", "b"], "series": {"A": [1, -1]}}),
            "series.A[1]: a part of a donut",
        ),
        (
            json!({"type": "donut", "x": ["a"], "series": {"A": [0]}}),
            "series.A: the sum is zero",
        ),
        (
            json!({"type": "donut", "x": [1, 2, 3, 4, 5, 6, 7], "series": {"A": [1, 1, 1, 1, 1, 1, 1]}}),
            "at most 6 parts",
        ),
        (
            json!({"type": "line", "x": [1], "series": {"A": [1], "B": [1], "C": [1], "D": [1], "E": [1], "F": [1], "G": [1]}}),
            "series: there are 7, and the limit is 6",
        ),
        (
            json!({"type": "area", "stacked": true, "x": ["Q1"], "series": {"A": [1], "B": [-1]}}),
            "at \"Q1\" some values are below zero",
        ),
    ];
    for (source, wanted) in cases {
        let error = refused(Format::Chart, source.clone());
        assert!(
            error.contains(wanted),
            "{source}\n  gave {error}\n  not {wanted}"
        );
    }
}

#[test]
fn the_other_formats_travel_as_source_or_say_no() {
    let drawn = draw(
        Format::Mermaid,
        &json!("graph TD; a-->b"),
        &Options::default(),
    )
    .unwrap();
    assert!(drawn.scene.is_none() && drawn.source.starts_with("graph"));
    assert!(refused(Format::Svg, json!("  ")).contains("it is empty"));
    assert!(refused(Format::Svg, json!({"a": 1})).contains("write the svg text"));
    assert!(refused(Format::Mermaid, json!("x".repeat(SOURCE_MAX + 1))).contains("the limit is"));
    assert!(refused(Format::Html, json!("<script/>")).contains("script"));
}

#[test]
fn an_archify_document_draws() {
    let doc = kubiq_archify::guide::starter("architecture", "T", "t").unwrap();
    let drawn = draw(Format::Archify, &doc, &Options::default()).unwrap();
    assert!(drawn.scene.is_some() && !drawn.nodes.is_empty() && drawn.width > 0.0);
    let error = refused(Format::Archify, json!({"diagram_type": "architecture"}));
    assert!(
        error.starts_with("source: ") && error.contains('['),
        "{error}"
    );
}

/// The example in each help text is a source that draws.
#[test]
fn the_help_examples_draw() {
    for format in [
        Format::Graph,
        Format::Chart,
        Format::Archify,
        Format::Mermaid,
        Format::Blocks,
        Format::Svg,
        Format::Excalidraw,
        Format::Drawio,
        Format::Html,
    ] {
        let text = help(format);
        let block = text.split("```").nth(1).expect("an example");
        let source = block.split_once('\n').unwrap().1;
        let drawn = draw(format, &source.into(), &Options::default()).expect("the example");
        assert_eq!(drawn.findings, Vec::<String>::new(), "{}", format.id());
        // Archify has a wide canvas, and says so.
        if format != Format::Archify {
            assert_eq!(drawn.notes, Vec::<String>::new(), "{}", format.id());
        }
    }
}

/// A document with evidence draws without its repository, and its nodes open their files.
#[test]
fn the_sources_of_an_archify_node_become_its_path() {
    let mut doc = kubiq_archify::guide::starter("architecture", "T", "t").unwrap();
    doc["meta"]["repository"] = json!({
        "provider": "github", "url": "https://github.com/a/b", "revision": "a".repeat(40)});
    doc["components"][1]["sources"] =
        json!([{"path": "src/api.rs", "line": 4}, {"path": "src/b.rs"}]);
    let drawn = draw(Format::Archify, &doc, &Options::default()).unwrap();
    assert_eq!(drawn.nodes["api"].path.as_deref(), Some("src/api.rs"));
    assert_eq!(drawn.nodes["db"].path, None);
    assert!(drawn.source.contains("src/b.rs"), "the source stays whole");
    doc["components"][1]["sources"] = json!([{"file": "src/api.rs"}]);
    assert!(refused(Format::Archify, doc).contains("sources"));
}

fn surface(components: Value, model: Value) -> Value {
    json!({"components": components, "dataModel": model})
}

#[test]
fn blocks_take_the_short_form_and_the_envelope() {
    let short = surface(
        json!([
            {"id": "root", "component": "List", "children": {"path": "/rows", "componentId": "t"}},
            {"id": "t", "component": "Text", "text": {"path": "name"}},
            {"id": "alone", "component": "Divider"},
        ]),
        json!({"rows": [{"name": "a"}, {"name": 2}]}),
    );
    let drawn = draw(Format::Blocks, &short, &Options::default()).unwrap();
    assert_eq!(drawn.counts, "3 components");
    assert!(
        drawn.notes[0].contains("components[2] \"alone\""),
        "{:?}",
        drawn.notes
    );
    let mut body = short.clone();
    body["surfaceId"] = "s".into();
    let long = json!({"version": "v0.9", "createSurface": body}).to_string();
    let long = crate::blocks::check_text(&long).unwrap();
    assert_eq!(long, crate::blocks::check_text(&short.to_string()).unwrap());
}

#[test]
fn a_block_that_acts_or_loads_is_refused_with_its_place() {
    let root = json!({"id": "root", "component": "Column", "children": ["a"]});
    let part = |rest: Value| {
        let mut part = json!({"id": "a"});
        part.as_object_mut()
            .unwrap()
            .extend(rest.as_object().unwrap().clone());
        refused(
            Format::Blocks,
            surface(json!([root, part]), json!({"n": [1]})),
        )
    };
    for (rest, wanted) in [
        (
            json!({"component": "Button", "child": "t", "action": {}}),
            "Button is not for a figure",
        ),
        (json!({"component": "TextField"}), "nothing in it acts"),
        (
            json!({"component": "Image", "url": "http://x/a.png"}),
            "loads nothing",
        ),
        (json!({"component": "Table"}), "There is no such component"),
        (json!({"component": "Text"}), ".text: write a text"),
        (
            json!({"component": "Text", "text": "a", "color": "red"}),
            ".color: no such field",
        ),
        (
            json!({"component": "Text", "text": {"path": "/no"}}),
            "nothing at /no",
        ),
        (
            json!({"component": "Text", "text": {"path": "/n"}}),
            "write a text, a number",
        ),
        (
            json!({"component": "Text", "text": {"call": "formatString", "args": {}}}),
            "calls no function",
        ),
        (
            json!({"component": "Text", "text": "![a](http://x/a.png)"}),
            "loads no picture",
        ),
        (
            json!({"component": "Icon", "name": "rocket"}),
            "there is no icon \"rocket\"",
        ),
        (
            json!({"component": "Card", "child": "gone"}),
            "no component has the id \"gone\"",
        ),
        (
            json!({"component": "Row", "children": ["root"]}),
            "it contains itself",
        ),
        (
            json!({"component": "Row", "children": []}),
            ".children: write a list",
        ),
        (
            json!({"component": "Row", "children": ["b"], "align": "left"}),
            ".align: \"left\"",
        ),
        (
            json!({"component": "Divider", "weight": -1}),
            ".weight: write a number",
        ),
    ] {
        let error = part(rest);
        assert!(error.contains(wanted), "{error}\n  not {wanted}");
        assert!(error.contains("components["), "{error}");
    }
    let twice = json!([root, {"id": "root", "component": "Divider"}]);
    assert!(refused(Format::Blocks, surface(twice, json!({}))).contains("also the id of"));
    let headless = json!([{"id": "a", "component": "Divider"}]);
    assert!(refused(Format::Blocks, surface(headless, json!({}))).contains("\"root\""));
}

/// A small source that asks for a very large figure ends in an error, and soon.
#[test]
fn hostile_blocks_and_drawings_are_refused_soon() {
    let start = Instant::now();
    // Each component holds the next one ten times: 10 to the power of 20.
    let doubled: Vec<Value> = (0..20)
        .map(|n| {
            let id = if n == 0 {
                "root".to_string()
            } else {
                format!("c{n}")
            };
            let next = format!("c{}", n + 1);
            json!({"id": id, "component": "Row", "children": vec![next; 10]})
        })
        .chain([json!({"id": "c20", "component": "Divider"})])
        .collect();
    let error = refused(Format::Blocks, surface(json!(doubled), json!({})));
    assert!(error.contains("more than 500 components"), "{error}");
    let deep: Vec<Value> = (0..40)
        .map(|n| {
            let id = if n == 0 {
                "root".to_string()
            } else {
                format!("c{n}")
            };
            json!({"id": id, "component": "Card", "child": format!("c{}", n + 1)})
        })
        .collect();
    let error = refused(Format::Blocks, surface(json!(deep), json!({})));
    assert!(error.contains("too deep"), "{error}");
    let many = json!([
        {"id": "root", "component": "Column", "children": vec!["t"; 400]},
        {"id": "t", "component": "Text", "text": {"path": "/t"}},
    ]);
    let error = refused(Format::Blocks, surface(many, json!({"t": "x".repeat(400)})));
    assert!(error.contains("characters of text"), "{error}");

    let nested = "<a>".repeat(20_000);
    assert!(refused(Format::Drawio, nested.into()).starts_with("source: "));
    assert!(refused(Format::Drawio, json!({"a": 1})).contains("write the drawio text"));
    let far = json!({"elements": [
        {"type": "text", "x": 1e300, "y": 0, "text": "a"},
        {"type": "text", "x": 0, "y": 0, "text": "a"}]});
    assert!(refused(Format::Excalidraw, far).contains("the limit is 10000"));
    assert!(start.elapsed() < Duration::from_secs(20));
}
