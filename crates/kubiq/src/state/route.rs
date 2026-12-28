//! Connectors routed through the gaps between boxes.
//!
//! A connector joins the box that spawned something to the box it spawned. The plain one is a
//! curve from the bottom of the first to the top of the second, and it is right whenever nothing
//! is in its way. When a box is in its way — a card between the two, a delegate in front of the
//! one it is going to, a target beside or above its source — the connector runs through the gaps
//! instead: straight runs along the edges of the boxes, [`CLEAR`] off them, with round corners.
//!
//! Everything here is plain geometry at 100% zoom. The answer is the points to draw a line
//! through, so the painter needs no rule of its own.

use std::cell::RefCell;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{Hash, Hasher};

/// A rectangle at 100% zoom: `(x, y, w, h)`.
pub type Rect = (f32, f32, f32, f32);

/// How far a routed connector stays from a box. Half the gap between two delegates, so a
/// connector fits between them.
pub const CLEAR: f32 = 6.0;
/// The radius of a routed connector's corners.
pub const CORNER: f32 = 9.0;
/// What one corner costs, in points of length. It keeps a route from taking a staircase.
const BEND: f32 = 36.0;
/// What leaving or entering a box by its side costs. Bottom to top is the way a connector reads.
const SIDE: f32 = 24.0;
/// How far round the two boxes a route may go.
const REACH: f32 = 96.0;
/// How many pieces the plain curve is drawn in.
const STEPS: usize = 24;

fn holds(rect: Rect, at: (f32, f32), grow: f32) -> bool {
    at.0 > rect.0 - grow
        && at.0 < rect.0 + rect.2 + grow
        && at.1 > rect.1 - grow
        && at.1 < rect.1 + rect.3 + grow
}

/// The plain connector: one curve from the bottom centre of `from` to the top centre of `to`,
/// leaving downward and arriving from above.
pub fn curve(from: Rect, to: Rect) -> Vec<(f32, f32)> {
    let a = (from.0 + from.2 / 2.0, from.1 + from.3);
    let b = (to.0 + to.2 / 2.0, to.1);
    // A short drop takes a short pull, so the curve stays in the gap it has.
    let lift = ((b.1 - a.1).abs() * 0.5).clamp(4.0, 90.0);
    let (c1, c2) = ((a.0, a.1 + lift), (b.0, b.1 - lift));
    (0..=STEPS)
        .map(|step| {
            let t = step as f32 / STEPS as f32;
            let u = 1.0 - t;
            let cubic = |p0: f32, p1: f32, p2: f32, p3: f32| {
                u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
            };
            (cubic(a.0, c1.0, c2.0, b.0), cubic(a.1, c1.1, c2.1, b.1))
        })
        .collect()
}

/// Whether the straight run from `a` to `b` passes through the inside of `rect`.
fn cuts(a: (f32, f32), b: (f32, f32), rect: Rect) -> bool {
    // The part of the run inside the slab of each axis, as a range of the run's own 0..1.
    let (mut enter, mut leave) = (0.0f32, 1.0f32);
    for (from, by, lo, hi) in [
        (a.0, b.0 - a.0, rect.0 + 1.0, rect.0 + rect.2 - 1.0),
        (a.1, b.1 - a.1, rect.1 + 1.0, rect.1 + rect.3 - 1.0),
    ] {
        if by.abs() < 1e-6 {
            if from <= lo || from >= hi {
                return false;
            }
            continue;
        }
        let (t0, t1) = ((lo - from) / by, (hi - from) / by);
        enter = enter.max(t0.min(t1));
        leave = leave.min(t0.max(t1));
    }
    enter < leave
}

/// Whether a line through `points` runs across one of `blocks`. A line that only touches the
/// edge of a block does not.
pub fn crosses(points: &[(f32, f32)], blocks: &[Rect]) -> bool {
    points
        .windows(2)
        .any(|pair| blocks.iter().any(|block| cuts(pair[0], pair[1], *block)))
}

/// The points of the connector from `from` to `to`, clear of every one of `blocks`.
///
/// `blocks` are the other boxes on the canvas. The two ends do not have to be in it. The plain
/// [`curve`] is the answer where it is clear. Otherwise the answer is the shortest route with the
/// fewest corners through the gaps, which may leave `from` by a side and enter `to` by a side.
/// Where the boxes leave no gap at all, the answer is the plain curve again.
pub fn route(from: Rect, to: Rect, blocks: &[Rect]) -> Vec<(f32, f32)> {
    let plain = curve(from, to);
    let ends = [from, to];
    let below = to.1 >= from.1 + from.3 + 2.0;
    if below && !crosses(&plain, blocks) && !crosses(&plain, &ends) {
        return plain;
    }
    turns(from, to, blocks).unwrap_or(plain)
}

