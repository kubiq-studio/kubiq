//! Orthogonal routes over a ranked graph.
//!
//! A layered engine such as Dagre says which rank each node is in, and where each edge passes each
//! rank. This module keeps those positions across the ranks and computes the rest: the distance
//! between two ranks, the ports on each box, and the tracks between two ranks on which the edges
//! change sides. A line passes a rank only where the engine kept a place for it, so no line crosses
//! a box.
//!
//! The work is done in **flow space**: `u` runs along the edges and `v` runs across them, for every
//! direction. The ends of an edge are `low` and `high` there, so an edge that closes a cycle needs
//! no case of its own.

use kubiq_archify::scene::Bounds;

use super::{Direction, End, Measured, Placed, PlacedEdge, Pt};

/// Inside a frame, between its line and its content.
const FRAME_PAD: f64 = 14.0;
/// Between a frame title and the content below it.
const TITLE_GAP: f64 = 8.0;
/// Between two boxes, along the edges, where nothing else needs room.
const RANK_GAP: f64 = 44.0;
/// The straight part of a line at a box. An arrowhead needs it.
const BOX_LEAD: f64 = 22.0;
/// The straight part of a line at a label plate.
const LABEL_LEAD: f64 = 8.0;
/// Between two tracks.
const TRACK: f64 = 11.0;
/// Between two ports of a box.
const PORT: f64 = 14.0;
/// From a corner of a box to its first port.
const CORNER: f64 = 10.0;
/// A sidestep smaller than this is removed.
const SNAP: f64 = 12.0;
/// Two lines that pass one rank stay at least this far apart.
const APART: f64 = 9.0;
/// How far a line from a box to itself goes out.
const LOOP_OUT: f64 = 20.0;
/// Between two lines from a box to itself, and between such a line and its label.
const LOOP_GAP: f64 = 6.0;

/// What the ranking engine places: a node and the room that it needs around its box.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// The box itself, along and across.
    pub size: [f64; 2],
    /// The reserved room, along and across. The box is in its centre.
    pub room: [f64; 2],
}

/// Where the ranking engine put a node: the rank as a coordinate along the edges, and the centre
/// across them.
pub type Spot = [f64; 2];

/// Where one edge passes the ranks.
#[derive(Clone, Debug, Default)]
pub struct Track {
    /// The end nodes. A group end stands on one of its nodes.
    pub ends: [usize; 2],
    /// `[u, v]` for every rank that the edge passes.
    pub stations: Vec<Spot>,
    pub label: Option<Spot>,
}

/// `[along, across]` of a size in the picture.
pub fn flow_size(direction: Direction, size: [f64; 2]) -> [f64; 2] {
    if direction.is_horizontal() {
        size
    } else {
        [size[1], size[0]]
    }
}

/// The padding of a frame in flow space: low and high along, low and high across.
fn frame_pads(direction: Direction, title: [f64; 2]) -> [f64; 4] {
    let top = FRAME_PAD + title[1] + TITLE_GAP - 4.0;
    match direction {
        Direction::Right | Direction::Left => [FRAME_PAD, FRAME_PAD, top, FRAME_PAD],
        Direction::Down => [top, FRAME_PAD, FRAME_PAD, FRAME_PAD],
        Direction::Up => [FRAME_PAD, top, FRAME_PAD, FRAME_PAD],
    }
}

/// How far the lines from node `node` to itself go out, one entry for each: the line and the end
/// of its label.
fn loops(graph: &Measured, node: usize) -> Vec<(usize, f64, f64)> {
    let mut out = 0.0;
    let mut found = Vec::new();
    for (index, edge) in graph.edges.iter().enumerate() {
        if edge.from != End::Node(node) || edge.to != End::Node(node) {
            continue;
        }
        let line = out + if found.is_empty() { LOOP_OUT } else { LOOP_GAP };
        let label = edge
            .label
            .map_or(0.0, |size| LOOP_GAP + flow_size(graph.direction, size)[1]);
        out = line + label;
        found.push((index, line, out));
    }
    found
}

