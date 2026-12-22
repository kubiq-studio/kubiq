//! From a source to a drawn figure.

use std::borrow::Cow;

use kubiq_archify::compile;
use kubiq_archify::scene::{Bounds, Cmd, GroupKind, Hit, Scene, Shape};
use kubiq_draw::bounded::{self, Bounded};
use serde_json::{Map, Value};

use crate::graph::Graph;
use crate::layout::{LAYOUT_TIMEOUT, Registry, Shape as Arrangement};
use crate::limit::{Stopped, within};
use crate::model::{CHAT_WIDTH, Drawn, Format, NodeMeta, SOURCE_MAX};
use crate::words::cut;
use crate::{blocks, chart, checks, graph_scene, html, json};

/// How the host draws.
#[derive(Clone, Debug)]
pub struct Options {
    pub engines: Registry,
    /// The layout engine that the settings name. The first one that supports the request is the
    /// default.
    pub preferred: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            engines: Registry::with_defaults(),
            preferred: None,
        }
    }
}

/// Draw one source. An error names the field that is wrong and says what is valid.
///
/// `graph`, `chart`, `archify`, `blocks` and `excalidraw` take a JSON object, or a string that holds
/// one. The other formats take a string. A format with no scene is drawn by the interface, and
/// `blocks`, `excalidraw` and `drawio` are read here all the same, for their errors.
pub fn draw(format: Format, source: &Value, options: &Options) -> Result<Drawn, String> {
    // The text as the agent wrote it. An object gets lines, because a user can save it to a file.
    let text = match source {
        Value::String(text) => text.clone(),
        Value::Object(_) => serde_json::to_string_pretty(source).unwrap_or_default(),
        _ => return Err(format!("source: write the {} source", format.id())),
    };
    let size = match source {
        Value::String(text) => text.len(),
        other => other.to_string().len(),
    };
    if size > SOURCE_MAX {
        return Err(format!(
            "source: it has {size} bytes, and the limit is {SOURCE_MAX}. Draw a smaller part"
        ));
    }
    let mut drawn = match format {
        Format::Graph => {
            let graph = Graph::parse(fields(source)?.as_ref(), &options.engines.shapes())?;
            graph_scene::draw(&graph, text, options)
        }
        Format::Chart => chart::draw(fields(source)?.as_ref(), text),
        Format::Archify => archify(text),
        Format::Blocks => {
            let blocks = blocks::check(fields(source)?.as_ref())?;
            let mut drawn = Drawn::source_only(format, text);
            drawn.counts = counted(blocks.drawn, "component");
            drawn.notes = blocks.notes;
            Ok(drawn)
        }
        Format::Excalidraw => drawing(format, text, bounded::excalidraw),
        Format::Drawio if source.is_string() => drawing(format, text, bounded::drawio),
        Format::Drawio => Err("source: write the drawio text, which is XML".into()),
        Format::Mermaid | Format::Svg | Format::Html => {
            if !source.is_string() {
                return Err(format!("source: write the {} text", format.id()));
            }
            if text.trim().is_empty() {
                return Err("source: it is empty".into());
            }
            if format == Format::Html {
                html::check(&text)?;
            }
            Ok(Drawn::source_only(format, text))
        }
    }?;
    if let Some(scene) = &mut drawn.scene {
        round(scene);
    }
    Ok(drawn)
}

/// Two decimal places for every coordinate. The message gets shorter, and JSON gives back the same
/// number.
fn round(scene: &mut Scene) {
    let one = |v: &mut f64| *v = (*v * 100.0).round() / 100.0;
    let point = |p: &mut [f64; 2]| p.iter_mut().for_each(one);
    let bounds = |b: &mut Bounds| {
        [&mut b.x, &mut b.y, &mut b.width, &mut b.height]
            .into_iter()
            .for_each(one);
    };
    for item in &mut scene.items {
        match &mut item.shape {
            Shape::Rect(rect) => bounds(&mut rect.rect),
            Shape::Polyline(line) => line.points.iter_mut().for_each(point),
            Shape::Text(text) => {
                point(&mut text.at);
                one(&mut text.size);
            }
            Shape::Path(path) => {
                path.transform[4..].iter_mut().for_each(one);
                for cmd in &mut path.cmds {
                    match cmd {
                        Cmd::M(p) | Cmd::L(p) => point(p),
                        Cmd::Q(a, b) => [a, b].into_iter().for_each(point),
                        Cmd::C(a, b, c) => [a, b, c].into_iter().for_each(point),
                        Cmd::Z => {}
                    }
                }
            }
        }
    }
    for group in &mut scene.groups {
        bounds(&mut group.bounds);
        if let Hit::Polyline { points, .. } = &mut group.hit {
            points.iter_mut().for_each(point);
        }
    }
}

