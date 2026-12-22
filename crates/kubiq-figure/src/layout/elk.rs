//! The `elk` engine: the shapes `tree` and `radial`. **This is the only file that names `elkrs`.**
//!
//! `elkrs` declares Apache-2.0, but it is a port of the Eclipse Layout Kernel, which is under
//! EPL-2.0. The engine is the Cargo feature `elk`, which the application turns on by default.
//!
//! ELK gives the positions of the boxes, and this module makes the routes. A graph is a tree here if
//! there is at most one way between two nodes. The edges can point to the root or away from it.
//! Several trees hang on a root that is not in the picture.

use std::collections::VecDeque;

use kubiq_archify::scene::Bounds;
use serde_json::{Value, json};

use super::channels::{self, Track};
use super::{End, LayoutEngine, Measured, Placed, PlacedEdge, Pt, Shape, Wants};
use crate::words::short;

/// Between two boxes, across the edges of a tree.
const NODE_GAP: f64 = 26.0;
/// Around each box of a radial picture. The lines and the arrowheads need it.
const RADIAL_GAP: f64 = 22.0;
/// The least length of a line in a radial picture, without its label.
const RADIAL_LINE: f64 = 40.0;
/// Two levels of a tree, as `channels` tells them apart.
const LEVEL: f64 = 100.0;

/// The port of the Eclipse Layout Kernel.
pub struct Elk;

impl LayoutEngine for Elk {
    fn id(&self) -> &'static str {
        "elk"
    }

    fn supports(&self, wants: &Wants) -> bool {
        matches!(wants.shape, Shape::Tree | Shape::Radial)
    }

    fn layout(&self, graph: &Measured) -> Result<Placed, String> {
        let tree = Tree::of(graph)?;
        match graph.shape {
            Shape::Tree => layered_tree(graph, &tree),
            Shape::Radial => radial(graph, &tree),
            Shape::Layered => Err("it does not place the shape layered".into()),
        }
    }
}

/// The graph as a tree.
struct Tree {
    roots: Vec<usize>,
    /// The parent of each node, and the edge to it.
    parents: Vec<Option<(usize, usize)>>,
    levels: Vec<usize>,
}

impl Tree {
    fn of(graph: &Measured) -> Result<Self, String> {
        let shape = graph.shape.id();
        if !graph.groups.is_empty() {
            return Err(format!(
                "the shape {shape} has no groups. Remove the groups, or use the shape layered"
            ));
        }
        let count = graph.nodes.len();
        let mut near: Vec<Vec<(usize, usize)>> = vec![Vec::new(); count];
        // How many edges enter and leave each node.
        let mut degrees = vec![[0usize; 2]; count];
        for (index, edge) in graph.edges.iter().enumerate() {
            let (End::Node(from), End::Node(to)) = (edge.from, edge.to) else {
                return Err("an edge ends at a group".into());
            };
            near[from].push((to, index));
            near[to].push((from, index));
            degrees[to][0] += 1;
            degrees[from][1] += 1;
        }

        let mut tree = Tree {
            roots: Vec::new(),
            parents: vec![None; count],
            levels: vec![usize::MAX; count],
        };
        let mut seen = vec![false; count];
        for start in 0..count {
            if seen[start] {
                continue;
            }
            let mut part = vec![start];
            seen[start] = true;
            let mut next = 0;
            while next < part.len() {
                for (other, _) in &near[part[next]] {
                    if !std::mem::replace(&mut seen[*other], true) {
                        part.push(*other);
                    }
                }
                next += 1;
            }
            // The root is the one node that no edge enters, or else the one that no edge leaves.
            part.sort_unstable();
            let degrees = &degrees;
            let ends = |side: usize| part.iter().copied().filter(move |n| degrees[*n][side] == 0);
            let root = match (ends(0).count(), ends(1).count()) {
                (first, last) if first != 1 && last == 1 => ends(1).next(),
                _ => ends(0).next(),
            };
            tree.hang(graph, &near, root.unwrap_or(start))?;
        }
        Ok(tree)
    }