/// The room that each node needs: its box, the lines to itself, and a share of a long frame title.
pub fn cells(graph: &Measured) -> Vec<Cell> {
    let mut cells: Vec<Cell> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let size = flow_size(graph.direction, [node.width, node.height]);
            let out = loops(graph, index).last().map_or(0.0, |l| l.2);
            Cell {
                size,
                room: [size[0], size[1] + 2.0 * out],
            }
        })
        .collect();
    let axis = if graph.direction.is_horizontal() {
        0
    } else {
        1
    };
    for (index, group) in graph.groups.iter().enumerate() {
        let widest = (0..cells.len())
            .filter(|node| holds(graph, index, graph.nodes[*node].group))
            .max_by(|a, b| cells[*a].room[axis].total_cmp(&cells[*b].room[axis]));
        if let Some(widest) = widest {
            let room = &mut cells[widest].room[axis];
            *room = room.max(group.title[0]);
        }
    }
    cells
}

/// Whether `group` is `inner` or one of its parents.
fn holds(graph: &Measured, group: usize, inner: Option<usize>) -> bool {
    let mut at = inner;
    while let Some(index) = at {
        if index == group {
            return true;
        }
        at = graph.groups[index].parent;
    }
    false
}

/// The node that stands for an end while the graph is ranked. For a group it is a node that no
/// edge of the group enters (for a target) or leaves (for a source).
pub fn stand_in(graph: &Measured, end: End, is_target: bool) -> Option<usize> {
    let group = match end {
        End::Node(node) => return Some(node),
        End::Group(group) => group,
    };
    let inside: Vec<usize> = (0..graph.nodes.len())
        .filter(|node| holds(graph, group, graph.nodes[*node].group))
        .collect();
    let free = |node: &usize| {
        !graph.edges.iter().any(|edge| {
            let (here, there) = if is_target {
                (edge.to, edge.from)
            } else {
                (edge.from, edge.to)
            };
            here == End::Node(*node)
                && here != there
                && matches!(there, End::Node(other) if inside.contains(&other))
        })
    };
    inside
        .iter()
        .copied()
        .find(free)
        .or(inside.first().copied())
}

/// One rank that holds a box or a label plate.
#[derive(Clone, Copy, Debug, Default)]
struct Rank {
    /// The rank as the engine names it.
    key: i64,
    boxes: bool,
    /// The extent along the edges.
    depth: f64,
    start: f64,
}

impl Rank {
    fn end(&self) -> f64 {
        self.start + self.depth
    }
    fn centre(&self) -> f64 {
        self.start + self.depth / 2.0
    }
    fn lead(&self) -> f64 {
        if self.boxes { BOX_LEAD } else { LABEL_LEAD }
    }
}

/// One edge in flow space.
struct Route {
    edge: usize,
    /// The node and its rank at the low end and at the high end.
    low: (usize, usize),
    high: (usize, usize),
    /// The source is at the high end.
    flipped: bool,
    /// The place across the edges at each rank from `low` to `high`, both included. The first and
    /// the last one are ports.
    at: Vec<f64>,
    /// The rank of the label plate.
    label: Option<usize>,
}

fn key(u: f64) -> i64 {
    (u * 16.0).round() as i64
}

