//! Rigid boxes against a frame: the geometry every level of the Teams arrangement shares.
//!
//! The arrangement is solved bottom-up. A ring fixes a card's box, the cards fix a container's
//! box, the containers fix a session's, the sessions a project's. Each level calls the same four
//! things here, on plain rectangles:
//!
//! - [`pack_fit`] packs boxes so that the result fits a frame of a given shape at the highest zoom.
//! - [`tree`] hangs boxes under the box that spawned them, so a connector runs downward.
//! - [`find_spot`] finds free room for one more box near its relatives, and moves nothing.
//! - [`separate`] pushes apart boxes that overlap after one of them grew.
//!
//! Nothing here knows what an agent, a task or a project is.

use super::layout::{EPS, Packing, pack_skyline_in};

/// A rectangle at 100% zoom: `(x, y, w, h)`.
pub type Rect = (f32, f32, f32, f32);

/// How big a box is against a frame of shape `aspect` (width over height). The zoom at which the
/// box fits the frame is a constant over this number, so the smaller cost is the better fit.
pub fn cost(extent: (f32, f32), aspect: f32) -> f32 {
    (extent.0 / aspect).max(extent.1)
}

/// Whether two rectangles are closer than `gap`.
pub fn near(a: Rect, b: Rect, gap: f32) -> bool {
    a.0 < b.0 + b.2 + gap - EPS
        && b.0 < a.0 + a.2 + gap - EPS
        && a.1 < b.1 + b.3 + gap - EPS
        && b.1 < a.1 + a.3 + gap - EPS
}

/// The distance between two rectangles. Zero when they touch or overlap.
pub fn apart(a: Rect, b: Rect) -> f32 {
    let dx = (b.0 - (a.0 + a.2)).max(a.0 - (b.0 + b.2)).max(0.0);
    let dy = (b.1 - (a.1 + a.3)).max(a.1 - (b.1 + b.3)).max(0.0);
    dx.hypot(dy)
}

/// Rows of boxes, each row as tall as its tallest box.
///
/// `order` is the order the boxes are taken in. A row is full when the next box would pass
/// `width`. `brick` shifts every second row sideways by that much, which is the honeycomb look.
/// Without it a short row is centred.
fn shelves(sizes: &[(f32, f32)], order: &[usize], width: f32, brick: f32) -> Packing {
    let mut at = vec![(0.0f32, 0.0f32); sizes.len()];
    let mut rows: Vec<(Vec<usize>, f32, f32)> = Vec::new();
    for &ix in order {
        let (w, h) = sizes[ix];
        let shift = if rows.len().is_multiple_of(2) {
            brick
        } else {
            0.0
        };
        match rows.last_mut() {
            // The shift of the row being filled is the one of the row before the next one.
            Some((row, wide, tall)) if *wide + w <= width - (brick - shift) + EPS => {
                row.push(ix);
                *wide += w;
                *tall = tall.max(h);
            }
            _ => rows.push((vec![ix], w, h)),
        }
    }
    let span = rows
        .iter()
        .enumerate()
        .map(|(row, (_, wide, _))| wide + if row % 2 == 1 { brick } else { 0.0 })
        .fold(0.0f32, f32::max);
    let mut y = 0.0f32;
    for (row, (members, wide, tall)) in rows.iter().enumerate() {
        let mut x = if brick > 0.0 {
            if row % 2 == 1 { brick } else { 0.0 }
        } else {
            (span - wide) / 2.0
        };
        for &ix in members {
            at[ix] = (x, y);
            x += sizes[ix].0;
        }
        y += tall;
    }
    (at, (span, y))
}

