//! The `dagre` engine. **This is the only file that names `dugong`**, because that library does not
//! promise a stable API.
//!
//! Dagre gives the ranks, the order in each rank and the place of each edge across the ranks.
//! [`super::channels`] makes the boxes, the frames and the orthogonal routes from them.
//!
//! Dagre fails on an edge that ends at a group. So such an edge ends at one node of the group here,
//! and its route stops at the frame.

use std::panic::AssertUnwindSafe;
use std::time::Instant;

use dugong::graphlib::{Graph, GraphOptions};
use dugong::{EdgeLabel, GraphLabel, NodeLabel, RankDir, WorkControl, WorkError};

use super::channels::{self, Track};
use super::{LAYOUT_TIMEOUT, LayoutEngine, Measured, Placed, Shape, Wants};

/// Between two boxes of one rank, across the edges.
const NODE_GAP: f64 = 32.0;
/// Between two edges, or an edge and a box. The frames of the groups also need it.
const EDGE_GAP: f64 = 22.0;
/// Between two ranks. `channels` replaces it, so it only keeps the ranks apart.
const RANK_GAP: f64 = 40.0;

/// The order in which the nodes go into the library.
#[derive(Clone, Copy)]
enum Order {
    Source,
    Reverse,
    /// The nodes of a group together.
    Groups,
}

/// Dagre loses a node of some large graphs with many edges between their groups. Its result then
/// depends on where it starts, so another start is the way around it.
const ATTEMPTS: [(Option<&str>, Order); 7] = [
    (None, Order::Source),
    (None, Order::Groups),
    (None, Order::Reverse),
    (Some("tight-tree"), Order::Source),
    (Some("tight-tree"), Order::Groups),
    (Some("tight-tree"), Order::Reverse),
    (Some("longest-path"), Order::Groups),
];

/// The Dagre port that the Mermaid renderer brings.
pub struct Dagre;

impl LayoutEngine for Dagre {
    fn id(&self) -> &'static str {
        "dagre"
    }

    fn supports(&self, wants: &Wants) -> bool {
        wants.shape == Shape::Layered
    }

    fn layout(&self, graph: &Measured) -> Result<Placed, String> {
        let mut clock = Clock(Instant::now());
        let mut last = String::new();
        for (ranker, order) in ATTEMPTS {
            let attempt = || attempt(graph, ranker, order, &mut clock);
            // A debug build of the library stops where a release build gives an error.
            match std::panic::catch_unwind(AssertUnwindSafe(attempt)) {
                Ok(Ok(placed)) => return Ok(placed),
                Ok(Err(error)) => last = error,
                Err(_) => last = "it lost a node".into(),
            }
            // Only the groups cause the defect, and a new attempt has no time after the limit.
            if graph.groups.is_empty() || clock.0.elapsed() > LAYOUT_TIMEOUT {
                break;
            }
        }
        Err(match graph.groups.is_empty() {
            true => last,
            false => format!("{last}. Use fewer groups, or draw fewer edges between them"),
        })
    }
}

fn attempt(
    graph: &Measured,
    ranker: Option<&str>,
    order: Order,
    clock: &mut Clock,
) -> Result<Placed, String> {
    let cells = channels::cells(graph);
    let node_id = |index: usize| format!("n{index}");
    let group_id = |index: usize| format!("g{index}");

    let mut dagre: Graph<NodeLabel, EdgeLabel, GraphLabel> = Graph::new(GraphOptions {
        directed: true,
        multigraph: true,
        compound: true,
    });
    // Dagre always works from top to bottom here. `channels` turns the result.
    dagre.set_graph(GraphLabel {
        rankdir: RankDir::TB,
        nodesep: NODE_GAP,
        edgesep: EDGE_GAP,
        ranksep: RANK_GAP,
        ranker: ranker.map(str::to_string),
        ..GraphLabel::default()
    });
    let mut nodes: Vec<usize> = (0..cells.len()).collect();
    match order {
        Order::Source => {}
        Order::Reverse => nodes.reverse(),
        Order::Groups => nodes.sort_by_key(|node| graph.nodes[*node].group),
    }
    for index in nodes {
        let cell = &cells[index];
        let label = NodeLabel {
            width: cell.room[1],
            height: cell.room[0],
            ..NodeLabel::default()
        };
        dagre.set_node(node_id(index), label);
    }
    for index in 0..graph.groups.len() {
        dagre.set_node(group_id(index), NodeLabel::default());
    }
    for (index, group) in graph.groups.iter().enumerate() {
        if let Some(parent) = group.parent {
            dagre.set_parent(group_id(index), group_id(parent));
        }
    }
    for (index, node) in graph.nodes.iter().enumerate() {
        if let Some(group) = node.group {
            dagre.set_parent(node_id(index), group_id(group));
        }
    }

    let ends: Vec<Option<[usize; 2]>> = graph
        .edges
        .iter()
        .map(|edge| {
            let from = channels::stand_in(graph, edge.from, false)?;
            let to = channels::stand_in(graph, edge.to, true)?;
            (from != to).then_some([from, to])
        })
        .collect();
    for (index, (edge, ends)) in graph.edges.iter().zip(&ends).enumerate() {
        let Some([from, to]) = ends else { continue };
        let [along, across] = edge
            .label
            .map_or([0.0; 2], |size| channels::flow_size(graph.direction, size));
        let label = EdgeLabel {
            width: across,
            height: along,
            weight: 1.0,
            ..EdgeLabel::default()
        };
        dagre.set_edge_named(
            node_id(*from),
            node_id(*to),
            Some(format!("e{index}")),
            Some(label),
        );
    }

    dugong::layout_controlled(&mut dagre, clock).map_err(|error| error.to_string())?;

    let mut spots = Vec::with_capacity(cells.len());
    for index in 0..cells.len() {
        let node = dagre.node(&node_id(index));
        let spot = node.and_then(|it| Some([it.y?, it.x?]));
        spots.push(spot.ok_or("a node has no position")?);
    }
    let mut tracks = Vec::with_capacity(ends.len());
    for (index, ends) in ends.iter().enumerate() {
        let Some([from, to]) = *ends else {
            tracks.push(None);
            continue;
        };
        let edge = dagre
            .edge(&node_id(from), &node_id(to), Some(&format!("e{index}")))
            .ok_or("an edge has no route")?;
        tracks.push(Some(Track {
            ends: [from, to],
            stations: edge.points.iter().map(|p| [p.y, p.x]).collect(),
            label: graph.edges[index]
                .label
                .and_then(|_| Some([edge.y?, edge.x?])),
        }));
    }
    channels::place(graph, &cells, &spots, &tracks)
}

/// Stops the layout after the time limit, so that its thread ends too.
struct Clock(Instant);

impl WorkControl for Clock {
    fn charge(&mut self, _units: usize) -> Result<(), WorkError> {
        if self.0.elapsed() > LAYOUT_TIMEOUT {
            Err(WorkError::Interrupted)
        } else {
            Ok(())
        }
    }
}