/// Turn the ranks of an engine into boxes, frames and routes.
pub fn place(
    graph: &Measured,
    cells: &[Cell],
    spots: &[Spot],
    tracks: &[Option<Track>],
) -> Result<Placed, String> {
    let mirrored = mirror(spots, tracks);
    let (spots, tracks) = match &mirrored {
        Some((spots, tracks)) => (spots.as_slice(), tracks.as_slice()),
        None => (spots, tracks),
    };
    let mut ranks = ranks(graph, cells, spots, tracks);
    let rank_of = |u: f64| ranks.binary_search_by_key(&key(u), |rank| rank.key).ok();
    let node_rank: Vec<usize> = spots
        .iter()
        .map(|spot| rank_of(spot[0]).ok_or("a node has no rank"))
        .collect::<Result<_, _>>()?;

    let mut routes = Vec::new();
    for (edge, track) in tracks.iter().enumerate() {
        let Some(track) = track else { continue };
        let [from, to] = track.ends;
        let flipped = node_rank[from] > node_rank[to];
        let (low, high) = if flipped { (to, from) } else { (from, to) };
        let (first, last) = (node_rank[low], node_rank[high]);
        if first == last {
            return Err("two ends of an edge are in one rank".into());
        }
        let at = (first..=last)
            .map(|rank| {
                if rank == first {
                    spots[low][1]
                } else if rank == last {
                    spots[high][1]
                } else {
                    passes(track, ranks[rank].key, spots[low], spots[high])
                }
            })
            .collect();
        routes.push(Route {
            edge,
            low: (low, first),
            high: (high, last),
            flipped,
            at,
            label: track.label.and_then(|spot| rank_of(spot[0])),
        });
    }
    ports(&mut routes, cells, spots);

    let across = frames_across(graph, cells, spots, &routes, &node_rank);
    let along = frames_along(graph, &node_rank);
    let jogs = space(graph, &mut ranks, &routes, &along);

    let map = |p: Pt| match graph.direction {
        Direction::Right => p,
        Direction::Left => [-p[0], p[1]],
        Direction::Down => [p[1], p[0]],
        Direction::Up => [p[1], -p[0]],
    };
    let boxed = |low: Pt, high: Pt| {
        let (a, b) = (map(low), map(high));
        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
        Bounds::new(x, y, (a[0] - b[0]).abs(), (a[1] - b[1]).abs())
    };

    let mut placed = Placed {
        nodes: Vec::with_capacity(cells.len()),
        groups: Vec::with_capacity(graph.groups.len()),
        edges: vec![PlacedEdge::default(); graph.edges.len()],
    };
    for (node, cell) in cells.iter().enumerate() {
        let (u, v) = (ranks[node_rank[node]].centre(), spots[node][1]);
        let [du, dv] = [cell.size[0] / 2.0, cell.size[1] / 2.0];
        placed.nodes.push(boxed([u - du, v - dv], [u + du, v + dv]));
        for (edge, line, end) in loops(graph, node) {
            let (reach, side) = ((du * 0.5).min(14.0), v + dv);
            placed.edges[edge] = PlacedEdge {
                points: [
                    [u - reach, side],
                    [u - reach, side + line],
                    [u + reach, side + line],
                    [u + reach, side],
                ]
                .map(map)
                .to_vec(),
                label: graph.edges[edge]
                    .label
                    .map(|_| map([u, side + (line + LOOP_GAP + end) / 2.0])),
            };
        }
    }
    for (group, across) in across.iter().enumerate() {
        let along = &along[group];
        placed.groups.push(boxed(
            [ranks[along.first].start - along.low, across[0]],
            [ranks[along.last].end() + along.high, across[1]],
        ));
    }
    for (index, route) in routes.iter().enumerate() {
        let half = |node: usize| cells[node].size[0] / 2.0;
        let (first, last) = (route.low.1, route.high.1);
        let mut points = vec![[ranks[first].centre() + half(route.low.0), route.at[0]]];
        for (step, pair) in route.at.windows(2).enumerate() {
            if let Some(u) = jogs[first + step].iter().find(|(r, _)| *r == index) {
                points.push([u.1, pair[0]]);
                points.push([u.1, pair[1]]);
            }
        }
        points.push([
            ranks[last].centre() - half(route.high.0),
            route.at[route.at.len() - 1],
        ]);
        if route.flipped {
            points.reverse();
        }
        let mut points: Vec<Pt> = points.into_iter().map(map).collect();
        let edge = &graph.edges[route.edge];
        if let End::Group(group) = edge.to {
            clip(&mut points, &placed.groups[group]);
        }
        if let End::Group(group) = edge.from {
            points.reverse();
            clip(&mut points, &placed.groups[group]);
            points.reverse();
        }
        let label = edge.label.map(|size| {
            let at = route
                .label
                .map(|rank| map([ranks[rank].centre(), route.at[rank - first]]));
            at.filter(|at| on_route(&points, *at))
                .unwrap_or_else(|| longest_middle(&points, size))
        });
        placed.edges[route.edge] = PlacedEdge { points, label };
    }
    Ok(placed)
}