/// Pack boxes so that the result fits a frame of shape `aspect` at the highest zoom.
///
/// The boxes carry their own margins, so two boxes that touch here are a gap apart on the canvas.
/// Several container widths are tried, with three packers: a skyline, rows in the given order and
/// rows sorted by height. The result with the lowest [`cost`] wins, and the smaller area breaks a
/// tie. `brick` is the half cell of a honeycomb: with it, rows that are half a cell apart are tried
/// too and win when they cost no more than 3% of the fit.
pub fn pack_fit(sizes: &[(f32, f32)], aspect: f32, brick: f32) -> Packing {
    match sizes.len() {
        0 => return (Vec::new(), (0.0, 0.0)),
        1 => return (vec![(0.0, 0.0)], sizes[0]),
        _ => {}
    }
    let content: f32 = sizes.iter().map(|(w, h)| w * h).sum();
    let widest = sizes.iter().map(|s| s.0).fold(0.0f32, f32::max);
    let all: f32 = sizes.iter().map(|s| s.0).sum();
    let side = (content * aspect).sqrt();
    let given: Vec<usize> = (0..sizes.len()).collect();
    let mut by_height = given.clone();
    by_height.sort_by(|&a, &b| sizes[b].1.total_cmp(&sizes[a].1).then(a.cmp(&b)));

    let mark = |packed: &Packing| {
        let fit = cost(packed.1, aspect);
        // The area matters only between two results that fit the same.
        fit * (1.0 + 0.02 * (packed.1.0 * packed.1.1) / content.max(1.0))
    };
    let mut best: Option<(Packing, f32)> = None;
    let mut bricked: Option<(Packing, f32)> = None;
    let keep = |slot: &mut Option<(Packing, f32)>, packed: Packing| {
        let marked = mark(&packed);
        if slot.as_ref().is_none_or(|(_, was)| marked < *was - EPS) {
            *slot = Some((packed, marked));
        }
    };
    for ratio in [0.5f32, 0.62, 0.75, 0.88, 1.0, 1.15, 1.3, 1.5, 1.8, 2.2] {
        let width = (side * ratio).clamp(widest, all.max(widest));
        keep(&mut best, pack_skyline_in(sizes, width, 0.0, true));
        keep(&mut best, shelves(sizes, &given, width, 0.0));
        keep(&mut best, shelves(sizes, &by_height, width, 0.0));
        if brick > 0.0 {
            keep(&mut bricked, shelves(sizes, &given, width, brick));
        }
    }
    let (best, marked) = best.expect("ten widths were tried");
    match bricked {
        Some((packed, bricked)) if bricked <= marked * 1.03 => packed,
        _ => best,
    }
}