/// One step of the search, ordered so the heap gives the cheapest first.
#[derive(PartialEq)]
struct Reached {
    cost: f32,
    node: usize,
    level: bool,
}

impl Eq for Reached {}

impl Ord for Reached {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then(other.node.cmp(&self.node))
            .then(other.level.cmp(&self.level))
    }
}

impl PartialOrd for Reached {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// The route along the edges of the boxes, or `None` where there is no way through.
fn turns(from: Rect, to: Rect, blocks: &[Rect]) -> Option<Vec<(f32, f32)>> {
    // Only the boxes near the two ends matter, and the route stays inside the same region.
    let x0 = from.0.min(to.0) - REACH;
    let y0 = from.1.min(to.1) - REACH;
    let x1 = (from.0 + from.2).max(to.0 + to.2) + REACH;
    let y1 = (from.1 + from.3).max(to.1 + to.3) + REACH;
    let mut walls: Vec<Rect> = vec![from, to];
    walls.extend(blocks.iter().copied().filter(|block| {
        *block != from
            && *block != to
            && block.0 < x1
            && block.0 + block.2 > x0
            && block.1 < y1
            && block.1 + block.3 > y0
    }));

    // The lines a route may run along: a clearance off every edge, and the centres of the ends.
    let (from_mid, to_mid) = (
        (from.0 + from.2 / 2.0, from.1 + from.3 / 2.0),
        (to.0 + to.2 / 2.0, to.1 + to.3 / 2.0),
    );
    let mut xs = vec![from_mid.0, to_mid.0];
    let mut ys = vec![from_mid.1, to_mid.1];
    for wall in &walls {
        xs.extend([wall.0 - CLEAR, wall.0 + wall.2 + CLEAR]);
        ys.extend([wall.1 - CLEAR, wall.1 + wall.3 + CLEAR]);
    }
    for (lines, lo, hi) in [(&mut xs, x0, x1), (&mut ys, y0, y1)] {
        lines.retain(|line| *line >= lo && *line <= hi);
        lines.sort_by(|a, b| a.total_cmp(b));
        lines.dedup_by(|b, a| (*b - *a).abs() < 0.5);
    }
    let (wide, tall) = (xs.len(), ys.len());
    let col = |x: f32| xs.iter().position(|line| (*line - x).abs() < 0.5);
    let row = |y: f32| ys.iter().position(|line| (*line - y).abs() < 0.5);
    let at = |node: usize| (xs[node % wide], ys[node / wide]);
    let open = |point: (f32, f32)| !walls.iter().any(|wall| holds(*wall, point, CLEAR - 0.5));

    // Where a route may start and end: a clearance off the bottom or a side of `from`, and off the
    // top or a side of `to`. Each is a node, the point on the box it stands for, whether the run
    // into the box is level, and what taking it costs.
    type Port = (usize, (f32, f32), bool, f32);
    let port = |x: f32, y: f32, on: (f32, f32), level: bool, cost: f32| -> Option<Port> {
        let node = row(y)? * wide + col(x)?;
        open(at(node)).then_some((node, on, level, cost))
    };
    let starts: Vec<Port> = [
        port(
            from_mid.0,
            from.1 + from.3 + CLEAR,
            (from_mid.0, from.1 + from.3),
            false,
            0.0,
        ),
        port(from.0 - CLEAR, from_mid.1, (from.0, from_mid.1), true, SIDE),
        port(
            from.0 + from.2 + CLEAR,
            from_mid.1,
            (from.0 + from.2, from_mid.1),
            true,
            SIDE,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    let goals: Vec<Port> = [
        port(to_mid.0, to.1 - CLEAR, (to_mid.0, to.1), false, 0.0),
        port(to.0 - CLEAR, to_mid.1, (to.0, to_mid.1), true, SIDE),
        port(
            to.0 + to.2 + CLEAR,
            to_mid.1,
            (to.0 + to.2, to_mid.1),
            true,
            SIDE,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    if starts.is_empty() || goals.is_empty() {
        return None;
    }

    // The cheapest way to every node, arriving level or upright.
    let slot = |node: usize, level: bool| node * 2 + usize::from(level);
    let mut best = vec![f32::INFINITY; wide * tall * 2];
    let mut came: Vec<usize> = vec![usize::MAX; wide * tall * 2];
    let mut heap = BinaryHeap::new();
    for (node, _, level, cost) in &starts {
        best[slot(*node, *level)] = *cost;
        heap.push(Reached {
            cost: *cost,
            node: *node,
            level: *level,
        });
    }
    let mut end: Option<(f32, usize, &Port)> = None;
    while let Some(Reached { cost, node, level }) = heap.pop() {
        if cost > best[slot(node, level)] {
            continue;
        }
        if end.as_ref().is_some_and(|(held, _, _)| cost >= *held) {
            break;
        }
        for goal in &goals {
            if goal.0 == node {
                let total = cost + goal.3 + if goal.2 == level { 0.0 } else { BEND };
                if end.as_ref().is_none_or(|(held, _, _)| total < *held) {
                    end = Some((total, slot(node, level), goal));
                }
            }
        }
        let (x, y) = (node % wide, node / wide);
        let here = at(node);
        let mut step = |next: usize, run: bool| {
            let there = at(next);
            let mid = ((here.0 + there.0) / 2.0, (here.1 + there.1) / 2.0);
            if !open(mid) || !open(there) {
                return;
            }
            let far = (there.0 - here.0).abs() + (there.1 - here.1).abs();
            let total = cost + far + if run == level { 0.0 } else { BEND };
            if total < best[slot(next, run)] {
                best[slot(next, run)] = total;
                came[slot(next, run)] = slot(node, level);
                heap.push(Reached {
                    cost: total,
                    node: next,
                    level: run,
                });
            }
        };
        if x > 0 {
            step(node - 1, true);
        }
        if x + 1 < wide {
            step(node + 1, true);
        }
        if y > 0 {
            step(node - wide, false);
        }
        if y + 1 < tall {
            step(node + wide, false);
        }
    }

    let (_, mut walk, goal) = end?;
    let mut points = vec![goal.1];
    let first = loop {
        points.push(at(walk / 2));
        if came[walk] == usize::MAX {
            break walk / 2;
        }
        walk = came[walk];
    };
    let start = starts.iter().find(|start| start.0 == first)?;
    points.push(start.1);
    points.reverse();
    Some(rounded(&straightened(&points)))
}

/// The same line without the points that sit on a straight run.
fn straightened(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(points.len());
    for &point in points {
        if out.last().is_some_and(|last| *last == point) {
            continue;
        }
        while out.len() >= 2 {
            let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
            let level = (a.1 - b.1).abs() < 0.01 && (b.1 - point.1).abs() < 0.01;
            let upright = (a.0 - b.0).abs() < 0.01 && (b.0 - point.0).abs() < 0.01;
            if level || upright {
                out.pop();
            } else {
                break;
            }
        }
        out.push(point);
    }
    out
}

/// The same line with every corner cut by a small arc.
fn rounded(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut out = vec![points[0]];
    for trio in points.windows(3) {
        let (a, b, c) = (trio[0], trio[1], trio[2]);
        let (into, away) = ((b.0 - a.0).hypot(b.1 - a.1), (c.0 - b.0).hypot(c.1 - b.1));
        let cut = CORNER.min(into / 2.0).min(away / 2.0);
        if cut < 0.5 {
            out.push(b);
            continue;
        }
        let before = (
            b.0 + (a.0 - b.0) * cut / into,
            b.1 + (a.1 - b.1) * cut / into,
        );
        let after = (
            b.0 + (c.0 - b.0) * cut / away,
            b.1 + (c.1 - b.1) * cut / away,
        );
        for step in 0..=4 {
            let t = step as f32 / 4.0;
            let u = 1.0 - t;
            out.push((
                u * u * before.0 + 2.0 * u * t * b.0 + t * t * after.0,
                u * u * before.1 + 2.0 * u * t * b.1 + t * t * after.1,
            ));
        }
    }
    out.push(points[points.len() - 1]);
    out
}

/// How many routes the memo holds before it is emptied.
const MEMO_ROOM: usize = 4096;

thread_local! {
    /// The routes worked out so far, by the boxes they were worked out for, as offsets from the
    /// corner of the first box. A canvas draws the same routes every frame, and a route that only
    /// moved with its boxes is the same route.
    static MEMO: RefCell<HashMap<u64, Vec<(f32, f32)>>> = RefCell::new(HashMap::new());
}

/// [`route`], remembered. The same boxes at the same places against each other answer from the
/// memo, wherever on the canvas they are, so a canvas pays for a route once and not every frame.
pub fn routed(from: Rect, to: Rect, blocks: &[Rect]) -> Vec<(f32, f32)> {
    // Only the boxes a route can meet are part of the question.
    let x0 = from.0.min(to.0) - REACH;
    let y0 = from.1.min(to.1) - REACH;
    let x1 = (from.0 + from.2).max(to.0 + to.2) + REACH;
    let y1 = (from.1 + from.3).max(to.1 + to.3) + REACH;
    let near: Vec<Rect> = blocks
        .iter()
        .copied()
        .filter(|b| b.0 < x1 && b.0 + b.2 > x0 && b.1 < y1 && b.1 + b.3 > y0)
        .collect();

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let grain = |value: f32| (value * 4.0).round() as i64;
    for value in [from.2, from.3, to.0 - from.0, to.1 - from.1, to.2, to.3] {
        grain(value).hash(&mut hasher);
    }
    for block in &near {
        for value in [block.0 - from.0, block.1 - from.1, block.2, block.3] {
            grain(value).hash(&mut hasher);
        }
    }
    let key = hasher.finish();

    let held = MEMO.with(|memo| memo.borrow().get(&key).cloned());
    let offsets = held.unwrap_or_else(|| {
        let fresh: Vec<(f32, f32)> = route(from, to, &near)
            .into_iter()
            .map(|point| (point.0 - from.0, point.1 - from.1))
            .collect();
        MEMO.with(|memo| {
            let mut memo = memo.borrow_mut();
            if memo.len() >= MEMO_ROOM {
                memo.clear();
            }
            memo.insert(key, fresh.clone());
        });
        fresh
    });
    offsets
        .into_iter()
        .map(|point| (point.0 + from.0, point.1 + from.1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: (f32, f32) = (264.0, 124.0);

    fn card(x: f32, y: f32) -> Rect {
        (x, y, CARD.0, CARD.1)
    }

    fn sound(points: &[(f32, f32)], from: Rect, to: Rect, blocks: &[Rect]) {
        assert!(!crosses(points, blocks), "the route runs across a box");
        assert!(
            !crosses(points, &[from, to]),
            "the route runs across an end"
        );
        let (first, last) = (points[0], points[points.len() - 1]);
        assert!(
            holds(from, first, 0.5),
            "it starts on its source: {first:?}"
        );
        assert!(holds(to, last, 0.5), "it ends on its target: {last:?}");
    }

    #[test]
    fn a_clear_drop_is_the_plain_curve() {
        let (from, to) = (card(0.0, 0.0), card(120.0, 300.0));
        let points = route(from, to, &[card(600.0, 100.0)]);
        assert_eq!(points, curve(from, to));
        sound(&points, from, to, &[]);
    }

    #[test]
    fn a_box_in_the_way_is_gone_round() {
        let (from, to) = (card(0.0, 0.0), card(0.0, 500.0));
        let blocks = [card(0.0, 200.0), card(320.0, 200.0)];
        assert!(crosses(&curve(from, to), &blocks), "the plain curve hits");
        let points = route(from, to, &blocks);
        sound(&points, from, to, &blocks);
    }

    /// A column of delegates under their card: the second is behind the first, and its connector
    /// goes down the side of the column and in by the delegate's own side.
    #[test]
    fn a_delegate_behind_another_is_reached_by_its_side() {
        let from = card(0.0, 0.0);
        let subs = [(0.0, 140.0, 264.0, 112.0), (0.0, 264.0, 264.0, 112.0)];
        let points = route(from, subs[1], &subs);
        sound(&points, from, subs[1], &[subs[0]]);
        let last = points[points.len() - 1];
        assert!(
            (last.1 - (264.0 + 56.0)).abs() < 0.5,
            "it enters at the middle of a side: {last:?}"
        );
    }

    /// A delegate beside its card, as the radial ring puts it: a level run from side to side.
    #[test]
    fn a_delegate_beside_its_card_gets_a_level_run() {
        let from = card(0.0, 0.0);
        let beside = (276.0, 6.0, 264.0, 112.0);
        let points = route(from, beside, &[beside]);
        sound(&points, from, beside, &[]);
        assert!(
            holds((264.0, 0.0, 12.0, 124.0), points[1], 0.5),
            "it stays in the gap"
        );
    }

    #[test]
    fn a_target_above_its_source_is_still_reached() {
        let (from, to) = (card(0.0, 400.0), card(400.0, 0.0));
        let blocks = [card(200.0, 200.0)];
        let points = route(from, to, &blocks);
        sound(&points, from, to, &blocks);
    }

    #[test]
    fn the_memo_answers_the_same_route_anywhere() {
        let (from, to) = (card(0.0, 0.0), card(0.0, 500.0));
        let blocks = [card(0.0, 200.0)];
        let here = routed(from, to, &blocks);
        assert_eq!(here, route(from, to, &blocks));
        let by = (1_000.0, 250.0);
        let moved = |rect: Rect| (rect.0 + by.0, rect.1 + by.1, rect.2, rect.3);
        let there = routed(moved(from), moved(to), &[moved(blocks[0])]);
        for (a, b) in here.iter().zip(&there) {
            assert!((a.0 + by.0 - b.0).abs() < 0.01 && (a.1 + by.1 - b.1).abs() < 0.01);
        }
    }
}