/// The other side first, if that keeps more nodes of one rank in the order of the source. An engine
/// has no reason to prefer one of the two sides, but a reader has.
fn mirror(spots: &[Spot], tracks: &[Option<Track>]) -> Option<(Vec<Spot>, Vec<Option<Track>>)> {
    let mut order = 0i64;
    for (index, a) in spots.iter().enumerate() {
        for b in &spots[index + 1..] {
            if key(a[0]) == key(b[0]) {
                order += if a[1] <= b[1] { 1 } else { -1 };
            }
        }
    }
    if order >= 0 {
        return None;
    }
    let turn = |spot: &Spot| [spot[0], -spot[1]];
    let tracks = tracks.iter().map(|track| {
        track.as_ref().map(|track| Track {
            ends: track.ends,
            stations: track.stations.iter().map(turn).collect(),
            label: track.label.as_ref().map(turn),
        })
    });
    Some((spots.iter().map(turn).collect(), tracks.collect()))
}

/// The ranks that hold something, in order.
fn ranks(graph: &Measured, cells: &[Cell], spots: &[Spot], tracks: &[Option<Track>]) -> Vec<Rank> {
    let mut ranks: Vec<Rank> = Vec::new();
    let mut add = |u: f64, depth: f64, boxes: bool| {
        let at = ranks.binary_search_by_key(&key(u), |rank| rank.key);
        let at = at.unwrap_or_else(|at| {
            let rank = Rank {
                key: key(u),
                ..Rank::default()
            };
            ranks.insert(at, rank);
            at
        });
        ranks[at].depth = ranks[at].depth.max(depth);
        ranks[at].boxes |= boxes;
    };
    for (cell, spot) in cells.iter().zip(spots) {
        add(spot[0], cell.room[0], true);
    }
    for (edge, track) in graph.edges.iter().zip(tracks) {
        if let (Some(size), Some(at)) = (edge.label, track.as_ref().and_then(|t| t.label)) {
            add(at[0], flow_size(graph.direction, size)[0], false);
        }
    }
    ranks
}

/// Where an edge passes the rank `rank`. An engine that skipped it gives a place on the line
/// between the neighbours.
fn passes(track: &Track, rank: i64, low: Spot, high: Spot) -> f64 {
    let (mut before, mut after) = (low, high);
    for station in track.label.iter().chain(&track.stations) {
        let at = key(station[0]);
        if at == rank {
            return station[1];
        }
        if at < rank && station[0] > before[0] {
            before = *station;
        } else if at > rank && station[0] < after[0] {
            after = *station;
        }
    }
    let part = (rank as f64 / 16.0 - before[0]) / (after[0] - before[0]).max(1.0);
    before[1] + (after[1] - before[1]) * part
}

