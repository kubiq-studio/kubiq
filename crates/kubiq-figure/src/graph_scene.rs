//! From a checked graph to a scene: measure the text, call a layout engine, and draw.
//!
//! The items follow the architecture scene of `kubiq_archify`: an opaque mask and the fill of the
//! kind under each node, the sigil of the kind, a halo under each edge, and a mask under each edge
//! label and frame title. So the Archify painter draws it with no case of its own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use kubiq_archify::geom::{Seg, segment_intersects_rect};
use kubiq_archify::scene::{
    Anchor, Bounds, Detail, EdgeRef, Fill, Group, GroupKind, Layer, Marker, PolylineShape,
    RectShape, Scene, SceneBuilder, Shape, Stroke,
};
use kubiq_archify::sigils;
use kubiq_archify::tokens::{Kind, Token};
use web_time::Instant;

use crate::graph::{Arrow, Graph, Lit};
use crate::layout::{
    self, Direction, End, LAYOUT_TIMEOUT, Measured, MeasuredEdge, MeasuredGroup, MeasuredNode,
    Placed, Shape as Arrangement, Wants,
};
use crate::model::{CHAT_WIDTH, Drawn, Format, Mark, NodeMeta, Step};
use crate::words::{line, widest, wrap};
use crate::{checks, draw::Options};

/// Around the picture.
const MARGIN: f64 = 14.0;

const LABEL: f64 = 12.5;
const LABEL_LINE: f64 = 16.0;
const SUB: f64 = 10.0;
const SUB_LINE: f64 = 13.0;
/// The widest line of a node label and of a sublabel, in text units.
const LABEL_UNITS: u32 = 22;
const SUB_UNITS: u32 = 28;

const ICON: f64 = 15.0;
const ICON_GAP: f64 = 9.0;
const PAD_X: f64 = 13.0;
const PAD_Y: f64 = 10.0;
const NODE_LEAST: [f64; 2] = [64.0, 38.0];
const NODE_RADIUS: f64 = 8.0;
const NODE_STROKE: f64 = 1.4;
/// Room on the side of a box for one more edge.
const PORT_ROOM: f64 = 14.0;

const EDGE_LABEL: f64 = 10.0;
const EDGE_LABEL_LINE: f64 = 12.5;
const EDGE_LABEL_UNITS: u32 = 22;
const EDGE_STROKE: f64 = 1.4;
const EDGE_MARKED: f64 = 1.9;
const EDGE_RADIUS: f64 = 8.0;
const EDGE_HIT: f64 = 6.0;

const TITLE: f64 = 10.0;
const TITLE_LINE: f64 = 14.0;
const TITLE_UNITS: usize = 40;
const FRAME_RADIUS: f64 = 12.0;
const FRAME_STROKE: f64 = 1.2;

const BADGE: f64 = 8.5;
const BADGE_HEIGHT: f64 = 14.0;

/// Above this a card is hard to read.
const NODES_CLEAR: usize = 14;

/// A node with its text in lines.
struct Card {
    label: Vec<String>,
    sub: Vec<String>,
    size: [f64; 2],
}

fn cards(graph: &Graph) -> Vec<Card> {
    graph
        .nodes
        .iter()
        .map(|node| {
            let label = wrap(&node.label, LABEL_UNITS);
            let sub = wrap(node.sublabel.as_deref().unwrap_or_default(), SUB_UNITS);
            let icon = if node.kind.is_some() {
                ICON + ICON_GAP
            } else {
                0.0
            };
            let badge = node
                .mark
                .map_or(0.0, |mark| badge_width(mark) + 2.0 * PAD_X);
            let width = widest(&label, LABEL).max(widest(&sub, SUB)) + icon + 2.0 * PAD_X;
            let height =
                label.len() as f64 * LABEL_LINE + sub.len() as f64 * SUB_LINE + 2.0 * PAD_Y;
            Card {
                size: [
                    width.max(badge).max(NODE_LEAST[0]).ceil(),
                    height.max(NODE_LEAST[1]).ceil(),
                ],
                label,
                sub,
            }
        })
        .collect()
}