/// The object of a source. Models also send the object as a string.
fn fields(source: &Value) -> Result<Cow<'_, Map<String, Value>>, String> {
    match source {
        Value::Object(map) => Ok(Cow::Borrowed(map)),
        Value::String(text) => match json::object(text)? {
            Value::Object(map) => Ok(Cow::Owned(map)),
            _ => Err("source: write a JSON object".into()),
        },
        _ => Err("source: write a JSON object".into()),
    }
}

/// The largest row, column or stage of an Archify document.
const CELL_MAX: f64 = 100.0;
/// The largest cell of its grid, and the largest gap.
const PITCH_MAX: f64 = 2_000.0;
/// The largest other number: a position, a size or a distance.
const UNITS_MAX: f64 = 10_000.0;
/// How much of one Archify message an answer repeats.
const LINE_MAX: usize = 400;

/// Refuse a number that makes a very large picture. The routes and the ground try each step of a
/// distance, so such a number uses all the memory. An abort for memory stops the whole process.
fn in_bounds(value: &Value, at: &str, key: &str) -> Result<(), String> {
    match value {
        Value::Number(number) => {
            let most = match key {
                "row" | "col" | "cols" | "stage" | "fromCol" | "toCol" => CELL_MAX,
                "cellW" | "cellH" | "gapX" | "gapY" => PITCH_MAX,
                // The lines of a source file. They are not in the picture.
                "line" | "end_line" => f64::MAX,
                _ => UNITS_MAX,
            };
            match number.as_f64() {
                Some(number) if number.abs() <= most => Ok(()),
                _ => Err(format!("{at}: {number} is too large. The limit is {most}")),
            }
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(index, item)| in_bounds(item, &format!("{at}[{index}]"), key)),
        Value::Object(map) => map
            .iter()
            .try_for_each(|(key, item)| in_bounds(item, &json::path(at, &cut(key, 80)), key)),
        _ => Ok(()),
    }
}

/// A drawing with positions of its own. The interface paints it from the source, so what comes from
/// here is its size and what is wrong with it.
fn drawing(
    format: Format,
    text: String,
    read: fn(&str) -> Result<Bounded, String>,
) -> Result<Drawn, String> {
    let source = text.clone();
    let done = within(format.id(), LAYOUT_TIMEOUT, move || read(&source));
    let done = done.map_err(|_| "source: the reader stopped on this drawing")?;
    let done = done.map_err(|error| format!("source: {error}"))?;
    let mut drawn = Drawn::source_only(format, text);
    drawn.width = f64::from(done.drawing.bounds.width()).ceil();
    drawn.height = f64::from(done.drawing.bounds.height()).ceil();
    drawn.counts = format!(
        "{}, {}",
        counted(done.shapes, "shape"),
        counted(done.lines, "line")
    );
    drawn.findings = done.findings;
    drawn.notes = done.notes;
    if drawn.width > CHAT_WIDTH {
        drawn.notes.push(format!(
            "the picture is {} wide, so the chat shows it at {:.0}%",
            drawn.width,
            100.0 * CHAT_WIDTH / drawn.width
        ));
    }
    Ok(drawn)
}

/// Take the evidence out of an Archify document: the files that its nodes name, and the repository.
/// Archify draws a document with evidence only after it reads the repository. A figure needs the
/// first file of a node alone, for *Open*. The answer has that file for each node.
fn take_sources(document: &mut Value) -> Vec<(String, String)> {
    let mut files = Vec::new();
    if let Some(meta) = document.get_mut("meta").and_then(Value::as_object_mut) {
        meta.shift_remove("repository");
    }
    for list in ["components", "nodes", "participants", "states"] {
        let nodes = document.get_mut(list).and_then(Value::as_array_mut);
        for node in nodes.into_iter().flatten().filter_map(Value::as_object_mut) {
            let named = |source: &Value| Some(source.get("path")?.as_str()?.to_string());
            // Archify says what is wrong with another shape.
            let Some(paths) = node
                .get("sources")
                .and_then(Value::as_array)
                .and_then(|all| all.iter().map(named).collect::<Option<Vec<String>>>())
            else {
                continue;
            };
            node.shift_remove("sources");
            let id = node.get("id").and_then(Value::as_str);
            if let (Some(id), Some(path)) = (id, paths.into_iter().next()) {
                files.push((id.to_string(), path));
            }
        }
    }
    files
}