/// Boxes hung under the box that spawned them.
///
/// `kids[n]` are the boxes under box `n` and `roots` are the boxes under nothing. A parent sits
/// centred above its children, `gap.1` over them, and the children stand in rows `gap.0` apart.
/// A row is full at `wrap`, so a small `wrap` gives a tall tree and a large one a wide tree.
/// `sideways` turns the tree: a parent sits left of its children, which stand in columns. A chain
/// of tall boxes is then a row, which is the shape a wide frame has room for.
pub fn tree(
    sizes: &[(f32, f32)],
    kids: &[Vec<usize>],
    roots: &[usize],
    gap: (f32, f32),
    wrap: f32,
    sideways: bool,
) -> Packing {
    /// The rows of some subtrees, each subtree already laid out. Answers the extent.
    fn rows(
        blocks: &[(usize, (f32, f32))],
        gap: (f32, f32),
        wrap: f32,
        shift: &mut [(f32, f32)],
    ) -> (f32, f32) {
        let mut lines: Vec<(Vec<usize>, f32, f32)> = Vec::new();
        for (slot, (_, extent)) in blocks.iter().enumerate() {
            match lines.last_mut() {
                Some((line, wide, tall)) if *wide + gap.0 + extent.0 <= wrap + EPS => {
                    line.push(slot);
                    *wide += gap.0 + extent.0;
                    *tall = tall.max(extent.1);
                }
                _ => lines.push((vec![slot], extent.0, extent.1)),
            }
        }
        let span = lines.iter().map(|line| line.1).fold(0.0f32, f32::max);
        let mut y = 0.0f32;
        for (line, wide, tall) in &lines {
            let mut x = (span - wide) / 2.0;
            for &slot in line {
                shift[blocks[slot].0] = (x, y);
                x += blocks[slot].1.0 + gap.0;
            }
            y += tall + gap.1;
        }
        (span, (y - gap.1).max(0.0))
    }

    /// Lay out the subtree under `node`. Positions are written against the subtree's own corner.
    fn block(
        node: usize,
        sizes: &[(f32, f32)],
        kids: &[Vec<usize>],
        gap: (f32, f32),
        wrap: f32,
        at: &mut [(f32, f32)],
        depth: usize,
    ) -> (f32, f32) {
        let size = sizes[node];
        // A chain deeper than the boxes there are is a loop in the relation.
        if kids[node].is_empty() || depth > sizes.len() {
            at[node] = (0.0, 0.0);
            return size;
        }
        let blocks: Vec<(usize, (f32, f32))> = kids[node]
            .iter()
            .map(|&kid| (kid, block(kid, sizes, kids, gap, wrap, at, depth + 1)))
            .collect();
        let mut shift = vec![(0.0f32, 0.0f32); sizes.len()];
        let below = rows(&blocks, gap, wrap, &mut shift);
        let wide = size.0.max(below.0);
        let drop = ((wide - below.0) / 2.0, size.1 + gap.1);
        for &(kid, _) in &blocks {
            move_subtree(
                kid,
                kids,
                at,
                (shift[kid].0 + drop.0, shift[kid].1 + drop.1),
                0,
            );
        }
        at[node] = ((wide - size.0) / 2.0, 0.0);
        (wide, drop.1 + below.1)
    }

    fn move_subtree(
        node: usize,
        kids: &[Vec<usize>],
        at: &mut [(f32, f32)],
        by: (f32, f32),
        depth: usize,
    ) {
        at[node] = (at[node].0 + by.0, at[node].1 + by.1);
        if depth > at.len() {
            return;
        }
        for &kid in &kids[node] {
            move_subtree(kid, kids, at, by, depth + 1);
        }
    }

    if sideways {
        // The same tree with the axes swapped: a parent left of its children.
        let turned: Vec<(f32, f32)> = sizes.iter().map(|size| (size.1, size.0)).collect();
        let (at, extent) = tree(&turned, kids, roots, (gap.1, gap.0), wrap, false);
        let at = at.into_iter().map(|spot| (spot.1, spot.0)).collect();
        return (at, (extent.1, extent.0));
    }

    let mut at = vec![(0.0f32, 0.0f32); sizes.len()];
    let blocks: Vec<(usize, (f32, f32))> = roots
        .iter()
        .map(|&root| (root, block(root, sizes, kids, gap, wrap, &mut at, 0)))
        .collect();
    let mut shift = vec![(0.0f32, 0.0f32); sizes.len()];
    let extent = rows(&blocks, gap, wrap, &mut shift);
    for &(root, _) in &blocks {
        move_subtree(root, kids, &mut at, shift[root], 0);
    }
    (at, extent)
}

/// What stands in the way of a new box: a rectangle, and how far from it the box must stay.
#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub rect: Rect,
    pub gap: f32,
}

/// What a new box is placed for.
pub struct Wish {
    /// The size of the new box.
    pub size: (f32, f32),
    /// The rectangle the box belongs near. The distance to it is what a spot is charged for.
    pub near: Option<Rect>,
    /// The corner the box would take with nothing in the way.
    pub ideal: Option<(f32, f32)>,
    /// The rectangle round everything placed, and the shape of the frame. A spot that makes the
    /// canvas fit the frame worse is charged for it.
    pub canvas: Rect,
    pub aspect: f32,
    /// How much a spot is charged for each point it adds to the canvas's [`cost`].
    pub grow: f32,
}