fn mark_word(mark: Mark) -> &'static str {
    match mark {
        Mark::New => "new",
        Mark::Changed => "changed",
        Mark::Problem => "problem",
    }
}

fn mark_token(mark: Mark) -> Token {
    Token::KindStroke(match mark {
        Mark::New => Kind::Backend,
        Mark::Changed => Kind::Cloud,
        Mark::Problem => Kind::Security,
    })
}

fn badge_width(mark: Mark) -> f64 {
    crate::words::width(mark_word(mark), BADGE) + 12.0
}

/// The lines on an edge. A mark is a word there too, so that colour never says it alone.
fn edge_lines(graph: &Graph, edge: usize) -> Vec<String> {
    let edge = &graph.edges[edge];
    let words = match (&edge.label, edge.mark) {
        (Some(label), Some(mark)) => format!("{label} ({})", mark_word(mark)),
        (Some(label), None) => label.clone(),
        (None, Some(mark)) => mark_word(mark).to_string(),
        (None, None) => String::new(),
    };
    wrap(&words, EDGE_LABEL_UNITS)
}

fn measure(graph: &Graph, cards: &[Card], direction: Direction, shape: Arrangement) -> Measured {
    // How many edges leave and enter each node. The larger side sets the least size of the box.
    let mut degrees = vec![[0usize; 2]; graph.nodes.len()];
    for edge in &graph.edges {
        for (side, end) in [edge.from, edge.to].into_iter().enumerate() {
            if let End::Node(node) = end {
                degrees[node][side] += 1;
            }
        }
    }
    let nodes = graph
        .nodes
        .iter()
        .zip(cards)
        .zip(&degrees)
        .map(|((node, card), degree)| {
            let [mut width, mut height] = card.size;
            let ports = (degree[0].max(degree[1]) + 1) as f64 * PORT_ROOM;
            if shape == Arrangement::Radial {
                // The lines come from every side, so a box needs no room for ports.
            } else if direction.is_horizontal() {
                height = height.max(ports);
            } else {
                width = width.max(ports);
            }
            MeasuredNode {
                id: node.id.clone(),
                width,
                height,
                group: node.group,
            }
        })
        .collect();
    let groups = graph
        .groups
        .iter()
        .map(|group| MeasuredGroup {
            id: group.name.clone(),
            title: [title_width(&group.name), TITLE_LINE],
            parent: group.parent,
        })
        .collect();
    let edges = (0..graph.edges.len())
        .map(|index| {
            let lines = edge_lines(graph, index);
            MeasuredEdge {
                from: graph.edges[index].from,
                to: graph.edges[index].to,
                label: (!lines.is_empty()).then(|| {
                    [
                        widest(&lines, EDGE_LABEL) + 8.0,
                        lines.len() as f64 * EDGE_LABEL_LINE + 3.0,
                    ]
                }),
            }
        })
        .collect();
    Measured {
        direction,
        shape,
        nodes,
        groups,
        edges,
    }
}

/// The title of a frame, shorter where it is very long. The whole name stays in the tooltip.
fn title(name: &str) -> String {
    let name = name.replace('\n', " ");
    if name.chars().count() <= TITLE_UNITS {
        return name;
    }
    let cut: String = name.chars().take(TITLE_UNITS - 1).collect();
    format!("{}…", cut.trim_end())
}

fn title_width(name: &str) -> f64 {
    crate::words::width(&title(name), TITLE) + 8.0
}