    /// Set the parents and the levels of everything that `root` reaches.
    fn hang(
        &mut self,
        graph: &Measured,
        near: &[Vec<(usize, usize)>],
        root: usize,
    ) -> Result<(), String> {
        self.roots.push(root);
        self.levels[root] = 0;
        let mut queue = VecDeque::from([root]);
        while let Some(node) = queue.pop_front() {
            let up = self.parents[node].map(|(_, edge)| edge);
            for (other, edge) in &near[node] {
                if Some(*edge) == up {
                    continue;
                }
                if self.levels[*other] != usize::MAX {
                    return Err(format!(
                        "the shape {} needs one way between two nodes, and there is a second way \
                         to \"{}\". Remove an edge, or use the shape layered",
                        graph.shape.id(),
                        short(&graph.nodes[*other].id)
                    ));
                }
                self.levels[*other] = self.levels[node] + 1;
                self.parents[*other] = Some((node, *edge));
                queue.push_back(*other);
            }
        }
        Ok(())
    }

    /// Ask ELK for the centre of each box.
    fn centres(&self, sizes: &[Pt], mut options: Value) -> Result<Vec<Pt>, String> {
        let mut children: Vec<Value> = sizes
            .iter()
            .enumerate()
            .map(
                |(node, size)| json!({"id": node.to_string(), "width": size[0], "height": size[1]}),
            )
            .collect();
        let mut edges: Vec<[usize; 2]> = Vec::new();
        if self.roots.len() > 1 {
            children.push(json!({"id": sizes.len().to_string(), "width": 1, "height": 1}));
            edges.extend(self.roots.iter().map(|root| [sizes.len(), *root]));
        }
        for (node, parent) in self.parents.iter().enumerate() {
            edges.extend(parent.map(|(parent, _)| [parent, node]));
        }
        let edges: Vec<Value> = edges
            .iter()
            .enumerate()
            .map(|(index, [from, to])| {
                json!({"id": format!("e{index}"), "sources": [from.to_string()],
                       "targets": [to.to_string()]})
            })
            .collect();
        options["elk.padding"] = json!("[top=0,left=0,bottom=0,right=0]");
        let source = json!({"id": "root", "layoutOptions": options, "children": children,
                            "edges": edges});
        let done = elkrs::create_elk().layout_json(&source.to_string())?;
        let places = done["children"].as_array().ok_or("it gave no boxes")?;
        let mut centres = vec![None; sizes.len()];
        for place in places {
            let node = place["id"].as_str().and_then(|id| id.parse::<usize>().ok());
            let Some(node) = node.filter(|node| *node < sizes.len()) else {
                continue;
            };
            // A box at the origin can have no coordinate.
            let at = |key: &str| place[key].as_f64().unwrap_or_default();
            centres[node] = Some([
                at("x") + sizes[node][0] / 2.0,
                at("y") + sizes[node][1] / 2.0,
            ]);
        }
        centres
            .into_iter()
            .collect::<Option<_>>()
            .ok_or_else(|| "a node has no position".into())
    }
}

/// Parents over their children. ELK gives the places across the edges, and `channels` does the rest.
fn layered_tree(graph: &Measured, tree: &Tree) -> Result<Placed, String> {
    let cells = channels::cells(graph);
    // A label stands on the line of its child, so the child gets the room for it.
    let sizes: Vec<Pt> = cells
        .iter()
        .zip(&tree.parents)
        .map(|(cell, parent)| {
            let label = parent.and_then(|(_, edge)| graph.edges[edge].label);
            let wide = label.map_or(0.0, |size| channels::flow_size(graph.direction, size)[1]);
            [cell.room[1].max(wide), cell.room[0]]
        })
        .collect();
    let options = json!({"elk.algorithm": "mrtree", "elk.direction": "DOWN",
                         "elk.spacing.nodeNode": NODE_GAP});
    let centres = tree.centres(&sizes, options)?;
    let spots: Vec<Pt> = (0..centres.len())
        .map(|node| [tree.levels[node] as f64 * LEVEL, centres[node][0]])
        .collect();
    let mut tracks = vec![None; graph.edges.len()];
    for (node, parent) in tree.parents.iter().enumerate() {
        let Some((parent, edge)) = *parent else {
            continue;
        };
        let away = graph.edges[edge].to == End::Node(node);
        let ends = if away { [parent, node] } else { [node, parent] };
        let label = [spots[node][0] - LEVEL / 2.0, spots[node][1]];
        tracks[edge] = Some(Track {
            ends,
            stations: vec![spots[ends[0]], label, spots[ends[1]]],
            label: graph.edges[edge].label.map(|_| label),
        });
    }
    channels::place(graph, &cells, &spots, &tracks)
}