/// Free room for one more box: the corner that is clear of every block, closest to its relatives.
///
/// Spots are tried at the ideal corner and against every edge of every block. `allowed` can refuse
/// a spot that is clear, and the caller uses it to keep a group out of the region of another one.
/// With no spot allowed the answer is the best clear one. A clear spot always exists, because the
/// row right of the rightmost block is one.
pub fn find_spot(wish: &Wish, blocks: &[Block], allowed: impl Fn(Rect) -> bool) -> (f32, f32) {
    let (w, h) = wish.size;
    let mut spots: Vec<(f32, f32)> = Vec::with_capacity(blocks.len() * 8 + 2);
    if let Some(ideal) = wish.ideal {
        spots.push(ideal);
    }
    let lines_x: Vec<f32> = wish
        .near
        .iter()
        .flat_map(|near| [near.0, near.0 + (near.2 - w) / 2.0, near.0 + near.2 - w])
        .collect();
    let lines_y: Vec<f32> = wish
        .near
        .iter()
        .flat_map(|near| [near.1, near.1 + (near.3 - h) / 2.0, near.1 + near.3 - h])
        .collect();
    for block in blocks {
        let (x, y, bw, bh) = block.rect;
        let (right, below) = (x + bw + block.gap, y + bh + block.gap);
        let (left, above) = (x - block.gap - w, y - block.gap - h);
        for line in [y, y + bh - h].into_iter().chain(lines_y.iter().copied()) {
            spots.push((right, line));
            spots.push((left, line));
        }
        for line in [x, x + bw - w].into_iter().chain(lines_x.iter().copied()) {
            spots.push((line, below));
            spots.push((line, above));
        }
    }
    if spots.is_empty() {
        return (wish.canvas.0, wish.canvas.1);
    }

    let old = cost((wish.canvas.2, wish.canvas.3), wish.aspect);
    let mut best: Option<((f32, f32), f32)> = None;
    let mut fallback: Option<((f32, f32), f32)> = None;
    for spot in spots {
        let rect = (spot.0, spot.1, w, h);
        if blocks.iter().any(|block| near(rect, block.rect, block.gap)) {
            continue;
        }
        let x0 = wish.canvas.0.min(rect.0);
        let y0 = wish.canvas.1.min(rect.1);
        let x1 = (wish.canvas.0 + wish.canvas.2).max(rect.0 + w);
        let y1 = (wish.canvas.1 + wish.canvas.3).max(rect.1 + h);
        let grown = (cost((x1 - x0, y1 - y0), wish.aspect) - old).max(0.0);
        let far = wish.near.map(|near| apart(rect, near)).unwrap_or(0.0);
        let off = wish
            .ideal
            .map(|ideal| (spot.0 - ideal.0).hypot(spot.1 - ideal.1))
            .unwrap_or(0.0);
        let mark = far + 0.25 * off + wish.grow * grown;
        let slot = if allowed(rect) {
            &mut best
        } else {
            &mut fallback
        };
        if slot.is_none_or(|(_, was)| mark < was - EPS) {
            *slot = Some((spot, mark));
        }
    }
    best.or(fallback)
        .map(|(spot, _)| spot)
        .unwrap_or((wish.canvas.0 + wish.canvas.2 + 200.0, wish.canvas.1))
}

/// How much farther a whole group may go than one box of it, before the box goes alone.
const RIGID: f32 = 2.5;

