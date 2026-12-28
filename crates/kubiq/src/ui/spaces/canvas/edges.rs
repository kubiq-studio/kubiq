//! The lines of a canvas: the edges, their arrows, their labels and the marks that travel on them.

use std::collections::BTreeMap;

use crate::theme::{self, Family, Role};
use crate::ui::kit::mono;
use gpui::{
    AnyElement, Bounds, IntoElement, ParentElement, PathBuilder, Pixels, Point, Rgba, Styled,
    Window, canvas, div, fill, point, px, size,
};
use kubiq_spaces::canvas::{Arrow, Dash, Doc, Edge, Tone, View};
use kubiq_spaces::canvas_layout::{self as geo, Boxes, Path, Pt, Rect, Scene};
use kubiq_spaces::limits::{EDGES_IN_DETAIL, EDGES_MOVING, LABELS_APART, NODES_IN_DETAIL};

use super::Picture;
use crate::ui::spaces::tone;

/// The distance between two travelling marks, and how far one goes in a second, in canvas units.
const MARK_GAP: f32 = 54.0;
const MARK_SPEED: f32 = 46.0;

/// A line longer than this, in pixels, is drawn only where it is in view.
const LONG: f32 = 8000.0;

struct Line {
    /// The runs of the line that are drawn. A line of a usual length is one.
    runs: Vec<Vec<Pt>>,
    colour: Rgba,
    width: f32,
    dash: Dash,
    /// An arrow at the end of the last run, and one at the start of the first.
    arrows: (bool, bool),
    marks: Vec<Pt>,
    ink: Rgba,
}

/// The runs of a line and its arrows. A very long one is cut to what is in view, because a dash is a
/// shape of its own. A cut starts where a dash does.
fn runs(
    path: &Path,
    dash: Dash,
    arrow: Arrow,
    view: &View,
    seen: &Rect,
) -> (Vec<Vec<Pt>>, (bool, bool)) {
    let arrows = (arrow != Arrow::None, arrow == Arrow::Both);
    if path.length() * view.zoom < LONG {
        return (vec![path.points.clone()], arrows);
    }
    let period = match dash {
        Dash::Solid => 1.0,
        Dash::Dashed => 12.0,
        Dash::Dotted => 5.5,
    };
    let mut out: Vec<Vec<Pt>> = Vec::new();
    for (along, a, b) in path.inside(&seen.inflate(60.0 / view.zoom)) {
        match out.last_mut().filter(|run| run.last() == Some(&a)) {
            Some(run) => run.push(b),
            None => {
                let long = (b.0 - a.0).hypot(b.1 - a.1).max(0.01);
                let back = (along % period) / long;
                let start = (a.0 - (b.0 - a.0) * back, a.1 - (b.1 - a.1) * back);
                out.push(vec![start, b]);
            }
        }
    }
    let near = |a: Option<&Pt>, b: Option<&Pt>| match (a, b) {
        (Some(a), Some(b)) => (a.0 - b.0).hypot(a.1 - b.1) < 0.5,
        _ => false,
    };
    let end = near(out.last().and_then(|r| r.last()), path.points.last());
    let start = near(out.first().and_then(|r| r.first()), path.points.first());
    (out, (arrows.0 && end, arrows.1 && start))
}

fn colour_of(edge: &Edge, selected: bool) -> Rgba {
    match (selected, edge.tone) {
        (true, _) => theme::accent(),
        (_, Tone::Default) => theme::fade(theme::text_muted(), 0.65),
        (_, tone) => theme::fade(tone::ink(tone), 0.85),
    }
}

/// Every edge in view, under the nodes. `seconds` drives the travelling marks.
pub fn lines(p: &Picture, seen: &geo::Rect, seconds: f32) -> (AnyElement, bool) {
    let mut lines = Vec::new();
    let mut moving = false;
    let visible: Vec<(&Edge, &Path)> = p
        .doc
        .edges
        .iter()
        .zip(p.paths.iter())
        .filter_map(|(edge, path)| Some((edge, path.as_ref()?)))
        .filter(|(_, path)| path.bounds.inflate(20.0).intersects(seen))
        .collect();
    if visible.len() > EDGES_IN_DETAIL {
        return (plain(p, &visible, seen), false);
    }
    // An edge that moves draws the whole board for each frame.
    let still = visible.iter().filter(|(e, _)| e.animated).count() > EDGES_MOVING;
    for (edge, path) in visible {
        let selected = p.selected.contains(&edge.id);
        let mut colour = colour_of(edge, selected);
        // From far away the lines run together and would cover the board.
        if p.view.zoom < 0.3 && !selected {
            colour = theme::fade(colour, 0.5);
        }
        let width = edge.width.unwrap_or(1.5) + if selected { 0.75 } else { 0.0 };
        let marks = match edge.animated && !still && p.view.zoom > 0.25 {
            true => {
                moving = true;
                let from = (seconds * MARK_SPEED) % MARK_GAP;
                path.marks(from, MARK_GAP, &seen.inflate(width + 3.0))
            }
            false => Vec::new(),
        };
        let (runs, arrows) = runs(path, edge.dash, edge.arrow, &p.view, seen);
        lines.push(Line {
            runs,
            colour,
            width,
            dash: edge.dash,
            arrows,
            marks,
            ink: match edge.tone {
                Tone::Default => theme::accent(),
                tone => tone::ink(tone),
            },
        });
    }
    (layer(lines, p.view), moving)
}