/// Give every edge its port on both boxes. An edge that can run straight gets the port that lets
/// it, and the other edges of that side go around it.
fn ports(routes: &mut [Route], cells: &[Cell], spots: &[Spot]) {
    let span = |node: usize| {
        let half = (cells[node].size[1] / 2.0 - CORNER).max(0.0);
        (spots[node][1] - half, spots[node][1] + half)
    };
    // One list for each side of each box: the route, and what it wants there.
    let mut sides: Vec<[Vec<usize>; 2]> = vec![Default::default(); cells.len()];
    for (index, route) in routes.iter().enumerate() {
        sides[route.low.0][1].push(index);
        sides[route.high.0][0].push(index);
    }
    let mut set: Vec<(usize, bool, f64)> = Vec::new();
    for (node, sides) in sides.iter_mut().enumerate() {
        let (lo, hi) = span(node);
        for (side, at_low_end) in sides.iter_mut().zip([false, true]) {
            let next = |index: &usize| {
                let at = &routes[*index].at;
                if at_low_end { at[1] } else { at[at.len() - 2] }
            };
            side.sort_by(|a, b| next(a).total_cmp(&next(b)).then(a.cmp(b)));
            let wants: Vec<Option<f64>> = side
                .iter()
                .map(|index| {
                    let route = &routes[*index];
                    if route.at.len() > 2 {
                        return Some(next(index)).filter(|v| (lo..=hi).contains(v));
                    }
                    let (a, b) = (span(route.low.0), span(route.high.0));
                    let (from, to) = (a.0.max(b.0), a.1.min(b.1));
                    let middle = (route.at[0] + route.at[1]) / 2.0;
                    (from <= to).then(|| middle.clamp(from, to))
                })
                .collect();
            let given = spread(&wants, lo, hi);
            set.extend(side.iter().zip(given).map(|(i, v)| (*i, at_low_end, v)));
        }
    }
    for (index, at_low_end, v) in set {
        let at = &mut routes[index].at;
        let place = if at_low_end { 0 } else { at.len() - 1 };
        at[place] = v;
    }
    straighten(routes);
    for index in 0..routes.len() {
        let last = routes[index].at.len() - 1;
        let (a, b) = (routes[index].at[last - 1], routes[index].at[last]);
        if a == b || (a - b).abs() >= SNAP {
            continue;
        }
        let free = |node: usize, low_end: bool, v: f64| {
            let (lo, hi) = span(node);
            (lo..=hi).contains(&v)
                && sides[node][usize::from(low_end)].iter().all(|other| {
                    let at = &routes[*other].at;
                    let port = if low_end { at[0] } else { at[at.len() - 1] };
                    *other == index || (port - v).abs() >= PORT * 0.6
                })
        };
        if free(routes[index].high.0, false, a) {
            routes[index].at[last] = a;
        } else if last == 1 && free(routes[index].low.0, true, b) {
            routes[index].at[0] = b;
        }
    }
}

/// A small sidestep reads as a mistake. So a passed rank takes the place of its neighbour, where
/// no other line is near.
fn straighten(routes: &mut [Route]) {
    let mut passing: Vec<Vec<(usize, usize)>> = Vec::new();
    for (index, route) in routes.iter().enumerate() {
        for step in 1..route.at.len() - 1 {
            let rank = route.low.1 + step;
            if passing.len() <= rank {
                passing.resize(rank + 1, Vec::new());
            }
            passing[rank].push((index, step));
        }
    }
    for index in 0..routes.len() {
        let last = routes[index].at.len() - 1;
        let first = routes[index].low.1;
        let free = |routes: &[Route], step: usize, v: f64| {
            passing[first + step].iter().all(|(other, step)| {
                *other == index || (routes[*other].at[*step] - v).abs() >= APART
            })
        };
        let forward = (1..last).map(|step| (step, step - 1));
        let back = (1..last).rev().map(|step| (step, step + 1));
        // The second pass starts at the high port, and stops at the first real sidestep.
        for (step, beside) in forward {
            let v = routes[index].at[beside];
            if (routes[index].at[step] - v).abs() < SNAP && free(routes, step, v) {
                routes[index].at[step] = v;
            }
        }
        for (step, beside) in back {
            let (v, own) = (routes[index].at[beside], routes[index].at[step]);
            // A line that is straight from here to the low port stays so.
            let whole = routes[index].at[..step].iter().all(|at| *at == own);
            if (own - v).abs() >= SNAP || whole || !free(routes, step, v) {
                break;
            }
            routes[index].at[step] = v;
        }
    }
}

