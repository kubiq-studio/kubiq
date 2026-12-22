//! A drawing from a source that nobody has looked at, such as the figure of an agent.
//!
//! The converters read every file a person opens, so they forgive much. Here the rules are strict.
//! An error names the place in the source. Each quantity that costs time or memory has a limit. An
//! embedded image is never decoded, and nothing is loaded from a file or an address.
//!
//! The host reads a source to tell the agent what is wrong. The window reads it again before it
//! draws, because the source can come from another host.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::drawio;
use crate::excalidraw::{self, ElementKind, Scene};
use crate::model::{
    Bounds, Drawing, Geometry, Point, Rect, Shape, StrokeStyle, TextAlign, TextBox,
};

/// The most shapes of one drawing.
pub const SHAPES_MAX: usize = 1000;
/// The most points of all its lines.
pub const POINTS_MAX: usize = 20_000;
/// The longest side, in units. A larger one is a point that went wrong, and no text can be read.
pub const SIDE_MAX: f32 = 10_000.0;
/// The most characters of all its texts.
pub const TEXT_MAX: usize = 20_000;
/// The most units of dashed line in all. Each dash is a piece that the painter makes.
const DASHED_MAX: f32 = 500_000.0;
/// The most bytes a compressed draw.io page can expand to.
const INFLATED_MAX: u64 = 512 * 1024;
/// The room around the shapes.
const PAD: f32 = 12.0;
/// The width of a character, as a part of the font size. An estimate for a proportional face.
const ADVANCE: f32 = 0.55;
/// The height of a line, as a part of the font size. The painter uses the same.
const LEADING: f32 = 1.25;
/// The most remarks of one kind.
const REMARKS_MAX: usize = 6;

/// A drawing that is safe to paint, and what to say about it.
#[derive(Clone, Debug)]
pub struct Bounded {
    /// Its bounds hold every shape, every line and every text.
    pub drawing: Drawing,
    /// How many shapes and how many lines.
    pub shapes: usize,
    pub lines: usize,
    /// Defects that the reader sees.
    pub findings: Vec<String>,
    /// What the source holds and the picture does not.
    pub notes: Vec<String>,
}

/// An Excalidraw document.
pub fn excalidraw(source: &str) -> Result<Bounded, String> {
    let value = excalidraw::document(source.as_bytes()).map_err(|error| error.to_string())?;
    let elements = value
        .get("elements")
        .and_then(Value::as_array)
        .ok_or("elements: write a list of elements")?;
    if elements.is_empty() {
        return Err("elements: the list is empty".into());
    }
    if elements.len() > SHAPES_MAX {
        return Err(format!(
            "elements: there are {}, and the limit is {SHAPES_MAX}",
            elements.len()
        ));
    }
    let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
    let mut notes = Vec::new();
    for (index, raw) in elements.iter().enumerate() {
        let at = format!("elements[{index}]");
        if let Some(kind) = element(raw, &at)? {
            *unknown.entry(kind).or_default() += 1;
        }
        if raw.get("label").is_some_and(|label| !label.is_null()) {
            notes.push(format!(
                "{at}.label is not drawn: write a text element, with its containerId"
            ));
        }
    }
    let more = unknown.len().saturating_sub(REMARKS_MAX);
    let unknown = unknown.iter().take(REMARKS_MAX);
    notes.extend(unknown.map(|(kind, count)| format!("{count} of type {kind} are not drawn")));
    if more > 0 {
        notes.push(format!("{more} more types are not drawn"));
    }

    let scene = Scene::from_json(&value);
    let findings = labels_outside(&scene);
    finish(scene.to_drawing(), findings, notes)
}

/// Check one element. The answer is its type where nothing draws it.
fn element(raw: &Value, at: &str) -> Result<Option<String>, String> {
    if !raw.is_object() {
        return Err(format!("{at}: write an object"));
    }
    let kind = raw
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{at}.type: write the type of the element"))?;
    let number = |key: &str| match raw.get(key).and_then(Value::as_f64) {
        Some(_) => Ok(()),
        None => Err(format!("{at}.{key}: write a number")),
    };
    let needs: &[&str] = match kind {
        "rectangle" | "ellipse" | "diamond" | "frame" | "magicframe" | "image" => {
            &["x", "y", "width", "height"]
        }
        "text" | "line" | "arrow" | "freedraw" => &["x", "y"],
        other => return Ok(Some(cut(other))),
    };
    needs.iter().try_for_each(|key| number(key))?;
    if kind == "text" && !raw.get("text").is_some_and(Value::is_string) {
        return Err(format!("{at}.text: write the text"));
    }
    if kind == "image" && !raw.get("fileId").is_some_and(Value::is_string) {
        return Err(format!("{at}.fileId: write the id of the file"));
    }
    if matches!(kind, "line" | "arrow" | "freedraw") {
        let points = raw.get("points").and_then(Value::as_array);
        let pair = |point: &Value| {
            let point = point.as_array();
            point.is_some_and(|it| it.len() >= 2 && it.iter().take(2).all(Value::is_number))
        };
        if !points.is_some_and(|points| points.len() >= 2 && points.iter().all(pair)) {
            return Err(format!(
                "{at}.points: write two points or more, each as [dx, dy] from x and y"
            ));
        }
    }
    Ok(None)
}