/// Draw a checked graph.
pub fn draw(graph: &Graph, source: String, options: &Options) -> Result<Drawn, String> {
    let mut notes = Vec::new();
    let cards = cards(graph);
    // Each engine has the whole time limit, for all its runs together.
    let mut spent: HashMap<&'static str, Duration> = HashMap::new();
    let mut lay = |direction: Direction| -> Result<(Measured, Placed, &'static str), String> {
        let wants = Wants {
            shape: graph.shape,
            direction,
            nodes: graph.nodes.len(),
            edges: graph.edges.len(),
            groups: !graph.groups.is_empty(),
        };
        let measured = Arc::new(measure(graph, &cards, direction, wants.shape));
        let mut errors = Vec::new();
        for engine in options.engines.choose(&wants, options.preferred.as_deref()) {
            let spent = spent.entry(engine.id()).or_default();
            let started = Instant::now();
            let done = layout::run(engine, &measured, LAYOUT_TIMEOUT.saturating_sub(*spent));
            *spent += started.elapsed();
            match done {
                Ok(placed) => {
                    let measured = Arc::try_unwrap(measured).unwrap_or_else(|held| (*held).clone());
                    return Ok((measured, placed, engine.id()));
                }
                Err(error) => errors.push(error),
            }
        }
        Err(match errors.is_empty() {
            true => format!(
                "this build has no layout engine that places this graph as {}",
                graph.shape.id()
            ),
            false => errors.join("\n"),
        })
    };

    let widest = CHAT_WIDTH / checks::LEAST_SCALE;
    let (measured, placed, engine) = match graph.direction {
        Some(direction) => lay(direction)?,
        None => {
            let right = lay(Direction::Right)?;
            if extent(&right.0, &right.1).width <= widest {
                right
            } else {
                match lay(Direction::Down) {
                    Ok(down)
                        if extent(&down.0, &down.1).width < extent(&right.0, &right.1).width =>
                    {
                        down
                    }
                    _ => right,
                }
            }
        }
    };
    if graph.nodes.len() > NODES_CLEAR {
        notes.push(format!(
            "{} nodes are hard to read in a chat card: {NODES_CLEAR} or fewer read better",
            graph.nodes.len()
        ));
    }

    let scene = paint(graph, &cards, &measured, &placed);
    let mut findings = checks::geometry(&scene);
    findings.extend(checks::scale(
        &scene,
        match measured.direction.is_horizontal() && measured.shape != Arrangement::Radial {
            true => "use \"direction\": \"down\", or draw fewer nodes",
            false => "draw fewer nodes, or use shorter labels",
        },
    ));
    let plural = |count: usize, word: &str| match count {
        1 => format!("1 {word}"),
        _ => format!("{count} {word}s"),
    };
    Ok(Drawn {
        format: Format::Graph,
        source,
        width: scene.view_box[0],
        height: scene.view_box[1],
        engine: Some(engine.to_string()),
        nodes: metas(graph),
        steps: steps(graph),
        counts: format!(
            "{}, {}",
            plural(graph.nodes.len(), "node"),
            plural(graph.edges.len(), "edge")
        ),
        findings,
        notes,
        scene: Some(scene),
    })
}

fn metas(graph: &Graph) -> BTreeMap<String, NodeMeta> {
    graph
        .nodes
        .iter()
        .map(|node| {
            let meta = NodeMeta {
                label: node.label.clone(),
                path: node.path.clone(),
                note: node.note.clone(),
                mark: node.mark,
            };
            (node.id.clone(), meta)
        })
        .collect()
}

/// The steps as scene group ids. An edge also lights its label and its ends, and a group lights
/// what it holds.
pub(crate) fn steps(graph: &Graph) -> Vec<Step> {
    let inside = |group: usize| {
        let holds = move |at: Option<usize>| graph.parents(at).any(|at| at == group);
        let frames = (0..graph.groups.len()).filter(move |index| holds(Some(*index)));
        let nodes = (0..graph.nodes.len()).filter(move |node| holds(graph.nodes[*node].group));
        frames.map(End::Group).chain(nodes.map(End::Node))
    };
    graph
        .steps
        .iter()
        .map(|step| {
            let mut groups = Vec::new();
            // What the step names, and what it lights. Many edges can end at one group, and a
            // group opens only once.
            let (mut named, mut lit_ends) = (HashSet::new(), HashSet::new());
            let mut end = |end: End, out: &mut Vec<String>| {
                if !named.insert(end) {
                    return;
                }
                let mut light = |it: End| {
                    if lit_ends.insert(it) {
                        out.push(match it {
                            End::Node(node) => format!("node-{}", graph.nodes[node].id),
                            End::Group(group) => frame_id(group),
                        });
                    }
                };
                match end {
                    End::Node(_) => light(end),
                    End::Group(group) => inside(group).for_each(light),
                }
            };
            for lit in &step.show {
                match *lit {
                    Lit::Node(node) => end(End::Node(node), &mut groups),
                    Lit::Group(group) => end(End::Group(group), &mut groups),
                    Lit::Edge(edge) => {
                        groups.push(format!("edge-{edge}"));
                        if !edge_lines(graph, edge).is_empty() {
                            groups.push(format!("label-{edge}"));
                        }
                        end(graph.edges[edge].from, &mut groups);
                        end(graph.edges[edge].to, &mut groups);
                    }
                }
            }
            Step {
                groups,
                caption: step.caption.clone(),
            }
        })
        .collect()
}