/// Places for the ports of one side, in order, at least one step apart and inside `lo..=hi`. A
/// port with a wish gets it where that is possible.
fn spread(wants: &[Option<f64>], lo: f64, hi: f64) -> Vec<f64> {
    let count = wants.len();
    if count == 0 {
        return Vec::new();
    }
    let step = PORT.min((hi - lo) / (count.max(2) - 1) as f64);
    let first = wants.iter().position(Option::is_some);
    let wish = |index: usize| -> f64 {
        if let Some(v) = wants[index] {
            return v;
        }
        let before = (0..index).rev().find_map(|i| Some((i, wants[i]?)));
        let after = (index..count).find_map(|i| Some((i, wants[i]?)));
        match (before, after) {
            (Some((i, a)), Some((j, b))) => a + (b - a) * (index - i) as f64 / (j - i) as f64,
            (Some((i, a)), None) => a + (index - i) as f64 * step,
            (None, Some((j, b))) => b - (j - index) as f64 * step,
            (None, None) => (lo + hi) / 2.0 + (index as f64 - (count - 1) as f64 / 2.0) * step,
        }
    };
    if first.is_none() {
        return (0..count).map(wish).collect();
    }
    // Pool the neighbours that are too near, so that the sum of the moves stays small.
    let mut pools: Vec<(f64, f64, usize)> = Vec::new();
    for (index, want) in wants.iter().enumerate() {
        let weight = if want.is_some() { 8.0 } else { 1.0 };
        pools.push((wish(index) - index as f64 * step, weight, 1));
        while let [.., a, b] = pools.as_slice() {
            if a.0 <= b.0 {
                break;
            }
            let weight = a.1 + b.1;
            let merged = ((a.0 * a.1 + b.0 * b.1) / weight, weight, a.2 + b.2);
            pools.truncate(pools.len() - 2);
            pools.push(merged);
        }
    }
    let top = (hi - (count - 1) as f64 * step).max(lo);
    pools
        .iter()
        .flat_map(|pool| std::iter::repeat_n(pool.0.clamp(lo, top), pool.2))
        .enumerate()
        .map(|(index, base)| base + index as f64 * step)
        .collect()
}

/// A frame along the edges: its ranks, and how far its lines are from them.
#[derive(Clone, Copy, Debug)]
struct Along {
    first: usize,
    last: usize,
    low: f64,
    high: f64,
}

/// The groups with every child before its parent.
fn inner_first(graph: &Measured) -> Vec<usize> {
    let depth = |group: usize| {
        std::iter::successors(graph.groups[group].parent, |at| graph.groups[*at].parent).count()
    };
    let mut order: Vec<usize> = (0..graph.groups.len()).collect();
    order.sort_by_key(|group| std::cmp::Reverse(depth(*group)));
    order
}

fn frames_along(graph: &Measured, node_rank: &[usize]) -> Vec<Along> {
    let mut frames = vec![
        Along {
            first: usize::MAX,
            last: 0,
            low: 0.0,
            high: 0.0
        };
        graph.groups.len()
    ];
    for (node, rank) in graph.nodes.iter().zip(node_rank) {
        if let Some(group) = node.group {
            frames[group].first = frames[group].first.min(*rank);
            frames[group].last = frames[group].last.max(*rank);
        }
    }
    for group in inner_first(graph) {
        let children = |frames: &[Along]| -> Vec<Along> {
            (0..graph.groups.len())
                .filter(|child| graph.groups[*child].parent == Some(group))
                .map(|child| frames[child])
                .collect()
        };
        let children = children(&frames);
        let frame = &mut frames[group];
        for child in &children {
            frame.first = frame.first.min(child.first);
            frame.last = frame.last.max(child.last);
        }
        let pads = frame_pads(graph.direction, graph.groups[group].title);
        let deepest = |on: fn(&Along) -> (usize, f64), rank: usize| {
            children
                .iter()
                .map(on)
                .filter(|(at, _)| *at == rank)
                .fold(0.0, |most: f64, (_, pad)| most.max(pad))
        };
        frame.low = pads[0] + deepest(|c| (c.first, c.low), frame.first);
        frame.high = pads[1] + deepest(|c| (c.last, c.high), frame.last);
    }
    // A group without a node cannot occur. A frame with no rank must still not break the caller.
    for frame in &mut frames {
        frame.first = frame.first.min(frame.last);
    }
    frames
}