/// The bound texts that are wider than their shape.
fn labels_outside(scene: &Scene) -> Vec<String> {
    let by_id: HashMap<&str, _> = scene
        .elements
        .iter()
        .map(|element| (element.id.as_str(), element))
        .collect();
    let mut found = Vec::new();
    for element in &scene.elements {
        let (
            Some(holder),
            ElementKind::Text {
                text, font_size, ..
            },
        ) = (&element.binding.container_id, &element.kind)
        else {
            continue;
        };
        let Some(holder) = by_id.get(holder.as_str()) else {
            continue;
        };
        let boxed = matches!(
            holder.kind,
            ElementKind::Rectangle { .. } | ElementKind::Ellipse | ElementKind::Diamond
        );
        if boxed && text_size(text, *font_size).0 > holder.width.abs() {
            found.push(wide(text));
        }
    }
    found
}

/// The first page of a draw.io document.
pub fn drawio(source: &str) -> Result<Bounded, String> {
    let (drawing, dropped) =
        drawio::read_page(source.as_bytes(), 0, INFLATED_MAX).map_err(|error| error.to_string())?;
    if drawing.is_empty() {
        return Err("the diagram is empty: write mxCell elements under <root>".into());
    }
    let mut findings: Vec<String> = dropped
        .iter()
        .take(REMARKS_MAX)
        .map(|id| {
            format!(
                "the edge \"{}\" is not drawn: its source or its target names no shape",
                cut(id)
            )
        })
        .collect();
    let mut notes = Vec::new();
    for shape in drawing.shapes() {
        let boxed = !matches!(shape.geometry, Geometry::Text | Geometry::Connector(_));
        if let Some(text) = &shape.text
            && boxed
            && text_size(&text.text, text.font_size).0 > shape.frame.w.abs()
        {
            findings.push(wide(&text.text));
        }
        if shape.geometry == Geometry::Placeholder {
            notes.push(format!(
                "the shape \"{}\" has a style that this build does not know, so it is a dashed box",
                cut(&shape.id)
            ));
        }
    }
    let pages = drawio::pages(source.as_bytes()).map_or(1, |pages| pages.len());
    if pages > 1 {
        notes.push(format!(
            "the file has {pages} pages, and the figure shows the first"
        ));
    }
    finish(drawing, findings, notes)
}

/// The limits that hold for every format, and the bounds that hold everything.
fn finish(
    mut drawing: Drawing,
    mut findings: Vec<String>,
    mut notes: Vec<String>,
) -> Result<Bounded, String> {
    drawing.images.clear();
    let (mut lines, mut points, mut text, mut dashed) = (0, 0, 0, 0.0);
    let mut images = 0;
    let shapes = drawing.shapes();
    if shapes.is_empty() {
        return Err("the drawing has no shape that this build draws".into());
    }
    if shapes.len() > SHAPES_MAX {
        return Err(format!(
            "the drawing has {} shapes, and the limit is {SHAPES_MAX}",
            shapes.len()
        ));
    }
    let mut extents = Vec::with_capacity(shapes.len());
    for shape in &shapes {
        let path = path_of(shape);
        points += path.len();
        lines += usize::from(!path.is_empty());
        images += usize::from(matches!(shape.geometry, Geometry::Image { .. }));
        text += shape.text.as_ref().map_or(0, |it| it.text.chars().count());
        if shape.style.stroke_style != StrokeStyle::Solid {
            dashed += match path.is_empty() {
                true => 2.0 * (shape.frame.w.abs() + shape.frame.h.abs()),
                false => path
                    .windows(2)
                    .map(|it| (it[1].x - it[0].x).hypot(it[1].y - it[0].y))
                    .sum(),
            };
        }
        extents.push(extent(shape, path));
    }
    let bounds = Bounds::of(extents.iter().copied());
    if bounds.width().max(bounds.height()) > SIDE_MAX {
        return Err(format!(
            "the drawing is {:.0} by {:.0}, and the limit is {SIDE_MAX:.0}: the shape \"{}\" is \
             too large, or too far from the others",
            bounds.width(),
            bounds.height(),
            cut(&shapes[farthest(&extents)].id)
        ));
    }
    for (count, limit, what) in [
        (points, POINTS_MAX, "points"),
        (text, TEXT_MAX, "characters of text"),
        (dashed as usize, DASHED_MAX as usize, "units of dashed line"),
    ] {
        if count > limit {
            return Err(format!(
                "the drawing has {count} {what}, and the limit is {limit}"
            ));
        }
    }
    if images > 0 {
        notes.push(format!(
            "{images} embedded images are not drawn: a box shows each place"
        ));
    }
    let counted = shapes.len();
    drawing.bounds = Bounds {
        min_x: bounds.min_x - PAD,
        min_y: bounds.min_y - PAD,
        max_x: bounds.max_x + PAD,
        max_y: bounds.max_y + PAD,
    };
    for list in [&mut findings, &mut notes] {
        let more = list.len().saturating_sub(REMARKS_MAX);
        if more > 0 {
            list.truncate(REMARKS_MAX);
            list.push(format!("and {more} more"));
        }
    }
    Ok(Bounded {
        drawing,
        shapes: counted - lines,
        lines,
        findings,
        notes,
    })
}