/// Push apart the boxes that are closer than they may be. Answers whether one moved.
///
/// `keys[n]` names the groups box `n` is in, outermost first. Two boxes whose keys part at level
/// `l` must stay `gaps[l]` apart, and `gaps[keys.len()]` holds for two boxes of one innermost
/// group. A clash is solved at the level the keys part: the whole group of one of the two boxes
/// moves, so the boxes of one group keep their places against each other.
///
/// A group moves right or down only, by the smallest of the four moves that solve the clash, and
/// far enough to be clear of the whole other group. So the boxes keep their order, and the passes
/// end. A box in among the boxes of another group moves alone. With an `aspect`, a move along the axis the
/// canvas is already too long in counts double, so the canvas grows towards the frame's shape.
pub fn separate<const L: usize>(
    rects: &mut [Rect],
    keys: &[[u64; L]],
    gaps: &[f32],
    aspect: Option<f32>,
) -> bool {
    let count = rects.len();
    let level = |a: usize, b: usize| (0..L).find(|&l| keys[a][l] != keys[b][l]).unwrap_or(L);
    let mut moved = false;
    for _ in 0..(count * count * 4).max(16) {
        let mut clash: Option<(usize, usize, usize)> = None;
        'find: for a in 0..count {
            for b in a + 1..count {
                let at = level(a, b);
                if near(rects[a], rects[b], gaps[at]) {
                    clash = Some((a, b, at));
                    break 'find;
                }
            }
        }
        let Some((a, b, at)) = clash else {
            return moved;
        };
        let gap = gaps[at];
        let (ra, rb) = (rects[a], rects[b]);
        let (dear_x, dear_y) = match aspect {
            Some(aspect) => {
                let all = super::layout::union(rects);
                if all.2 > all.3 * aspect {
                    (2.0, 1.0)
                } else {
                    (1.0, 2.0)
                }
            }
            None => (1.0, 1.0),
        };
        // How far the group of `who` has to go along one axis to be clear of the whole group of
        // `still`. Only the pairs that share a band of the other axis count, and a move along
        // one axis does not change which pairs those are.
        let group = |of: usize, other: usize| level(of, other) > at || other == of;
        let clear = |who: usize, still: usize, sideways: bool| {
            let mut far = 0.0f32;
            for q in (0..count).filter(|&q| group(who, q)) {
                for p in (0..count).filter(|&p| group(still, p)) {
                    let (m, f) = (rects[q], rects[p]);
                    let banded = if sideways {
                        m.1 < f.1 + f.3 + gap && f.1 < m.1 + m.3 + gap
                    } else {
                        m.0 < f.0 + f.2 + gap && f.0 < m.0 + m.2 + gap
                    };
                    if banded {
                        far = far.max(if sideways {
                            f.0 + f.2 + gap - m.0
                        } else {
                            f.1 + f.3 + gap - m.1
                        });
                    }
                }
            }
            far
        };
        // Which box moves, along which axis, how far, and whether its group goes with it. The
        // group goes where that costs little more than the box alone: a group that grew into its
        // neighbour. Where the two groups are in among each other, a group cannot get clear
        // without a long move, and the one box leaves instead. The later box wins a tie.
        let alone = [
            (b, true, ra.0 + ra.2 + gap - rb.0),
            (b, false, ra.1 + ra.3 + gap - rb.1),
            (a, true, rb.0 + rb.2 + gap - ra.0),
            (a, false, rb.1 + rb.3 + gap - ra.1),
        ];
        let dear = |sideways: bool, far: f32| far * if sideways { dear_x } else { dear_y };
        let mut pick: Option<(usize, bool, f32, bool)> = None;
        for (who, sideways, far) in alone {
            let still = if who == a { b } else { a };
            let whole = clear(who, still, sideways);
            let (far, rigid) = if whole <= far * RIGID + EPS {
                (whole.max(far), true)
            } else {
                (far, false)
            };
            if pick.is_none_or(|held| dear(sideways, far) < dear(held.1, held.2) - EPS) {
                pick = Some((who, sideways, far, rigid));
            }
        }
        let (who, sideways, far, rigid) = pick.expect("four moves");
        let far = far + EPS;
        let goes: Vec<bool> = (0..count)
            .map(|other| other == who || (rigid && group(who, other)))
            .collect();
        for (rect, _) in rects.iter_mut().zip(goes).filter(|(_, goes)| *goes) {
            if sideways {
                rect.0 += far;
            } else {
                rect.1 += far;
            }
        }
        moved = true;
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clear(at: &[(f32, f32)], sizes: &[(f32, f32)]) {
        for i in 0..sizes.len() {
            for j in i + 1..sizes.len() {
                let a = (at[i].0, at[i].1, sizes[i].0, sizes[i].1);
                let b = (at[j].0, at[j].1, sizes[j].0, sizes[j].1);
                assert!(!near(a, b, 0.0), "box {i} {a:?} is on box {j} {b:?}");
            }
        }
    }

    fn spread() -> Vec<(f32, f32)> {
        (0..23)
            .map(|n| {
                (
                    200.0 + (n * 37 % 5) as f32 * 90.0,
                    140.0 + (n * 53 % 7) as f32 * 110.0,
                )
            })
            .collect()
    }

    #[test]
    fn a_packing_is_clear_and_follows_the_frame() {
        let sizes = spread();
        for aspect in [0.6f32, 1.0, 1.8, 3.0] {
            for brick in [0.0f32, 150.0] {
                let (at, extent) = pack_fit(&sizes, aspect, brick);
                clear(&at, &sizes);
                for (spot, size) in at.iter().zip(&sizes) {
                    assert!(spot.0 >= -EPS && spot.1 >= -EPS);
                    assert!(spot.0 + size.0 <= extent.0 + EPS);
                    assert!(spot.1 + size.1 <= extent.1 + EPS);
                }
                let shape = extent.0 / extent.1;
                assert!(
                    shape > aspect / 1.8 && shape < aspect * 1.8,
                    "a frame of {aspect} got a packing of {shape}"
                );
            }
        }
    }

    #[test]
    fn a_tree_puts_a_child_under_its_parent() {
        let sizes = vec![(300.0, 100.0), (200.0, 150.0), (200.0, 90.0), (120.0, 60.0)];
        let kids = vec![vec![1, 2], vec![3], vec![], vec![]];
        for wrap in [f32::INFINITY, 250.0] {
            let (at, _) = tree(&sizes, &kids, &[0], (40.0, 60.0), wrap, false);
            clear(&at, &sizes);
            for (up, below) in [(0, 1), (0, 2), (1, 3)] {
                assert!(
                    at[below].1 >= at[up].1 + sizes[up].1 + 60.0 - EPS,
                    "box {below} is not under box {up} at wrap {wrap}"
                );
            }
            let (at, _) = tree(&sizes, &kids, &[0], (40.0, 60.0), wrap, true);
            clear(&at, &sizes);
            for (up, beside) in [(0, 1), (0, 2), (1, 3)] {
                assert!(
                    at[beside].0 >= at[up].0 + sizes[up].0 + 40.0 - EPS,
                    "box {beside} is not right of box {up} at wrap {wrap}"
                );
            }
        }
    }

    #[test]
    fn a_spot_is_clear_and_near() {
        let blocks: Vec<Block> = [(0.0, 0.0), (320.0, 0.0), (0.0, 200.0)]
            .into_iter()
            .map(|(x, y)| Block {
                rect: (x, y, 264.0, 140.0),
                gap: 50.0,
            })
            .collect();
        let wish = Wish {
            size: (264.0, 140.0),
            near: Some((0.0, 200.0, 264.0, 140.0)),
            ideal: None,
            canvas: (0.0, 0.0, 584.0, 340.0),
            aspect: 1.6,
            grow: 1.5,
        };
        let spot = find_spot(&wish, &blocks, |_| true);
        let rect = (spot.0, spot.1, 264.0, 140.0);
        assert!(blocks.iter().all(|b| !near(rect, b.rect, b.gap)));
        assert_eq!(spot, (314.0, 200.0), "the hole beside its relative");
    }

    #[test]
    fn a_clash_moves_the_whole_group_of_the_other_box() {
        // Two boxes of group 1, and a box of group 0 that grew into the first of them.
        let mut rects = vec![
            (0.0, 0.0, 400.0, 100.0),
            (300.0, 0.0, 100.0, 100.0),
            (300.0, 150.0, 100.0, 100.0),
        ];
        let keys = [[0u64], [1], [1]];
        assert!(separate(&mut rects, &keys, &[50.0, 20.0], None));
        assert_eq!(rects[0], (0.0, 0.0, 400.0, 100.0), "the first box stays");
        assert!(
            !near(rects[0], rects[1], 50.0),
            "the group is clear: {:?}",
            rects[1]
        );
        assert_eq!(
            (rects[2].0 - rects[1].0, rects[2].1 - rects[1].1),
            (0.0, 150.0),
            "and kept its shape"
        );
        assert!(
            !separate(&mut rects, &keys, &[50.0, 20.0], None),
            "then it is settled"
        );
    }

    /// One box of a group in among the boxes of another: neither group can get clear of the other
    /// by a short move, so the one box leaves, and the passes end.
    #[test]
    fn a_box_among_another_group_moves_alone() {
        let mut rects = vec![
            (0.0, 0.0, 300.0, 150.0),
            (0.0, 400.0, 300.0, 150.0),
            (20.0, 180.0, 100.0, 100.0),
        ];
        let keys = [[1u64], [1], [2]];
        let was = rects.clone();
        assert!(separate(&mut rects, &keys, &[40.0, 10.0], None));
        assert_eq!(&rects[..2], &was[..2], "the group stays");
        let far = (rects[2].0 - was[2].0).abs() + (rects[2].1 - was[2].1).abs();
        assert!(
            far < 400.0,
            "and the box goes no farther than it has to: {far}"
        );
        assert!(!separate(&mut rects, &keys, &[40.0, 10.0], None), "once");
    }
}