fn frames_across(
    graph: &Measured,
    cells: &[Cell],
    spots: &[Spot],
    routes: &[Route],
    node_rank: &[usize],
) -> Vec<[f64; 2]> {
    let mut frames = vec![[f64::MAX, f64::MIN]; graph.groups.len()];
    let grow = |frame: &mut [f64; 2], low: f64, high: f64| {
        frame[0] = frame[0].min(low);
        frame[1] = frame[1].max(high);
    };
    for (node, cell) in cells.iter().enumerate() {
        if let Some(group) = graph.nodes[node].group {
            let (v, half) = (spots[node][1], cell.room[1] / 2.0);
            grow(&mut frames[group], v - half, v + half);
        }
    }
    // An edge between two nodes of a group, with its label, stays inside the frame.
    for route in routes {
        let edge = &graph.edges[route.edge];
        let (End::Node(from), End::Node(to)) = (edge.from, edge.to) else {
            continue;
        };
        let mut shared = graph.nodes[from].group;
        while let Some(group) = shared {
            if holds(graph, group, graph.nodes[to].group) {
                break;
            }
            shared = graph.groups[group].parent;
        }
        let Some(group) = shared else { continue };
        for (step, v) in route.at.iter().enumerate() {
            let rank = node_rank[route.low.0] + step;
            let half = edge
                .label
                .filter(|_| route.label == Some(rank))
                .map_or(0.0, |size| flow_size(graph.direction, size)[1] / 2.0);
            grow(&mut frames[group], v - half, v + half);
        }
    }
    for group in inner_first(graph) {
        let pads = frame_pads(graph.direction, graph.groups[group].title);
        let [low, high] = &mut frames[group];
        *low -= pads[2];
        *high += pads[3];
        let (low, high) = (*low, *high);
        if let Some(parent) = graph.groups[group].parent {
            grow(&mut frames[parent], low, high);
        }
    }
    frames
}

/// Give every rank its place along the edges, and every change of side its track. The answer has
/// one list for each gap between two ranks: the route and the place of its track.
fn space(
    graph: &Measured,
    ranks: &mut [Rank],
    routes: &[Route],
    frames: &[Along],
) -> Vec<Vec<(usize, f64)>> {
    let mut gaps = Vec::with_capacity(ranks.len());
    let mut at = 0.0;
    for rank in 0..ranks.len() {
        ranks[rank].start = at;
        if rank + 1 == ranks.len() {
            break;
        }
        let deepest = |pads: &mut dyn Iterator<Item = f64>| pads.fold(0.0, f64::max);
        let closing = deepest(&mut frames.iter().filter(|f| f.last == rank).map(|f| f.high));
        let opening = deepest(&mut frames.iter().filter(|f| f.first == rank + 1).map(|f| f.low));
        let (tracks, count) = assign(routes, rank);
        let (here, next) = (ranks[rank], ranks[rank + 1]);
        let least = match (here.boxes, next.boxes) {
            (true, true) if graph.edges.is_empty() => RANK_GAP / 2.0,
            (true, true) => RANK_GAP,
            (false, false) => 2.0 * LABEL_LEAD,
            _ => BOX_LEAD + 2.0,
        };
        let used = count.saturating_sub(1) as f64 * TRACK;
        let wanted = here.lead() + used + next.lead();
        let core = if count == 0 { least } else { wanted.max(least) };
        let first = here.end() + closing + here.lead() + (core - wanted) / 2.0;
        gaps.push(
            tracks
                .into_iter()
                .map(|(route, track)| (route, first + track as f64 * TRACK))
                .collect(),
        );
        at = here.end() + closing + core + opening;
    }
    gaps
}