fn frame_id(group: usize) -> String {
    format!("frame-group-{group}")
}

/// The rectangle that holds the whole picture, with its margin.
fn extent(measured: &Measured, placed: &Placed) -> Bounds {
    let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
    let mut add = |x: f64, y: f64| {
        low = [low[0].min(x), low[1].min(y)];
        high = [high[0].max(x), high[1].max(y)];
    };
    for b in placed.nodes.iter().chain(&placed.groups) {
        add(b.x, b.y);
        add(b.x + b.width, b.y + b.height);
    }
    for (edge, asked) in placed.edges.iter().zip(&measured.edges) {
        for p in &edge.points {
            add(p[0], p[1]);
        }
        if let (Some(at), Some(size)) = (edge.label, asked.label) {
            add(at[0] - size[0] / 2.0, at[1] - size[1] / 2.0);
            add(at[0] + size[0] / 2.0, at[1] + size[1] / 2.0);
        }
    }
    Bounds::new(
        low[0] - MARGIN,
        low[1] - MARGIN,
        (high[0] - low[0] + 2.0 * MARGIN).ceil(),
        (high[1] - low[1] + 2.0 * MARGIN).ceil(),
    )
}

fn paint(graph: &Graph, cards: &[Card], measured: &Measured, placed: &Placed) -> Scene {
    let extent = extent(measured, placed);
    let moved = |b: &Bounds| Bounds::new(b.x - extent.x, b.y - extent.y, b.width, b.height);
    let shift = |p: [f64; 2]| [p[0] - extent.x, p[1] - extent.y];

    let mut b = SceneBuilder::new(extent.width, extent.height);
    b.push(
        Layer::Background,
        Shape::Rect(RectShape {
            rect: Bounds::new(0.0, 0.0, extent.width, extent.height),
            radius: 0.0,
            fill: Some(Fill::new(Token::Bg)),
            stroke: None,
        }),
    );
    // The outer frames first, so that the topmost frame under the pointer is the inner one.
    let mut frames: Vec<usize> = (0..graph.groups.len()).collect();
    frames.sort_by_key(|group| graph.parents(Some(*group)).count());
    let routes: Vec<Vec<[f64; 2]>> = placed
        .edges
        .iter()
        .map(|edge| edge.points.iter().map(|p| shift(*p)).collect())
        .collect();
    for group in frames {
        push_frame(&mut b, graph, group, moved(&placed.groups[group]), &routes);
    }
    // A marked edge is on top of the others.
    let mut order: Vec<usize> = (0..graph.edges.len()).collect();
    order.sort_by_key(|edge| graph.edges[*edge].mark.is_some());
    for edge in order {
        push_edge(&mut b, graph, edge, routes[edge].clone());
    }
    for (node, card) in cards.iter().enumerate() {
        push_node(&mut b, graph, node, card, moved(&placed.nodes[node]));
    }
    for (edge, route) in placed.edges.iter().enumerate() {
        if let (Some(at), Some(size)) = (route.label, measured.edges[edge].label) {
            push_edge_label(&mut b, graph, edge, shift(at), size);
        }
    }
    b.build()
}

/// How many places a frame title tries.
const TITLE_TRIES: usize = 200;

/// The plate of a frame title: at the left, or at the nearest place that no edge passes.
fn title_plate(rect: Bounds, wide: f64, routes: &[Vec<[f64; 2]>]) -> Bounds {
    let first = Bounds::new(rect.x + 10.0, rect.y + 8.0, wide, TITLE_LINE);
    let room = (rect.width - wide - 20.0).max(0.0);
    let clear = |plate: &Bounds| {
        let near = plate.rect().expanded(3.0);
        !routes.iter().any(|route| {
            route
                .windows(2)
                .any(|w| segment_intersects_rect(&Seg::new(w[0], w[1]), &near, 0.0))
        })
    };
    (0..=((room / 6.0) as usize).min(TITLE_TRIES))
        .map(|step| Bounds {
            x: first.x + step as f64 * 6.0,
            ..first
        })
        .find(clear)
        .unwrap_or(first)
}