/// An Archify document. That engine has its own checks, and its receipt is the error.
fn archify(text: String) -> Result<Drawn, String> {
    let mut input = text.clone();
    let mut files = Vec::new();
    // Archify reports a text that is not JSON.
    if let Ok(mut source) = serde_json::from_str::<Value>(&text) {
        in_bounds(&source, "", "")?;
        let repository = source.pointer("/meta/repository").is_some();
        files = take_sources(&mut source);
        if repository || !files.is_empty() {
            input = source.to_string();
        }
    }
    let work = move || {
        let opts = compile::Opts {
            input: "source",
            ..compile::Opts::default()
        };
        compile::compile(&input, &opts)
    };
    let done = within("archify", LAYOUT_TIMEOUT, work).map_err(|stopped| match stopped {
        Stopped::Late => format!(
            "source: Archify took more than {} seconds. Draw a smaller part",
            LAYOUT_TIMEOUT.as_secs()
        ),
        Stopped::Panicked => "source: Archify stopped on this document".into(),
        Stopped::NotStarted(error) => format!("source: Archify did not start: {error}"),
    })?;
    if !done.ok() {
        let lines: Vec<String> = done
            .diagnostics()
            .iter()
            .take(8)
            .map(|d| cut(&d.line(), LINE_MAX))
            .collect();
        let reason = cut(done.receipt.error.as_deref().unwrap_or_default(), LINE_MAX);
        return Err(format!("source: {reason}\n{}", lines.join("\n")));
    }
    let scene = done.layout.ok_or("source: Archify made no picture")?;
    let scene = scene.scene().clone();
    let mut drawn = Drawn::source_only(Format::Archify, text);
    let mut edges = 0;
    for group in &scene.groups {
        match (group.kind, &group.node_id) {
            (GroupKind::Node, Some(id)) => {
                let file = files.iter().find(|(node, _)| node == id);
                let meta = NodeMeta {
                    label: group.label.clone(),
                    path: file.map(|(_, path)| path.clone()),
                    ..NodeMeta::default()
                };
                drawn.nodes.insert(id.clone(), meta);
            }
            (GroupKind::Edge, _) => edges += 1,
            _ => {}
        }
    }
    drawn.counts = format!(
        "{}, {}",
        counted(drawn.nodes.len(), "node"),
        counted(edges, "edge")
    );
    [drawn.width, drawn.height] = scene.view_box;
    // An Archify document has a wide canvas of its own, so a small scale is only a remark.
    let warnings = done.warnings.iter().take(4);
    drawn.notes = warnings.map(|d| cut(&d.line(), LINE_MAX)).collect();
    drawn.notes.extend(checks::scale(
        &scene,
        "the reader can open the large dialog",
    ));
    drawn.scene = Some(scene);
    Ok(drawn)
}

/// The grammar of a format, one example and its drawing rules, for the engines of the base.
pub fn help(format: Format) -> String {
    help_with(format, &Registry::with_defaults())
}

/// [`help`] for the engines of one host.
pub fn help_with(format: Format, engines: &Registry) -> String {
    match format {
        Format::Graph => graph_help(&engines.shapes()),
        Format::Chart => include_str!("help/chart.md").into(),
        Format::Mermaid => include_str!("help/mermaid.md").into(),
        Format::Svg => include_str!("help/svg.md").into(),
        Format::Archify => include_str!("help/archify.md").into(),
        Format::Blocks => include_str!("help/blocks.md").into(),
        Format::Excalidraw => include_str!("help/excalidraw.md").into(),
        Format::Drawio => include_str!("help/drawio.md").into(),
        Format::Html => include_str!("help/html.md").into(),
    }
}

fn counted(count: usize, noun: &str) -> String {
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{end}")
}

/// The help of a graph names only the shapes that an engine can place.
fn graph_help(shapes: &[Arrangement]) -> String {
    let ids: Vec<&str> = shapes.iter().map(|shape| shape.id()).collect();
    let rule = match shapes.iter().any(|shape| *shape != Arrangement::Layered) {
        true => ". A tree and a radial graph have no groups, and one way between two nodes",
        false => "",
    };
    include_str!("help/graph.md").replace("{shapes}", &format!("{}{rule}", ids.join(", ")))
}