/// The root in the middle, and each level on a circle around it. The lines are straight.
fn radial(graph: &Measured, tree: &Tree) -> Result<Placed, String> {
    let sizes: Vec<Pt> = graph
        .nodes
        .iter()
        .zip(&tree.parents)
        .map(|(node, parent)| {
            let label = parent.and_then(|(_, edge)| graph.edges[edge].label);
            let [wide, high] = label.unwrap_or_default();
            [
                node.width.max(wide) + 2.0 * RADIAL_GAP,
                node.height + high + 2.0 * RADIAL_GAP,
            ]
        })
        .collect();
    let options = json!({"elk.algorithm": "radial", "elk.spacing.nodeNode": 0});
    let mut centres = tree.centres(&sizes, options)?;
    fit(graph, tree, &mut centres);
    let nodes: Vec<Bounds> = graph
        .nodes
        .iter()
        .zip(&centres)
        .map(|(node, at)| {
            let (x, y) = (at[0] - node.width / 2.0, at[1] - node.height / 2.0);
            Bounds::new(x, y, node.width, node.height)
        })
        .collect();
    let edges = graph.edges.iter().map(|edge| {
        let (End::Node(from), End::Node(to)) = (edge.from, edge.to) else {
            return PlacedEdge::default();
        };
        let start = border(&nodes[from], centres[to]);
        let end = border(&nodes[to], centres[from]);
        let middle = [(start[0] + end[0]) / 2.0, (start[1] + end[1]) / 2.0];
        PlacedEdge {
            points: vec![start, end],
            label: edge.label.map(|_| middle),
        }
    });
    let edges = edges.collect();
    Ok(Placed {
        nodes,
        groups: Vec::new(),
        edges,
    })
}

/// Scale the distances by one factor, to the smallest picture in which no two boxes touch and each
/// line has room for its arrowhead and its label. ELK leaves a small picture too wide, and in a
/// large one it leaves boxes of different parents on each other.
fn fit(graph: &Measured, tree: &Tree, centres: &mut [Pt]) {
    let mut factor = 0.0f64;
    let mut apart = |a: usize, b: usize, gap: Pt| {
        let (one, other) = (&graph.nodes[a], &graph.nodes[b]);
        let x = ((one.width + other.width) / 2.0 + gap[0]) / (centres[a][0] - centres[b][0]).abs();
        let y =
            ((one.height + other.height) / 2.0 + gap[1]) / (centres[a][1] - centres[b][1]).abs();
        // Two boxes with one centre stay there, and a check reports them.
        if x.min(y).is_finite() {
            factor = factor.max(x.min(y));
        }
    };
    for a in 0..graph.nodes.len() {
        for b in a + 1..graph.nodes.len() {
            apart(a, b, [RADIAL_GAP; 2]);
        }
    }
    for (node, parent) in tree.parents.iter().enumerate() {
        if let Some((parent, edge)) = *parent {
            let [wide, high] = graph.edges[edge].label.unwrap_or_default();
            apart(node, parent, [wide + RADIAL_LINE, high + RADIAL_LINE]);
        }
    }
    for at in centres {
        *at = [at[0] * factor, at[1] * factor];
    }
}

/// Where the line from the centre of `rect` to `other` leaves the box.
fn border(rect: &Bounds, other: Pt) -> Pt {
    let centre = [rect.x + rect.width / 2.0, rect.y + rect.height / 2.0];
    let [dx, dy] = [other[0] - centre[0], other[1] - centre[1]];
    let part = (rect.width / 2.0 / dx.abs()).min(rect.height / 2.0 / dy.abs());
    match part.is_finite() {
        true => [centre[0] + dx * part, centre[1] + dy * part],
        false => centre,
    }
}