fn push_frame(
    b: &mut SceneBuilder,
    graph: &Graph,
    index: usize,
    rect: Bounds,
    routes: &[Vec<[f64; 2]>],
) {
    let name = &graph.groups[index].name;
    let mut group = Group::new(GroupKind::Frame, frame_id(index), rect);
    group.label = name.clone();
    let id = b.group(group);
    b.push_in(
        id,
        Layer::Frames,
        Shape::Rect(RectShape {
            rect,
            radius: FRAME_RADIUS,
            fill: None,
            stroke: Some(Stroke::solid(Token::LaneStroke, FRAME_STROKE)),
        }),
    );
    let plate = title_plate(rect, title_width(name), routes);
    b.push_in(
        id,
        Layer::FrameTitles,
        Shape::Rect(RectShape::mask(plate, 3.0)),
    );
    let style = (600, Anchor::Start, Token::TextMuted, Detail::Anchor);
    let middle = plate.y + plate.height / 2.0;
    b.push_in(
        id,
        Layer::FrameTitles,
        line(&title(name), plate.x + 4.0, middle, TITLE, style),
    );
}

fn edge_ref(graph: &Graph, index: usize) -> EdgeRef {
    let edge = &graph.edges[index];
    EdgeRef {
        key: index as u32,
        from: graph.name(edge.from).to_string(),
        to: graph.name(edge.to).to_string(),
        id: None,
    }
}

fn push_edge(b: &mut SceneBuilder, graph: &Graph, index: usize, points: Vec<[f64; 2]>) {
    let edge = &graph.edges[index];
    let label = edge.label.as_deref().unwrap_or_default();
    let id = b.group(Group::edge(
        edge_ref(graph, index),
        label,
        &points,
        EDGE_HIT,
    ));
    let token = edge.mark.map_or(Token::Arrow, mark_token);
    let width = edge.mark.map_or(EDGE_STROKE, |_| EDGE_MARKED);
    let shape = |points: Vec<[f64; 2]>, halo: bool, head: bool| {
        Shape::Polyline(PolylineShape {
            points,
            radius: EDGE_RADIUS,
            stroke: Stroke::solid(token, width),
            marker: head.then_some(Marker { fill: token }),
            halo,
        })
    };
    // A polyline has a head at its end only. The other head sits on a short line of its own.
    let back = (edge.arrow == Arrow::Both).then(|| {
        let (tip, next) = (points[0], points[1]);
        let length = (next[0] - tip[0]).hypot(next[1] - tip[1]).max(1.0);
        let part = (12.0 / length).min(1.0);
        let from = [
            tip[0] + (next[0] - tip[0]) * part,
            tip[1] + (next[1] - tip[1]) * part,
        ];
        vec![from, tip]
    });
    b.push_in(
        id,
        Layer::Edges,
        shape(points, true, edge.arrow != Arrow::None),
    );
    if let Some(back) = back {
        b.push_in(id, Layer::Edges, shape(back, false, true));
    }
}

fn push_edge_label(
    b: &mut SceneBuilder,
    graph: &Graph,
    index: usize,
    at: [f64; 2],
    size: [f64; 2],
) {
    let rect = Bounds::new(
        at[0] - size[0] / 2.0,
        at[1] - size[1] / 2.0,
        size[0],
        size[1],
    );
    let lines = edge_lines(graph, index);
    let mut group = Group::new(GroupKind::Label, format!("label-{index}"), rect);
    group.edge = Some(edge_ref(graph, index));
    group.label = graph.edges[index].label.clone().unwrap_or_default();
    let id = b.group(group);
    b.push_in(
        id,
        Layer::EdgeLabels,
        Shape::Rect(RectShape::mask(rect, 3.0)),
    );
    let token = graph.edges[index].mark.map_or(Token::TextMuted, mark_token);
    let top = at[1] - (lines.len() as f64 - 1.0) * EDGE_LABEL_LINE / 2.0;
    for (row, text) in lines.iter().enumerate() {
        let y = top + row as f64 * EDGE_LABEL_LINE;
        let style = (500, Anchor::Middle, token, Detail::Context);
        b.push_in(
            id,
            Layer::EdgeLabels,
            line(text, at[0], y, EDGE_LABEL, style),
        );
    }
}