/// The tracks of the gap after `rank`, and how many there are. The order keeps the crossings few.
fn assign(routes: &[Route], rank: usize) -> (Vec<(usize, usize)>, usize) {
    struct Jog {
        route: usize,
        a: f64,
        b: f64,
        track: usize,
    }
    let mut jogs: Vec<Jog> = routes
        .iter()
        .enumerate()
        .filter(|(_, route)| route.low.1 <= rank && rank < route.high.1)
        .map(|(index, route)| {
            let step = rank - route.low.1;
            Jog {
                route: index,
                a: route.at[step],
                b: route.at[step + 1],
                track: 0,
            }
        })
        .filter(|jog| (jog.a - jog.b).abs() > 0.5)
        .collect();
    let within = |v: f64, jog: &Jog| v > jog.a.min(jog.b) && v < jog.a.max(jog.b);
    // The crossings with `i` on a track before `j`. Two lines on top of each other count more.
    let cost = |i: &Jog, j: &Jog| {
        u32::from(within(i.b, j))
            + u32::from(within(j.a, i))
            + if (i.b - j.a).abs() < 4.0 { 5 } else { 0 }
    };
    jogs.sort_by(|i, j| {
        let key = |jog: &Jog| if jog.b > jog.a { -jog.a } else { jog.a };
        key(i).total_cmp(&key(j))
    });
    for _ in 0..jogs.len() {
        let mut moved = false;
        for at in 1..jogs.len() {
            if cost(&jogs[at], &jogs[at - 1]) < cost(&jogs[at - 1], &jogs[at]) {
                jogs.swap(at - 1, at);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let mut count = 0;
    for at in 0..jogs.len() {
        let (low, high) = (jogs[at].a.min(jogs[at].b), jogs[at].a.max(jogs[at].b));
        let track = jogs[..at]
            .iter()
            .filter(|other| {
                other.a.min(other.b) < high + TRACK && other.a.max(other.b) > low - TRACK
            })
            .map(|other| other.track + 1)
            .max()
            .unwrap_or(0);
        jogs[at].track = track;
        count = count.max(track + 1);
    }
    (
        jogs.iter().map(|jog| (jog.route, jog.track)).collect(),
        count,
    )
}

/// Stop a route at the frame of the group that it ends in.
fn clip(points: &mut Vec<Pt>, frame: &Bounds) {
    let inside = |p: Pt| frame.contains(p, 0.0);
    let Some(at) = points.iter().position(|p| inside(*p)).filter(|at| *at > 0) else {
        return;
    };
    let (out, into) = (points[at - 1], points[at]);
    let mut part: f64 = 0.0;
    for axis in 0..2 {
        let (low, size) = [(frame.x, frame.width), (frame.y, frame.height)][axis];
        let run = into[axis] - out[axis];
        if out[axis] < low {
            part = part.max((low - out[axis]) / run);
        } else if out[axis] > low + size {
            part = part.max((low + size - out[axis]) / run);
        }
    }
    points.truncate(at);
    points.push([
        out[0] + (into[0] - out[0]) * part,
        out[1] + (into[1] - out[1]) * part,
    ]);
}

fn on_route(points: &[Pt], at: Pt) -> bool {
    points
        .windows(2)
        .any(|w| kubiq_archify::geom::point_segment_distance(at, w[0], w[1]) < 1.0)
}

/// The middle of the longest part of a route that a label plate fits on.
fn longest_middle(points: &[Pt], size: [f64; 2]) -> Pt {
    points
        .windows(2)
        .max_by(|a, b| {
            let room = |w: &[Pt]| {
                let (dx, dy) = ((w[0][0] - w[1][0]).abs(), (w[0][1] - w[1][1]).abs());
                (dx - size[0]).max(dy - size[1])
            };
            room(a).total_cmp(&room(b))
        })
        .map_or([0.0, 0.0], |w| {
            [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0]
        })
}