/// The points of a line. A shape with an outline of its own has none.
fn path_of(shape: &Shape) -> &[Point] {
    match &shape.geometry {
        Geometry::Polyline { points, .. } | Geometry::Freehand { points } => points,
        Geometry::Connector(connector) => &connector.points,
        _ => &[],
    }
}

/// The box that holds all of a shape: its outline as it is turned, and its text.
fn extent(shape: &Shape, path: &[Point]) -> Rect {
    let f = shape.frame;
    let corners = [
        Point::new(f.x, f.y),
        Point::new(f.x + f.w, f.y),
        Point::new(f.x + f.w, f.y + f.h),
        Point::new(f.x, f.y + f.h),
    ];
    let outline = if path.is_empty() { &corners } else { path };
    let (centre, (sin, cos)) = (f.centre(), shape.rotation.sin_cos());
    let half = shape.style.stroke_width.clamp(0.0, SIDE_MAX) / 2.0;
    let turned = outline.iter().map(|p| {
        let (dx, dy) = (p.x - centre.x, p.y - centre.y);
        let (x, y) = (
            centre.x + dx * cos - dy * sin,
            centre.y + dx * sin + dy * cos,
        );
        Rect::new(x - half, y - half, 2.0 * half, 2.0 * half)
    });
    let all = Bounds::of(turned.chain(shape.text.as_ref().map(text_extent)));
    Rect::new(all.min_x, all.min_y, all.width(), all.height())
}

/// Where a text is painted. The painter never wraps, so a long line goes past its box.
fn text_extent(text: &TextBox) -> Rect {
    let (width, height) = text_size(&text.text, text.font_size);
    let r = text.rect;
    let (w, h) = (width.max(r.w.abs()), height.max(r.h.abs()));
    let left = r.x.min(r.x + r.w);
    let x = match text.align {
        TextAlign::Left => left,
        TextAlign::Center => left - (w - r.w.abs()) / 2.0,
        TextAlign::Right => left - (w - r.w.abs()),
    };
    let top = r.y.min(r.y + r.h);
    let y = match text.valign {
        crate::VAlign::Top => top,
        crate::VAlign::Middle => top - (h - r.h.abs()) / 2.0,
        crate::VAlign::Bottom => top - (h - r.h.abs()),
    };
    Rect::new(x, y, w, h)
}

/// The estimated size of a text.
fn text_size(text: &str, size: f32) -> (f32, f32) {
    let widest = text.lines().map(|line| line.chars().count()).max();
    (
        widest.unwrap_or(0) as f32 * size * ADVANCE,
        text.lines().count().max(1) as f32 * size * LEADING,
    )
}

/// The box that reaches farthest from the middle one.
fn farthest(extents: &[Rect]) -> usize {
    let middle = |of: fn(Point) -> f32| {
        let mut all: Vec<f32> = extents.iter().map(|it| of(it.centre())).collect();
        all.sort_by(f32::total_cmp);
        all[all.len() / 2]
    };
    let (x, y) = (middle(|p| p.x), middle(|p| p.y));
    let reach = |r: &Rect| {
        let sides = [r.x - x, r.x + r.w - x, r.y - y, r.y + r.h - y];
        sides.iter().fold(0.0f32, |most, it| most.max(it.abs()))
    };
    (0..extents.len())
        .max_by(|a, b| reach(&extents[*a]).total_cmp(&reach(&extents[*b])))
        .unwrap_or(0)
}

fn wide(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "the text \"{}\" is wider than its shape: break the line, or make the shape wider",
        cut(&line)
    )
}

/// The part of a name that a message repeats.
fn cut(text: &str) -> String {
    match text.char_indices().nth(60) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text.to_string(),
    }
}