/// The straight lines of one colour.
type Shade = (Rgba, Vec<(Pt, Pt)>);

/// So many edges in view that no eye follows one: each is a straight hairline, and all of one tone
/// are one shape.
fn plain(p: &Picture, visible: &[(&Edge, &Path)], seen: &Rect) -> AnyElement {
    let mut shapes: BTreeMap<(bool, u8), Shade> = BTreeMap::new();
    for (edge, path) in visible {
        let (Some(a), Some(b)) = (path.points.first(), path.points.last()) else {
            continue;
        };
        let selected = p.selected.contains(&edge.id);
        let shape = shapes
            .entry((selected, edge.tone as u8))
            .or_insert_with(|| (theme::fade(colour_of(edge, selected), 0.6), Vec::new()));
        let line = Path::new(vec![*a, *b]);
        shape
            .1
            .extend(line.inside(seen).into_iter().map(|(_, a, b)| (a, b)));
    }
    let view = p.view;
    div()
        .absolute()
        .inset_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let at = |p: Pt| {
                        let (x, y) = geo::to_frame(&view, p);
                        bounds.origin + point(px(x), px(y))
                    };
                    for (colour, lines) in shapes.values() {
                        let mut path = PathBuilder::stroke(px(0.75));
                        for (a, b) in lines {
                            path.move_to(at(*a));
                            path.line_to(at(*b));
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, *colour);
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// The line of a connect drag.
pub fn live(path: &Path, view: View) -> AnyElement {
    layer(
        vec![Line {
            runs: vec![path.points.clone()],
            colour: theme::accent(),
            width: 1.75,
            dash: Dash::Dashed,
            arrows: (true, false),
            marks: Vec::new(),
            ink: theme::accent(),
        }],
        view,
    )
}

fn layer(lines: Vec<Line>, view: View) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for line in &lines {
                        paint(line, &view, bounds.origin, window);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn paint(line: &Line, view: &View, origin: Point<Pixels>, window: &mut Window) {
    let zoom = view.zoom;
    let place = |p: Pt| geo::to_frame(view, p);
    let at = |p: Pt| origin + point(px(p.0), px(p.1));
    let mut runs: Vec<Vec<Pt>> = line
        .runs
        .iter()
        .map(|run| run.iter().map(|p| place(*p)).collect())
        .collect();
    // The path library stops the program on a number that is not finite. The host lets none through.
    if runs
        .iter()
        .flatten()
        .any(|p| !p.0.is_finite() || !p.1.is_finite())
    {
        return;
    }
    let head = (4.5 + line.width * 2.2) * zoom;
    let mut heads = Vec::new();
    if head > 2.0 {
        if let Some(points) = runs.last_mut().filter(|_| line.arrows.0) {
            heads.extend(trim(points, head));
        }
        if let Some(points) = runs.first_mut().filter(|_| line.arrows.1) {
            points.reverse();
            heads.extend(trim(points, head));
            points.reverse();
        }
    }

    let width = (line.width * zoom).max(0.75);
    let mut path = PathBuilder::stroke(px(width));
    path = match line.dash {
        Dash::Solid => path,
        Dash::Dashed => path.dash_array(&[px(7.0 * zoom), px(5.0 * zoom)]),
        Dash::Dotted => path.dash_array(&[px(1.5 * zoom), px(4.0 * zoom)]),
    };
    for (i, p) in runs.iter().flat_map(|run| run.iter().enumerate()) {
        match i {
            0 => path.move_to(at(*p)),
            _ => path.line_to(at(*p)),
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, line.colour);
    }

    for (tip, back) in heads {
        let (dx, dy) = ((tip.0 - back.0) / head, (tip.1 - back.1) / head);
        let half = head * 0.5;
        let mut arrow = PathBuilder::fill();
        arrow.move_to(at(tip));
        arrow.line_to(at((back.0 - dy * half, back.1 + dx * half)));
        arrow.line_to(at((back.0 + dy * half, back.1 - dx * half)));
        arrow.close();
        if let Ok(arrow) = arrow.build() {
            window.paint_path(arrow, line.colour);
        }
    }

    let side = ((line.width + 3.0) * zoom).max(2.0);
    let mark = |p: &Pt| {
        let p = place(*p);
        Bounds::new(
            at((p.0 - side / 2.0, p.1 - side / 2.0)),
            size(px(side), px(side)),
        )
    };
    let all = line.marks.iter().map(&mark);
    // One layer for the marks of a line, because each quad outside a layer looks for its place.
    if let Some(round) = all.reduce(|a, b| a.union(&b)) {
        crate::ui::engine::paint_layer(window, round, |window| {
            for p in &line.marks {
                window.paint_quad(fill(mark(p), line.ink));
            }
        });
    }
}

/// Take `length` off the end of a run, for the arrow head: `(tip, the middle of its base)`.
fn trim(points: &mut Vec<Pt>, length: f32) -> Option<(Pt, Pt)> {
    let tip = *points.last()?;
    while points.len() >= 2 {
        let a = points[points.len() - 2];
        let far = (tip.0 - a.0).hypot(tip.1 - a.1);
        if far > length || points.len() == 2 {
            let b = points[points.len() - 1];
            let t = (length / far.max(0.01)).min(1.0);
            // On a curve the last points are not on one line, so the head points from where the
            // line is `length` away and not along the last short segment.
            let base = (tip.0 + (a.0 - tip.0) * t, tip.1 + (a.1 - tip.1) * t);
            let _ = b;
            points.pop();
            points.push(base);
            return Some((tip, base));
        }
        points.pop();
    }
    None
}

/// Where the label of each edge stands: off the nodes, and off the labels before it.
pub fn places(doc: &Doc, scene: &Scene, paths: &[Option<Path>]) -> Vec<Pt> {
    let letter = f32::from(theme::font(Family::Chrome, Role::Micro));
    let named = doc.edges.iter().filter(|e| !e.label.is_empty()).count();
    if named == 0 {
        return vec![Pt::default(); doc.edges.len()];
    }
    let mut taken: Boxes = scene.nodes.iter().copied().collect();
    doc.edges
        .iter()
        .zip(paths)
        .map(|(edge, path)| match path {
            Some(path) if !edge.label.is_empty() => {
                // In steps of four letters, so that a number that changes does not move its label.
                let letters = edge.label.chars().count().next_multiple_of(4) as f32;
                let size = (letters * letter * 0.6 + 14.0, letter * 1.5);
                if named > LABELS_APART {
                    return path.at(path.length() / 2.0);
                }
                let at = path.label(size, &taken);
                taken.push(Rect::new(
                    at.0 - size.0 / 2.0,
                    at.1 - size.1 / 2.0,
                    size.0,
                    size.1,
                ));
                at
            }
            _ => Pt::default(),
        })
        .collect()
}

/// The labels, each on a ground of its own so the line does not run through the words.
pub fn labels(p: &Picture, seen: &geo::Rect) -> Vec<AnyElement> {
    let zoom = p.view.zoom;
    let type_size = theme::font(Family::Chrome, Role::Micro) * zoom;
    if f32::from(type_size) < 5.5 {
        return Vec::new();
    }
    let visible: Vec<_> = p
        .doc
        .edges
        .iter()
        .zip(p.paths.iter().zip(p.labels.iter()))
        .filter(|(e, (path, _))| !e.label.is_empty() && path.is_some())
        .filter(|(_, (_, place))| seen.inflate(120.0).contains(**place))
        .collect();
    // Past this the labels cover the board and each other.
    if visible.len() > NODES_IN_DETAIL {
        return Vec::new();
    }
    visible
        .into_iter()
        .map(|(e, (_, place))| {
            let (x, y) = geo::to_frame(&p.view, *place);
            let selected = p.selected.contains(&e.id);
            // A box of no size at the middle, so the chip centres on it whatever its width.
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .size(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    mono(
                        e.label.clone(),
                        match (selected, e.tone) {
                            (true, _) => theme::accent(),
                            (_, Tone::Default) => theme::text_muted(),
                            (_, tone) => tone::ink(tone),
                        },
                    )
                    .flex_none()
                    .whitespace_nowrap()
                    .px(px(5.0 * zoom))
                    .py(px(1.0 * zoom))
                    .bg(theme::app_bg())
                    .text_size(type_size),
                )
                .into_any_element()
        })
        .collect()
}