fn push_node(b: &mut SceneBuilder, graph: &Graph, index: usize, card: &Card, rect: Bounds) {
    let node = &graph.nodes[index];
    // A node with no kind has the neutral colours, and no sigil that would state one.
    let kind = node.kind.unwrap_or(Kind::External);
    let mut group = Group::node(&node.id, kind, &node.label, rect);
    group.node_kind = node.kind;
    group.sublabel = node.sublabel.clone();
    let mut path: Vec<&str> = graph
        .parents(node.group)
        .map(|at| graph.groups[at].name.as_str())
        .collect();
    path.reverse();
    group.context = (!path.is_empty()).then(|| path.join(" › "));
    group.tags = node
        .mark
        .map(|mark| mark_word(mark).to_string())
        .into_iter()
        .collect();
    let id = b.group(group);

    b.push_in(
        id,
        Layer::Nodes,
        Shape::Rect(RectShape::mask(rect, NODE_RADIUS)),
    );
    let stroke = match node.mark {
        Some(mark) => Stroke::solid(mark_token(mark), NODE_STROKE + 0.8),
        None => Stroke::solid(Token::KindStroke(kind), NODE_STROKE),
    };
    b.push_in(
        id,
        Layer::Nodes,
        Shape::Rect(RectShape {
            rect,
            radius: NODE_RADIUS,
            fill: Some(Fill::new(Token::KindFill(kind))),
            stroke: Some(stroke),
        }),
    );

    let words = widest(&card.label, LABEL).max(widest(&card.sub, SUB));
    let icon = if node.kind.is_some() {
        ICON + ICON_GAP
    } else {
        0.0
    };
    let left = rect.x + (rect.width - words - icon) / 2.0;
    let middle = rect.y + rect.height / 2.0;
    if node.kind.is_some() {
        for path in sigils::sigil_paths(kind.as_str(), None, left, middle - ICON / 2.0, ICON) {
            b.push_in(id, Layer::Nodes, Shape::Path(path));
        }
    }
    // Beside a sigil the lines start together. Alone they have one centre.
    let (x, anchor) = match node.kind {
        Some(_) => (left + icon, Anchor::Start),
        None => (rect.x + rect.width / 2.0, Anchor::Middle),
    };
    let tall = card.label.len() as f64 * LABEL_LINE + card.sub.len() as f64 * SUB_LINE;
    let mut y = middle - tall / 2.0;
    for text in &card.label {
        let style = (600, anchor, Token::Text, Detail::Anchor);
        b.push_in(
            id,
            Layer::Nodes,
            line(text, x, y + LABEL_LINE / 2.0, LABEL, style),
        );
        y += LABEL_LINE;
    }
    for text in &card.sub {
        let style = (400, anchor, Token::TextMuted, Detail::Context);
        b.push_in(
            id,
            Layer::Nodes,
            line(text, x, y + SUB_LINE / 2.0, SUB, style),
        );
        y += SUB_LINE;
    }

    if let Some(mark) = node.mark {
        let width = badge_width(mark);
        let plate = Bounds::new(
            rect.x + rect.width - width - 8.0,
            rect.y - BADGE_HEIGHT / 2.0,
            width,
            BADGE_HEIGHT,
        );
        b.push_in(
            id,
            Layer::Nodes,
            Shape::Rect(RectShape {
                rect: plate,
                radius: BADGE_HEIGHT / 2.0,
                fill: Some(Fill::new(mark_token(mark))),
                stroke: None,
            }),
        );
        let style = (700, Anchor::Middle, Token::Mask, Detail::Anchor);
        b.push_in(
            id,
            Layer::Nodes,
            line(mark_word(mark), plate.x + width / 2.0, rect.y, BADGE, style),
        );
    }
}
