//! The geometry of a canvas: where each thing is, what a point hits, how an edge runs, and what a
//! drop does to the document.
//!
//! Pure functions over `canvas::Doc`. Every coordinate is in canvas units; the interface owns the
//! frame, the pan and the zoom, and converts with [`to_canvas`] and nowhere else.

use std::collections::{HashMap, HashSet};

use crate::canvas::{
    CanvasEvent, Doc, Edge, FitAlign, Group, GroupLayout, Moved, Node, Op, Route, Shape, Side, View,
};

pub type Pt = (f32, f32);

pub const ZOOM_MIN: f32 = 0.1;
pub const ZOOM_MAX: f32 = 3.0;

/// The title row of a node that holds a surface.
pub const SURFACE_HEAD: f32 = 30.0;
/// The frame round that surface. It belongs to the node, so the pointer can take the node there.
pub const SURFACE_FRAME: f32 = 4.0;

/// How far an edge leaves a side before it may turn.
const STUB: f32 = 18.0;
/// The gap between two edges that join the same two items.
const LANE: f32 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    /// The rectangle between two corners, in any order.
    pub fn between(a: Pt, b: Pt) -> Self {
        Rect::new(
            a.0.min(b.0),
            a.1.min(b.1),
            (a.0 - b.0).abs(),
            (a.1 - b.1).abs(),
        )
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn centre(&self) -> Pt {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(&self, p: Pt) -> bool {
        p.0 >= self.x && p.0 <= self.right() && p.1 >= self.y && p.1 <= self.bottom()
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x <= o.right() && o.x <= self.right() && self.y <= o.bottom() && o.y <= self.bottom()
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }

    pub fn inflate(&self, by: f32) -> Rect {
        Rect::new(
            self.x - by,
            self.y - by,
            self.w + 2.0 * by,
            self.h + 2.0 * by,
        )
    }

    /// How much of this box another one covers.
    pub fn overlap(&self, o: &Rect) -> f32 {
        let w = self.right().min(o.right()) - self.x.max(o.x);
        let h = self.bottom().min(o.bottom()) - self.y.max(o.y);
        w.max(0.0) * h.max(0.0)
    }

    pub fn shift(&self, d: Pt) -> Rect {
        Rect::new(self.x + d.0, self.y + d.1, self.w, self.h)
    }

    /// The middle of one side. `Auto` is the centre.
    pub fn side(&self, side: Side) -> Pt {
        let (cx, cy) = self.centre();
        match side {
            Side::Top => (cx, self.y),
            Side::Right => (self.right(), cy),
            Side::Bottom => (cx, self.bottom()),
            Side::Left => (self.x, cy),
            Side::Auto => (cx, cy),
        }
    }
}

/// A node or a group, by its place in the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Node(usize),
    Group(usize),
}

/// Where everything is. The vectors run parallel to the document's.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub nodes: Vec<Rect>,
    pub groups: Vec<Rect>,
    /// How many groups hold this one. A deeper group draws over a shallower one.
    pub depth: Vec<usize>,
    members: Vec<Vec<Item>>,
    ids: HashMap<String, Item>,
}

impl Scene {
    /// Lay the document out. A node in `carried` keeps its place out of the flow of a laid-out
    /// group, so the group closes up behind it while it is in the air.
    pub fn new(doc: &Doc, carried: &HashSet<String>) -> Self {
        let mut ids = HashMap::with_capacity(doc.nodes.len() + doc.groups.len());
        for (i, g) in doc.groups.iter().enumerate() {
            ids.insert(g.id.clone(), Item::Group(i));
        }
        for (i, n) in doc.nodes.iter().enumerate() {
            ids.insert(n.id.clone(), Item::Node(i));
        }
        let index = |id: &Option<String>| match id.as_ref().and_then(|id| ids.get(id)) {
            Some(Item::Group(i)) => Some(*i),
            _ => None,
        };
        let (parents, depth) = nesting(doc);
        let mut members = vec![Vec::new(); doc.groups.len()];
        for (i, n) in doc.nodes.iter().enumerate() {
            if let Some(g) = index(&n.group) {
                members[g].push(Item::Node(i));
            }
        }
        for (i, parent) in parents.iter().enumerate() {
            if let Some(p) = parent {
                members[*p].push(Item::Group(i));
            }
        }
        let mut scene = Scene {
            nodes: doc
                .nodes
                .iter()
                .map(|n| Rect::new(n.x, n.y, n.w, n.h))
                .collect(),
            groups: doc
                .groups
                .iter()
                .map(|g| Rect::new(g.x, g.y, g.w, g.h))
                .collect(),
            depth,
            members,
            ids,
        };
        for (i, parent) in parents.iter().enumerate() {
            if parent.is_none() {
                scene.settle(doc, i, carried);
            }
        }
        scene
    }

    /// Place one group and everything in it, with the group at its own position.
    fn settle(&mut self, doc: &Doc, at: usize, carried: &HashSet<String>) {
        let group = &doc.groups[at];
        let members = self.members[at].clone();
        for m in &members {
            if let Item::Group(i) = m {
                self.settle(doc, *i, carried);
            }
        }
        let head = head(group);
        if group.layout == GroupLayout::Free {
            let held = members
                .iter()
                .map(|m| self.rect(*m))
                .reduce(|a, b| a.union(&b));
            if let Some(r) = held {
                let r = r.inflate(group.pad);
                self.groups[at] = Rect::new(r.x, r.y - head, r.w, r.h + head);
            }
            return;
        }

        let flow: Vec<Item> = members
            .into_iter()
            .filter(|m| !matches!(m, Item::Node(i) if carried.contains(&doc.nodes[*i].id)))
            .collect();
        let top = match head > 0.0 {
            true => head + group.pad * 0.25,
            false => group.pad,
        };
        let (x0, y0) = (group.x + group.pad, group.y + top);
        let inner = (group.w - 2.0 * group.pad).max(1.0);
        let (mut x, mut y, mut row, mut wide) = (x0, y0, 0.0_f32, 0.0_f32);
        let columns = group.columns.max(1) as usize;
        let cell = ((inner - group.gap * (columns - 1) as f32) / columns as f32).max(1.0);
        for (n, item) in flow.iter().enumerate() {
            if group.layout == GroupLayout::Grid && n > 0 && n % columns == 0 {
                (x, y, row) = (x0, y + row + group.gap, 0.0);
            }
            // A node takes the width of its lane or its cell. A group keeps its own.
            if let Item::Node(i) = item {
                match group.layout {
                    GroupLayout::Column => self.nodes[*i].w = inner,
                    GroupLayout::Grid => self.nodes[*i].w = cell,
                    _ => {}
                }
            }
            let r = self.rect(*item);
            self.move_by(*item, (x - r.x, y - r.y));
            wide = wide.max(x + r.w - x0);
            match group.layout {
                GroupLayout::Column => {
                    y += r.h + group.gap;
                    row = 0.0;
                }
                _ => {
                    x += r.w + group.gap;
                    row = row.max(r.h);
                }
            }
        }
        let end = match group.layout {
            GroupLayout::Column if !flow.is_empty() => y - group.gap,
            _ => y + row,
        };
        self.groups[at] = Rect::new(
            group.x,
            group.y,
            group.w.max(wide + 2.0 * group.pad),
            group.h.max(end + group.pad - group.y),
        );
    }

    pub fn rect(&self, item: Item) -> Rect {
        match item {
            Item::Node(i) => self.nodes[i],
            Item::Group(i) => self.groups[i],
        }
    }

    pub fn item(&self, id: &str) -> Option<Item> {
        self.ids.get(id).copied()
    }

    pub fn find(&self, id: &str) -> Option<Rect> {
        self.item(id).map(|i| self.rect(i))
    }

    pub fn members(&self, group: usize) -> &[Item] {
        &self.members[group]
    }

    /// Move an item and, for a group, everything in it.
    pub fn move_by(&mut self, item: Item, d: Pt) {
        match item {
            Item::Node(i) => self.nodes[i] = self.nodes[i].shift(d),
            Item::Group(i) => {
                self.groups[i] = self.groups[i].shift(d);
                for m in self.members[i].clone() {
                    self.move_by(m, d);
                }
            }
        }
    }

    /// Every node inside an item: itself, or all that a group holds at any depth.
    pub fn nodes_in(&self, item: Item) -> Vec<usize> {
        match item {
            Item::Node(i) => vec![i],
            Item::Group(i) => self.members[i]
                .iter()
                .flat_map(|m| self.nodes_in(*m))
                .collect(),
        }
    }

    /// The box round the named items, or round everything.
    pub fn bounds(&self, ids: &[String]) -> Option<Rect> {
        match ids.is_empty() {
            true => self
                .nodes
                .iter()
                .chain(&self.groups)
                .copied()
                .reduce(|a, b| a.union(&b)),
            false => ids
                .iter()
                .filter_map(|id| self.find(id))
                .reduce(|a, b| a.union(&b)),
        }
    }

    /// The deepest group under a point that takes a drop.
    pub fn drop_group(&self, doc: &Doc, at: Pt, carried: &HashSet<String>) -> Option<usize> {
        (0..self.groups.len())
            .filter(|i| {
                doc.groups[*i].accepts
                    && !carried.contains(&doc.groups[*i].id)
                    && self.groups[*i].contains(at)
            })
            .max_by_key(|i| self.depth[*i])
    }

    /// Where a drop at `at` lands in a laid-out group: the index among its nodes, and the mark to
    /// draw there. Lay the scene out with the carried nodes named, or they count.
    pub fn insertion(
        &self,
        doc: &Doc,
        group: usize,
        at: Pt,
        carried: &HashSet<String>,
    ) -> Option<(usize, Rect)> {
        let g = &doc.groups[group];
        if g.layout == GroupLayout::Free {
            return None;
        }
        let nodes: Vec<Rect> = self.members[group]
            .iter()
            .filter_map(|m| match m {
                Item::Node(i) if !carried.contains(&doc.nodes[*i].id) => Some(self.nodes[*i]),
                _ => None,
            })
            .collect();
        let vertical = g.layout == GroupLayout::Column;
        let index = nodes
            .iter()
            .position(|r| match g.layout {
                GroupLayout::Column => at.1 < r.centre().1,
                GroupLayout::Row => at.0 < r.centre().0,
                _ => at.1 < r.y || (at.1 <= r.bottom() && at.0 < r.centre().0),
            })
            .unwrap_or(nodes.len());
        let frame = self.groups[group];
        let half = g.gap / 2.0;
        let mark = match (
            nodes.get(index),
            index.checked_sub(1).and_then(|i| nodes.get(i)),
        ) {
            (Some(next), _) if vertical => Rect::new(next.x, next.y - half, next.w, 0.0),
            (Some(next), _) => Rect::new(next.x - half, next.y, 0.0, next.h),
            (None, Some(last)) if vertical => Rect::new(last.x, last.bottom() + half, last.w, 0.0),
            (None, Some(last)) => Rect::new(last.right() + half, last.y, 0.0, last.h),
            (None, None) => {
                let top = frame.y + head(g).max(g.pad * 0.75) + g.pad * 0.25;
                match vertical {
                    true => Rect::new(frame.x + g.pad, top, frame.w - 2.0 * g.pad, 0.0),
                    false => Rect::new(
                        frame.x + g.pad,
                        top,
                        0.0,
                        (frame.bottom() - g.pad - top).max(12.0),
                    ),
                }
            }
        };
        Some((index, mark))
    }
}

/// The group round each group, and how many are round it.
pub fn nesting(doc: &Doc) -> (Vec<Option<usize>>, Vec<usize>) {
    let ids: HashMap<&str, usize> = doc.groups.iter().map(|g| g.id.as_str()).zip(0..).collect();
    let up = |g: &Group| ids.get(g.group.as_deref()?).copied();
    let mut parents: Vec<Option<usize>> = doc.groups.iter().map(up).collect();
    let mut depth: Vec<Option<usize>> = vec![None; parents.len()];
    let mut run = Vec::new();
    for i in 0..parents.len() {
        run.clear();
        let (mut at, mut above) = (Some(i), 0);
        while let Some(p) = at {
            if let Some(known) = depth[p] {
                above = known + 1;
                break;
            }
            // A group in a cycle has no outermost group, so it counts as a root.
            if run.len() > parents.len() || (p == i && !run.is_empty()) {
                parents[i] = None;
                (run, above) = (vec![i], 0);
                break;
            }
            run.push(p);
            at = parents[p];
        }
        for (n, p) in run.iter().rev().enumerate() {
            depth[*p] = Some(above + n);
        }
    }
    (
        parents,
        depth.into_iter().map(Option::unwrap_or_default).collect(),
    )
}

/// The room a group's title takes at its top.
pub fn head(group: &Group) -> f32 {
    match (group.title.is_empty(), group.solid) {
        (true, _) => 0.0,
        (false, false) => 20.0,
        (false, true) if group.subtitle.is_empty() => 36.0,
        (false, true) => 48.0,
    }
}

/// What is under a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Node(usize),
    /// Inside the surface that a node holds, so the pointer is the surface's.
    Body(usize),
    Edge(usize),
    Group(usize),
    Ground,
}

/// The topmost thing at a point. `slack` is how near an edge counts, in canvas units.
pub fn hit(doc: &Doc, scene: &Scene, paths: &[Option<Path>], at: Pt, slack: f32) -> Hit {
    for (i, r) in scene.nodes.iter().enumerate().rev() {
        if r.contains(at) && inside(&doc.nodes[i], r, at) {
            return match doc.nodes[i].surface.is_some() && surface_rect(r).contains(at) {
                true => Hit::Body(i),
                false => Hit::Node(i),
            };
        }
    }
    for (i, path) in paths.iter().enumerate().rev() {
        if path.as_ref().is_some_and(|p| p.distance(at) <= slack) {
            return Hit::Edge(i);
        }
    }
    (0..scene.groups.len())
        .filter(|i| scene.groups[*i].contains(at))
        .max_by_key(|i| scene.depth[*i])
        .map_or(Hit::Ground, Hit::Group)
}

/// The part of a node that its surface fills: all but the title row and the frame.
pub fn surface_rect(r: &Rect) -> Rect {
    Rect::new(
        r.x + SURFACE_FRAME,
        r.y + SURFACE_HEAD,
        (r.w - 2.0 * SURFACE_FRAME).max(0.0),
        (r.h - SURFACE_HEAD - SURFACE_FRAME).max(0.0),
    )
}

/// The nodes that go with the nodes in `moved`, each with the node of `moved` that it goes with.
/// A follower may have followers of its own.
pub fn followers(doc: &Doc, moved: &HashSet<usize>) -> Vec<(usize, usize)> {
    if doc.nodes.iter().all(|n| n.follow.is_none()) {
        return Vec::new();
    }
    let ids: HashMap<&str, usize> = doc.nodes.iter().map(|n| n.id.as_str()).zip(0..).collect();
    let leader = |i: usize| ids.get(doc.nodes[i].follow.as_deref()?).copied();
    // What each node goes with, once it is known. A node of the run has `None` from the start, so a
    // ring ends at itself.
    let mut found: Vec<Option<Option<usize>>> = vec![None; doc.nodes.len()];
    let mut run = Vec::new();
    for i in 0..doc.nodes.len() {
        run.clear();
        let mut at = Some(i);
        let of = loop {
            match at {
                Some(n) if moved.contains(&n) => break Some(n),
                Some(n) => match found[n] {
                    Some(of) => break of,
                    None => {
                        found[n] = Some(None);
                        run.push(n);
                        at = leader(n);
                    }
                },
                None => break None,
            }
        };
        run.iter().for_each(|n| found[*n] = Some(of));
    }
    let of = |i: usize| (!moved.contains(&i)).then_some(found[i]??);
    (0..doc.nodes.len())
        .filter_map(|i| Some((i, of(i)?)))
        .collect()
}

fn inside(node: &Node, r: &Rect, at: Pt) -> bool {
    let (cx, cy) = r.centre();
    let (dx, dy) = (
        (at.0 - cx).abs() / (r.w / 2.0).max(1.0),
        (at.1 - cy).abs() / (r.h / 2.0).max(1.0),
    );
    match node.shape {
        Shape::Ellipse => dx * dx + dy * dy <= 1.0,
        Shape::Diamond => dx + dy <= 1.0,
        _ => true,
    }
}

/// The nodes that a marquee touches.
pub fn inside_marquee(scene: &Scene, marquee: &Rect) -> Vec<usize> {
    (0..scene.nodes.len())
        .filter(|i| scene.nodes[*i].intersects(marquee))
        .collect()
}

/// The sides that face each other, for an edge with `Auto` ends.
fn facing(from: &Rect, to: &Rect) -> (Side, Side) {
    let (a, b) = (from.centre(), to.centre());
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    // The free room between the two boxes on each axis decides, so two wide cards one above the
    // other join bottom to top although their centres are far apart sideways.
    let gap_x = dx.abs() - (from.w + to.w) / 2.0;
    let gap_y = dy.abs() - (from.h + to.h) / 2.0;
    match (gap_x >= gap_y, dx >= 0.0, dy >= 0.0) {
        (true, true, _) => (Side::Right, Side::Left),
        (true, false, _) => (Side::Left, Side::Right),
        (false, _, true) => (Side::Bottom, Side::Top),
        (false, _, false) => (Side::Top, Side::Bottom),
    }
}

/// The side of a box nearest a point.
pub fn nearest_side(r: &Rect, p: Pt) -> Side {
    let (cx, cy) = r.centre();
    let (dx, dy) = ((p.0 - cx) / r.w.max(1.0), (p.1 - cy) / r.h.max(1.0));
    match (dx.abs() > dy.abs(), dx > 0.0, dy > 0.0) {
        (true, true, _) => Side::Right,
        (true, false, _) => Side::Left,
        (false, _, true) => Side::Bottom,
        (false, _, false) => Side::Top,
    }
}

fn normal(side: Side) -> Pt {
    match side {
        Side::Top => (0.0, -1.0),
        Side::Bottom => (0.0, 1.0),
        Side::Left => (-1.0, 0.0),
        Side::Right | Side::Auto => (1.0, 0.0),
    }
}

/// An edge as it is drawn: a run of points, whatever its route.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub points: Vec<Pt>,
    pub bounds: Rect,
    length: f32,
}

impl Path {
    pub fn new(points: Vec<Pt>) -> Self {
        let bounds = points
            .iter()
            .map(|p| Rect::new(p.0, p.1, 0.0, 0.0))
            .reduce(|a, b| a.union(&b))
            .unwrap_or_default();
        let length = points.windows(2).map(|w| dist(w[0], w[1])).sum();
        Path {
            points,
            bounds,
            length,
        }
    }

    pub fn length(&self) -> f32 {
        self.length
    }

    /// The point a distance along the line.
    pub fn at(&self, along: f32) -> Pt {
        let mut left = along.clamp(0.0, self.length);
        for w in self.points.windows(2) {
            let d = dist(w[0], w[1]);
            if left <= d && d > 0.0 {
                let t = left / d;
                return (
                    w[0].0 + (w[1].0 - w[0].0) * t,
                    w[0].1 + (w[1].1 - w[0].1) * t,
                );
            }
            left -= d;
        }
        self.points.last().copied().unwrap_or_default()
    }

    pub fn middle(&self) -> Pt {
        self.at(self.length / 2.0)
    }

    /// The middle of a label of this size: the place on the line, nearest to its middle, where the
    /// label covers none of the boxes. With no such place near the middle, the one where it covers
    /// least.
    pub fn label(&self, size: (f32, f32), boxes: &Boxes) -> Pt {
        const STEP: f32 = 10.0;
        const STEPS: usize = 60;
        let box_at = |p: Pt| Rect::new(p.0 - size.0 / 2.0, p.1 - size.1 / 2.0, size.0, size.1);
        let steps = ((self.length / 2.0 / STEP) as usize).min(STEPS);
        let mut best = (f32::MAX, self.middle());
        for n in 0..=steps {
            for side in [1.0, -1.0] {
                let p = self.at(self.length / 2.0 + side * n as f32 * STEP);
                let r = box_at(p);
                let cover = boxes.cover(&r);
                if cover <= 0.0 {
                    return p;
                }
                if cover < best.0 - 0.5 {
                    best = (cover, p);
                }
            }
        }
        best.1
    }

    /// The points `gap` apart along the line that are in `seen`, the first one `from` along it. It
    /// costs what is in view, and not what the line is long.
    pub fn marks(&self, from: f32, gap: f32, seen: &Rect) -> Vec<Pt> {
        let mut out = Vec::new();
        for (start, a, b) in self.inside(seen) {
            let end = start + dist(a, b);
            let first = ((start - from) / gap).ceil().max(0.0);
            let mut along = from + first * gap;
            while along < end {
                let t = (along - start) / (end - start);
                out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                along += gap;
            }
        }
        out
    }

    /// The parts of the line in `seen`, each with its distance along the line.
    pub fn inside(&self, seen: &Rect) -> Vec<(f32, Pt, Pt)> {
        let mut along = 0.0;
        let mut out = Vec::new();
        for w in self.points.windows(2) {
            let ((a, b), long) = ((w[0], w[1]), dist(w[0], w[1]));
            let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
            for (p, d, least, most) in [
                (a.0, b.0 - a.0, seen.x, seen.right()),
                (a.1, b.1 - a.1, seen.y, seen.bottom()),
            ] {
                if d == 0.0 {
                    if p < least || p > most {
                        t1 = -1.0;
                    }
                    continue;
                }
                let (u, v) = ((least - p) / d, (most - p) / d);
                (t0, t1) = (t0.max(u.min(v)), t1.min(u.max(v)));
            }
            if t0 < t1 {
                let at = |t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                out.push((along + long * t0, at(t0), at(t1)));
            }
            along += long;
        }
        out
    }

    pub fn distance(&self, p: Pt) -> f32 {
        if !self.bounds.inflate(12.0).contains(p) {
            return f32::MAX;
        }
        self.points
            .windows(2)
            .map(|w| segment_distance(w[0], w[1], p))
            .fold(f32::MAX, f32::min)
    }
}

/// Boxes that can be asked what covers a place, without asking each of them.
#[derive(Default)]
pub struct Boxes {
    all: Vec<Rect>,
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// Too large for the cells.
    large: Vec<u32>,
}

impl Boxes {
    const CELL: f32 = 256.0;
    /// The cells of one box, and the boxes that one place looks at. In a pile no place is free, and
    /// the first boxes say so as well as all.
    const MOST: usize = 64;

    fn cells(r: &Rect) -> Option<impl Iterator<Item = (i32, i32)>> {
        let cell = |v: f32| (v / Self::CELL).floor() as i32;
        let (x0, x1, y0, y1) = (cell(r.x), cell(r.right()), cell(r.y), cell(r.bottom()));
        let count = (i64::from(x1) - i64::from(x0) + 1) * (i64::from(y1) - i64::from(y0) + 1);
        (count <= Self::MOST as i64)
            .then(|| (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y))))
    }

    pub fn push(&mut self, r: Rect) {
        let i = self.all.len() as u32;
        self.all.push(r);
        match Self::cells(&r) {
            Some(cells) => cells.for_each(|c| self.cells.entry(c).or_default().push(i)),
            None => self.large.push(i),
        }
    }

    /// How much of this place the boxes cover.
    fn cover(&self, r: &Rect) -> f32 {
        let mut near: Vec<u32> = Vec::new();
        for list in Self::cells(r)
            .into_iter()
            .flatten()
            .filter_map(|c| self.cells.get(&c))
            .chain([&self.large])
        {
            near.extend(list.iter().take(Self::MOST));
        }
        near.sort_unstable();
        near.dedup();
        near.iter().map(|i| self.all[*i as usize].overlap(r)).sum()
    }
}

impl FromIterator<Rect> for Boxes {
    fn from_iter<T: IntoIterator<Item = Rect>>(all: T) -> Self {
        let mut boxes = Boxes::default();
        all.into_iter().for_each(|r| boxes.push(r));
        boxes
    }
}

fn dist(a: Pt, b: Pt) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn segment_distance(a: Pt, b: Pt, p: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = match len > 0.0 {
        true => (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0),
        false => 0.0,
    };
    dist((a.0 + dx * t, a.1 + dy * t), p)
}

/// The line of every edge, parallel to `doc.edges`. `None` is an edge with an end that is missing,
/// or an edge between a group and something inside it with nothing to draw.
pub fn paths(doc: &Doc, scene: &Scene) -> Vec<Option<Path>> {
    // Edges that join the same two items sit side by side.
    fn key(e: &Edge) -> (&str, &str) {
        match e.from <= e.to {
            true => (&e.from, &e.to),
            false => (&e.to, &e.from),
        }
    }
    let mut total: HashMap<(&str, &str), usize> = HashMap::new();
    for e in &doc.edges {
        *total.entry(key(e)).or_default() += 1;
    }
    let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
    doc.edges
        .iter()
        .map(|e| {
            let k = key(e);
            let n = total[&k];
            let i = seen.entry(k).or_default();
            let lane = (*i as f32 - (n - 1) as f32 / 2.0) * LANE;
            *i += 1;
            let (a, b) = (scene.find(&e.from)?, scene.find(&e.to)?);
            Some(route(&a, &b, e.from_side, e.to_side, e.route, lane))
        })
        .collect()
}

/// One edge between two boxes. `lane` moves both ends along their sides.
pub fn route(from: &Rect, to: &Rect, a: Side, b: Side, route: Route, lane: f32) -> Path {
    let auto = match from == to {
        true => (Side::Right, Side::Top),
        false => facing(from, to),
    };
    let a = if a == Side::Auto { auto.0 } else { a };
    let b = if b == Side::Auto { auto.1 } else { b };
    let along = |r: &Rect, side: Side| {
        let p = r.side(side);
        let (room, n) = match side {
            Side::Top | Side::Bottom => (r.w, normal(side)),
            _ => (r.h, normal(side)),
        };
        let lane = lane.clamp(-room * 0.4, room * 0.4);
        // Across the normal, on the same axis for both ends, so parallel lines do not cross.
        (p.0 + lane * n.1.abs(), p.1 + lane * n.0.abs())
    };
    free_route(along(from, a), Some(a), along(to, b), Some(b), route)
}

/// A line between two points that may each have a side. The live line of a connect drag has none
/// at its free end.
pub fn free_route(p: Pt, a: Option<Side>, q: Pt, b: Option<Side>, route: Route) -> Path {
    let away =
        |from: Pt, to: Pt| nearest_side(&Rect::new(from.0 - 0.5, from.1 - 0.5, 1.0, 1.0), to);
    let (na, nb) = (
        normal(a.unwrap_or_else(|| away(p, q))),
        normal(b.unwrap_or_else(|| away(q, p))),
    );
    match route {
        Route::Straight => Path::new(vec![p, q]),
        Route::Curve => {
            let lift = (dist(p, q) * 0.45).clamp(20.0, 140.0);
            let (c, d) = (
                (p.0 + na.0 * lift, p.1 + na.1 * lift),
                (q.0 + nb.0 * lift, q.1 + nb.1 * lift),
            );
            let steps = 28;
            Path::new(
                (0..=steps)
                    .map(|i| {
                        let t = i as f32 / steps as f32;
                        let u = 1.0 - t;
                        let f = |a: f32, b: f32, c: f32, d: f32| {
                            u * u * u * a
                                + 3.0 * u * u * t * b
                                + 3.0 * u * t * t * c
                                + t * t * t * d
                        };
                        (f(p.0, c.0, d.0, q.0), f(p.1, c.1, d.1, q.1))
                    })
                    .collect(),
            )
        }
        Route::Elbow => elbow(p, na, q, nb),
    }
}

/// The best right-angled run: the one that turns back least, then the shortest, then the one with
/// the fewest corners.
fn elbow(p: Pt, na: Pt, q: Pt, nb: Pt) -> Path {
    let s = (p.0 + na.0 * STUB, p.1 + na.1 * STUB);
    let e = (q.0 + nb.0 * STUB, q.1 + nb.1 * STUB);
    let mid = ((s.0 + e.0) / 2.0, (s.1 + e.1) / 2.0);
    let runs = [
        vec![p, (e.0, p.1), e, q],
        vec![p, (p.0, e.1), e, q],
        vec![p, s, (s.0, e.1), e, q],
        vec![p, s, (e.0, s.1), e, q],
        vec![p, s, (mid.0, s.1), (mid.0, e.1), e, q],
        vec![p, s, (s.0, mid.1), (e.0, mid.1), e, q],
    ];
    runs.into_iter()
        .map(tidy)
        .filter(|run| {
            run.windows(2)
                .all(|w| (w[0].0 - w[1].0).abs() < 0.01 || (w[0].1 - w[1].1).abs() < 0.01)
        })
        .map(|run| {
            let first = heading(run[0], run[1]);
            let last = heading(run[run.len() - 1], run[run.len() - 2]);
            // Leaving against the side's own direction crosses the box it leaves.
            let wrong = |d: Pt, n: Pt| {
                if d.0 * n.0 + d.1 * n.1 < 0.5 {
                    10_000.0
                } else {
                    0.0
                }
            };
            let back: f32 = run
                .windows(3)
                .map(|w| {
                    let (a, b) = (heading(w[0], w[1]), heading(w[1], w[2]));
                    if a.0 * b.0 + a.1 * b.1 < -0.5 {
                        5_000.0
                    } else {
                        0.0
                    }
                })
                .sum();
            let path = Path::new(run);
            let cost = wrong(first, na)
                + wrong(last, nb)
                + back
                + path.length
                + path.points.len() as f32 * 8.0;
            (cost, path)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, path)| path)
        .unwrap_or_else(|| Path::new(vec![p, q]))
}

fn heading(a: Pt, b: Pt) -> Pt {
    let d = dist(a, b).max(0.001);
    ((b.0 - a.0) / d, (b.1 - a.1) / d)
}

/// Drop the points that repeat or that sit on a straight run.
fn tidy(run: Vec<Pt>) -> Vec<Pt> {
    let mut out: Vec<Pt> = Vec::with_capacity(run.len());
    for p in run {
        if out.last().is_some_and(|l| dist(*l, p) < 0.5) {
            continue;
        }
        if out.len() >= 2 {
            let (a, b) = (
                heading(out[out.len() - 2], out[out.len() - 1]),
                heading(out[out.len() - 1], p),
            );
            if a.0 * b.0 + a.1 * b.1 > 0.999 {
                out.pop();
            }
        }
        out.push(p);
    }
    if out.len() == 1 {
        out.push(out[0]);
    }
    out
}

/// A frame point to a canvas point. `View::x` and `View::y` are the canvas point at the top-left of
/// the frame.
pub fn to_canvas(view: &View, p: Pt) -> Pt {
    (view.x + p.0 / view.zoom, view.y + p.1 / view.zoom)
}

pub fn to_frame(view: &View, p: Pt) -> Pt {
    ((p.0 - view.x) * view.zoom, (p.1 - view.y) * view.zoom)
}

/// Zoom by a factor and keep the canvas point under `anchor` where it is.
pub fn zoom_at(view: &View, factor: f32, anchor: Pt) -> View {
    let zoom = (view.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    let under = to_canvas(view, anchor);
    View {
        x: under.0 - anchor.0 / zoom,
        y: under.1 - anchor.1 / zoom,
        zoom,
    }
}

/// The view that shows a box whole. It never goes past `max` zoom: a small document reads
/// at its own size.
pub fn fit(content: &Rect, frame: (f32, f32), margin: f32, max: f32, align: FitAlign) -> View {
    let room = (
        (frame.0 - 2.0 * margin).max(1.0),
        (frame.1 - 2.0 * margin).max(1.0),
    );
    let zoom = (room.0 / content.w.max(1.0))
        .min(room.1 / content.h.max(1.0))
        .clamp(ZOOM_MIN, max);
    let (cx, cy) = content.centre();
    View {
        x: match align {
            FitAlign::Left | FitAlign::TopLeft => content.x - margin / zoom,
            _ => cx - frame.0 / 2.0 / zoom,
        },
        y: match align {
            FitAlign::Top | FitAlign::TopLeft => content.y - margin / zoom,
            _ => cy - frame.1 / 2.0 / zoom,
        },
        zoom,
    }
}

pub fn snap(value: f32, step: f32) -> f32 {
    match step > 0.0 {
        true => (value / step).round() * step,
        false => value,
    }
}

/// Apply one change that a script made. `View`, `Fit` and `Select` are the interface's own state
/// and change nothing here.
pub fn apply(doc: &mut Doc, op: Op) {
    fn put<T>(list: &mut Vec<T>, item: T, same: impl Fn(&T, &T) -> bool) {
        match list.iter_mut().find(|held| same(held, &item)) {
            Some(held) => *held = item,
            None => list.push(item),
        }
    }
    match op {
        Op::Reset { doc: new } => *doc = new,
        Op::Node { node } => put(&mut doc.nodes, node, |a, b| a.id == b.id),
        Op::Edge { edge } => put(&mut doc.edges, edge, |a, b| a.id == b.id),
        Op::Group { group } => put(&mut doc.groups, group, |a, b| a.id == b.id),
        Op::Remove { ids } => {
            let ids: HashSet<&String> = ids.iter().collect();
            doc.nodes.retain(|n| !ids.contains(&n.id));
            doc.groups.retain(|g| !ids.contains(&g.id));
            doc.edges
                .retain(|e| !ids.contains(&e.id) && !ids.contains(&e.from) && !ids.contains(&e.to));
        }
        Op::Order { ids } => {
            let rank: HashMap<&String, usize> = ids.iter().zip(0..).collect();
            doc.nodes
                .sort_by_key(|n| rank.get(&n.id).copied().unwrap_or(usize::MAX));
        }
        Op::Options { options } => doc.options = options,
        Op::View { .. } | Op::Fit { .. } | Op::Select { .. } => {}
    }
}

/// Apply many changes in the time of one walk over the document. The result is that of [`apply`] for
/// each in turn. Of the nodes, the edges and the groups that are new, each list takes `room` at most
/// over what it held. False when some did not fit.
pub fn apply_all(doc: &mut Doc, ops: Vec<Op>, most: usize) -> bool {
    /// One list, with a gap for each record that is gone.
    struct Slots<T> {
        held: Vec<Option<(T, usize)>>,
        at: HashMap<String, usize>,
        most: usize,
        fits: bool,
    }
    impl<T> Slots<T> {
        fn new(list: Vec<T>, id: impl Fn(&T) -> &String, most: usize) -> Self {
            // The first of two with one id is the one that a change finds.
            let mut at = HashMap::with_capacity(list.len());
            for (i, item) in list.iter().enumerate() {
                at.entry(id(item).clone()).or_insert(i);
            }
            Slots {
                held: list.into_iter().map(|item| Some((item, 0))).collect(),
                at,
                most,
                fits: true,
            }
        }
        fn put(&mut self, id: &str, item: T, when: usize) {
            match self.at.get(id) {
                Some(i) => self.held[*i] = Some((item, when)),
                None if self.at.len() >= self.most => self.fits = false,
                None => {
                    self.at.insert(id.to_string(), self.held.len());
                    self.held.push(Some((item, when)));
                }
            }
        }
        fn remove(&mut self, id: &str) {
            if let Some(i) = self.at.remove(id) {
                self.held[i] = None;
            }
        }
    }

    fn after(gone: &HashMap<String, usize>, id: &String, when: usize) -> bool {
        gone.get(id).is_none_or(|gone| *gone < when)
    }

    const FEW: usize = 8;
    let new = |n: usize| n + FEW <= most;
    if ops.len() <= FEW && new(doc.nodes.len()) && new(doc.edges.len()) && new(doc.groups.len()) {
        ops.into_iter().for_each(|op| apply(doc, op));
        return true;
    }
    let mut nodes = Slots::new(std::mem::take(&mut doc.nodes), |n: &Node| &n.id, most);
    let mut edges = Slots::new(std::mem::take(&mut doc.edges), |e: &Edge| &e.id, most);
    let mut groups = Slots::new(std::mem::take(&mut doc.groups), |g: &Group| &g.id, most);
    // When each id was last removed. An edge from before that goes with it.
    let mut gone: HashMap<String, usize> = HashMap::new();
    let mut orders: Vec<Vec<String>> = Vec::new();
    for (when, op) in ops.into_iter().enumerate().map(|(i, op)| (i + 1, op)) {
        match op {
            Op::Node { node } => nodes.put(&node.id.clone(), node, when),
            Op::Edge { edge } => {
                // One that went with its end comes back as a new one, at the end of the list.
                let i = edges.at.get(&edge.id);
                let old = i.and_then(|i| edges.held[*i].as_ref());
                if old.is_some_and(|(e, when)| {
                    !after(&gone, &e.from, *when) || !after(&gone, &e.to, *when)
                }) {
                    edges.remove(&edge.id);
                }
                edges.put(&edge.id.clone(), edge, when);
            }
            Op::Group { group } => groups.put(&group.id.clone(), group, when),
            Op::Remove { ids } => {
                for id in ids {
                    nodes.remove(&id);
                    edges.remove(&id);
                    groups.remove(&id);
                    gone.insert(id, when);
                }
            }
            Op::Order { ids } => orders.push(ids),
            op => apply(doc, op),
        }
    }
    let fits = nodes.fits && edges.fits && groups.fits;
    // Two records of one document can have one id, and a removal takes both.
    let after = |id: &String, when: usize| after(&gone, id, when);
    let stays = |e: &Edge, when| after(&e.id, when) && after(&e.from, when) && after(&e.to, when);
    let held = nodes.held.into_iter().flatten();
    doc.nodes = held.filter(|n| after(&n.0.id, n.1)).map(|n| n.0).collect();
    let held = groups.held.into_iter().flatten();
    doc.groups = held.filter(|g| after(&g.0.id, g.1)).map(|g| g.0).collect();
    let held = edges.held.into_iter().flatten();
    doc.edges = held.filter(|e| stays(&e.0, e.1)).map(|e| e.0).collect();
    // A message has one order. Each one sorts everything, so of many only the last few count.
    let skip = orders.len().saturating_sub(FEW);
    for ids in orders.into_iter().skip(skip) {
        apply(doc, Op::Order { ids });
    }
    fits
}

/// Apply what the user did, so the interface shows it before the script has heard of it. The SDK
/// makes the same change in its own copy.
///
/// `index` counts the nodes of the group without the node that moves.
pub fn commit(doc: &mut Doc, event: &CanvasEvent) {
    match event {
        CanvasEvent::Move { nodes, groups } => {
            // Those that keep their place in the order go in one walk.
            let mut stay: HashMap<&str, &Moved> = HashMap::new();
            for moved in nodes {
                match moved.index {
                    Some(_) => place(doc, moved),
                    None => {
                        stay.insert(&moved.id, moved);
                    }
                }
            }
            for n in &mut doc.nodes {
                if let Some(moved) = stay.get(n.id.as_str()) {
                    (n.x, n.y, n.group) = (moved.x, moved.y, moved.group.clone());
                }
            }
            let groups: HashMap<&str, &crate::canvas::MovedGroup> =
                groups.iter().map(|g| (g.id.as_str(), g)).collect();
            for g in &mut doc.groups {
                if let Some(moved) = groups.get(g.id.as_str()) {
                    (g.x, g.y) = (moved.x, moved.y);
                }
            }
        }
        CanvasEvent::Resize { id, w, h } => {
            if let Some(n) = doc.nodes.iter_mut().find(|n| n.id == *id) {
                (n.w, n.h) = (*w, *h);
            }
        }
        _ => {}
    }
}

fn place(doc: &mut Doc, moved: &Moved) {
    let Some(from) = doc.nodes.iter().position(|n| n.id == moved.id) else {
        return;
    };
    let node = &mut doc.nodes[from];
    (node.x, node.y, node.group) = (moved.x, moved.y, moved.group.clone());
    if let Some(index) = moved.index {
        let node = doc.nodes.remove(from);
        let mates: Vec<usize> = (0..doc.nodes.len())
            .filter(|i| doc.nodes[*i].group == moved.group)
            .collect();
        let to = match (mates.get(index), mates.last()) {
            (Some(at), _) => *at,
            (None, Some(last)) => last + 1,
            (None, None) => doc.nodes.len(),
        };
        doc.nodes.insert(to, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, x: f32, y: f32, group: Option<&str>) -> Node {
        Node {
            id: id.into(),
            x,
            y,
            w: 100.0,
            h: 40.0,
            group: group.map(Into::into),
            ..Default::default()
        }
    }

    fn lane(id: &str, x: f32, layout: GroupLayout) -> Group {
        Group {
            id: id.into(),
            x,
            w: 220.0,
            h: 100.0,
            layout,
            pad: 10.0,
            gap: 10.0,
            ..Default::default()
        }
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_column_stacks_and_grows() {
        let doc = Doc {
            nodes: (0..4)
                .map(|i| node(&format!("n{i}"), 0.0, 0.0, Some("a")))
                .collect(),
            groups: vec![lane("a", 50.0, GroupLayout::Column)],
            ..Default::default()
        };
        let s = Scene::new(&doc, &set(&[]));
        assert_eq!(s.nodes[0], Rect::new(60.0, 10.0, 200.0, 40.0));
        assert_eq!(s.nodes[3].y, 160.0);
        assert_eq!(s.groups[0], Rect::new(50.0, 0.0, 220.0, 210.0));
        // A carried node leaves the flow and the rest close up.
        let s = Scene::new(&doc, &set(&["n1"]));
        assert_eq!(s.nodes[2].y, 60.0);
    }

    #[test]
    fn a_grid_wraps_and_a_row_widens() {
        let mut doc = Doc {
            nodes: (0..3)
                .map(|i| node(&format!("n{i}"), 0.0, 0.0, Some("a")))
                .collect(),
            groups: vec![lane("a", 0.0, GroupLayout::Grid)],
            ..Default::default()
        };
        let s = Scene::new(&doc, &set(&[]));
        assert_eq!(s.nodes[1], Rect::new(115.0, 10.0, 95.0, 40.0));
        assert_eq!(s.nodes[2], Rect::new(10.0, 60.0, 95.0, 40.0));
        doc.groups[0].layout = GroupLayout::Row;
        let s = Scene::new(&doc, &set(&[]));
        assert_eq!(s.groups[0].w, 340.0);
    }

    #[test]
    fn a_fence_follows_its_nodes_and_nests() {
        let mut outer = lane("o", 0.0, GroupLayout::Free);
        outer.title = "Outer".into();
        let mut inner = lane("i", 300.0, GroupLayout::Column);
        inner.group = Some("o".into());
        let doc = Doc {
            nodes: vec![
                node("a", 0.0, 0.0, Some("o")),
                node("b", 0.0, 0.0, Some("i")),
            ],
            groups: vec![outer, inner],
            ..Default::default()
        };
        let s = Scene::new(&doc, &set(&[]));
        assert_eq!(s.groups[0], Rect::new(-10.0, -30.0, 540.0, 140.0));
        assert_eq!(s.depth, vec![0, 1]);
        assert_eq!(s.nodes_in(Item::Group(0)), vec![0, 1]);
        assert_eq!(s.drop_group(&doc, (310.0, 50.0), &set(&[])), Some(1));
    }

    #[test]
    fn a_free_group_inside_a_column_moves_with_its_nodes() {
        let mut inner = lane("i", 0.0, GroupLayout::Free);
        inner.group = Some("c".into());
        let doc = Doc {
            nodes: vec![node("a", 900.0, 900.0, Some("i"))],
            groups: vec![lane("c", 0.0, GroupLayout::Column), inner],
            ..Default::default()
        };
        let s = Scene::new(&doc, &set(&[]));
        assert_eq!((s.nodes[0].x, s.nodes[0].y), (20.0, 20.0));
    }

    #[test]
    fn a_cycle_of_groups_ends() {
        let mut a = lane("a", 0.0, GroupLayout::Free);
        let mut b = lane("b", 0.0, GroupLayout::Free);
        a.group = Some("b".into());
        b.group = Some("a".into());
        let doc = Doc {
            groups: vec![a, b],
            ..Default::default()
        };
        assert_eq!(Scene::new(&doc, &set(&[])).groups.len(), 2);
    }

    #[test]
    fn an_insertion_counts_without_the_carried_node() {
        let mut doc = Doc {
            nodes: (0..3)
                .map(|i| node(&format!("n{i}"), 0.0, 0.0, Some("a")))
                .collect(),
            groups: vec![
                lane("a", 0.0, GroupLayout::Column),
                lane("b", 300.0, GroupLayout::Column),
            ],
            ..Default::default()
        };
        let carried = set(&["n0"]);
        let s = Scene::new(&doc, &carried);
        let (index, _) = s.insertion(&doc, 0, (50.0, 55.0), &carried).unwrap();
        assert_eq!(index, 1);
        commit(
            &mut doc,
            &CanvasEvent::Move {
                nodes: vec![Moved {
                    id: "n0".into(),
                    x: 0.0,
                    y: 0.0,
                    group: Some("a".into()),
                    index: Some(1),
                }],
                groups: Vec::new(),
            },
        );
        let order: Vec<_> = doc.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(order, ["n1", "n0", "n2"]);
        assert_eq!(s.insertion(&doc, 1, (350.0, 50.0), &carried).unwrap().0, 0);
    }

    #[test]
    fn an_elbow_has_right_angles_and_leaves_outward() {
        let a = Rect::new(0.0, 0.0, 100.0, 40.0);
        for b in [
            Rect::new(300.0, 200.0, 100.0, 40.0),
            Rect::new(-300.0, 10.0, 100.0, 40.0),
            Rect::new(20.0, 300.0, 100.0, 40.0),
            Rect::new(110.0, -200.0, 100.0, 40.0),
        ] {
            for (from, to) in [
                (Side::Auto, Side::Auto),
                (Side::Right, Side::Left),
                (Side::Bottom, Side::Right),
            ] {
                let p = route(&a, &b, from, to, Route::Elbow, 0.0);
                for w in p.points.windows(2) {
                    assert!((w[0].0 - w[1].0).abs() < 0.01 || (w[0].1 - w[1].1).abs() < 0.01);
                }
                if from != Side::Auto {
                    let d = heading(p.points[0], p.points[1]);
                    let n = normal(from);
                    assert!(d.0 * n.0 + d.1 * n.1 > 0.9, "{from:?} {b:?} {:?}", p.points);
                }
            }
        }
    }

    #[test]
    fn auto_sides_face_the_other_box() {
        let a = Rect::new(0.0, 0.0, 300.0, 40.0);
        assert_eq!(
            facing(&a, &Rect::new(200.0, 100.0, 300.0, 40.0)),
            (Side::Bottom, Side::Top)
        );
        assert_eq!(
            facing(&a, &Rect::new(400.0, 30.0, 100.0, 40.0)),
            (Side::Right, Side::Left)
        );
    }

    #[test]
    fn parallel_edges_do_not_overlap() {
        let edge = |id: &str, from: &str, to: &str| Edge {
            id: id.into(),
            from: from.into(),
            to: to.into(),
            route: Route::Straight,
            ..Default::default()
        };
        let doc = Doc {
            nodes: vec![node("a", 0.0, 0.0, None), node("b", 300.0, 0.0, None)],
            edges: vec![
                edge("1", "a", "b"),
                edge("2", "b", "a"),
                edge("3", "a", "gone"),
            ],
            ..Default::default()
        };
        let p = paths(&doc, &Scene::new(&doc, &set(&[])));
        assert_eq!(p[0].as_ref().unwrap().points[0].1, 12.0);
        assert_eq!(p[1].as_ref().unwrap().points[0].1, 28.0);
        assert!(p[2].is_none());
    }

    #[test]
    fn a_hit_prefers_the_top_node_then_an_edge_then_a_group() {
        let mut round = node("r", 0.0, 0.0, Some("g"));
        round.shape = Shape::Ellipse;
        let mut held = node("s", 200.0, 0.0, Some("g"));
        held.surface = Some("x".into());
        held.h = 200.0;
        let doc = Doc {
            nodes: vec![round, held],
            edges: vec![Edge {
                id: "e".into(),
                from: "r".into(),
                to: "s".into(),
                route: Route::Straight,
                ..Default::default()
            }],
            groups: vec![lane("g", 0.0, GroupLayout::Free)],
            ..Default::default()
        };
        let s = Scene::new(&doc, &set(&[]));
        let p = paths(&doc, &s);
        let at = |x, y| hit(&doc, &s, &p, (x, y), 4.0);
        assert_eq!(at(50.0, 20.0), Hit::Node(0));
        assert_eq!(at(1.0, 1.0), Hit::Group(0));
        assert_eq!(at(250.0, 10.0), Hit::Node(1));
        assert_eq!(at(250.0, 90.0), Hit::Body(1));
        // The frame round the surface is the node's.
        assert_eq!(at(202.0, 90.0), Hit::Node(1));
        assert_eq!(at(250.0, 198.0), Hit::Node(1));
        assert_eq!(at(150.0, 60.0), Hit::Edge(0));
        assert_eq!(at(900.0, 60.0), Hit::Ground);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let v = View {
            x: 10.0,
            y: 20.0,
            zoom: 1.0,
        };
        let before = to_canvas(&v, (200.0, 100.0));
        let v = zoom_at(&v, 1.5, (200.0, 100.0));
        let after = to_canvas(&v, (200.0, 100.0));
        assert!((before.0 - after.0).abs() < 0.01 && (before.1 - after.1).abs() < 0.01);
        let f = fit(
            &Rect::new(0.0, 0.0, 2000.0, 100.0),
            (1000.0, 500.0),
            0.0,
            1.0,
            FitAlign::Centre,
        );
        assert_eq!(f.zoom, 0.5);
        assert_eq!(to_frame(&f, (0.0, 0.0)).0, 0.0);
    }

    #[test]
    fn a_fit_can_hold_the_content_at_the_top_and_the_left() {
        let content = Rect::new(100.0, 200.0, 400.0, 100.0);
        let corner = |align| {
            let v = fit(&content, (1000.0, 800.0), 40.0, 1.0, align);
            to_frame(&v, (content.x, content.y))
        };
        assert_eq!(corner(FitAlign::Centre), (300.0, 350.0));
        assert_eq!(corner(FitAlign::Top), (300.0, 40.0));
        assert_eq!(corner(FitAlign::Left), (40.0, 350.0));
        assert_eq!(corner(FitAlign::TopLeft), (40.0, 40.0));
        // The margin is the same on the screen at any zoom.
        let v = fit(&content, (280.0, 800.0), 40.0, 1.0, FitAlign::TopLeft);
        assert_eq!(
            (v.zoom, to_frame(&v, (content.x, content.y))),
            (0.5, (40.0, 40.0))
        );
    }

    #[test]
    fn followers_go_in_chains_and_a_ring_ends() {
        let follow = |id: &str, of: &str| Node {
            follow: Some(of.into()),
            ..node(id, 0.0, 0.0, None)
        };
        let doc = Doc {
            nodes: vec![
                node("a", 0.0, 0.0, None),
                follow("b", "a"),
                follow("c", "b"),
                follow("ring", "gnir"),
                follow("gnir", "ring"),
                follow("lost", "gone"),
            ],
            ..Default::default()
        };
        assert_eq!(followers(&doc, &[0].into()), [(1, 0), (2, 0)]);
        assert_eq!(followers(&doc, &[0, 1].into()), [(2, 1)]);
        assert_eq!(followers(&doc, &[2].into()), []);
        assert_eq!(followers(&doc, &[3].into()), [(4, 3)]);
    }

    #[test]
    fn a_label_leaves_the_boxes_and_stays_near_the_middle() {
        let path = Path::new(vec![(0.0, 0.0), (400.0, 0.0)]);
        let size = (40.0, 14.0);
        let label = |boxes: &[Rect]| path.label(size, &boxes.iter().copied().collect());
        assert_eq!(label(&[]), (200.0, 0.0));
        // A box over the middle, a little to the left: the label goes right of it.
        let over = Rect::new(150.0, -30.0, 80.0, 60.0);
        assert_eq!(label(&[over]), (250.0, 0.0));
        // No free place: where it covers least.
        let all = Rect::new(-50.0, -30.0, 500.0, 60.0);
        assert_eq!(label(&[all]), (200.0, 0.0));
    }

    #[test]
    fn marks_and_labels_cost_what_is_in_view() {
        let path = Path::new(vec![(0.0, 0.0), (300.0, 0.0), (300.0, 200.0)]);
        let all = Rect::new(-10.0, -10.0, 1000.0, 1000.0);
        let old: Vec<Pt> = (0..10).map(|i| path.at(20.0 + i as f32 * 50.0)).collect();
        let new = path.marks(20.0, 50.0, &all);
        assert_eq!(new.len(), old.len());
        for (a, b) in new.iter().zip(&old) {
            assert!(dist(*a, *b) < 0.01, "{a:?} {b:?}");
        }
        // A line of two million units has the marks that are in view, and its label ends.
        let far = Path::new(vec![(-1e6, 5.0), (1e6, 5.0)]);
        let few = far
            .marks(0.0, 50.0, &Rect::new(0.0, 0.0, 500.0, 10.0))
            .len();
        assert!((10..=11).contains(&few), "{few}");
        assert_eq!(far.marks(0.0, 50.0, &Rect::new(0.0, 6.0, 500.0, 10.0)), []);
        let wall: Boxes = [Rect::new(-1e6, -50.0, 2e6, 100.0)].into_iter().collect();
        assert_eq!(far.label((40.0, 14.0), &wall), (0.0, 5.0));
    }

    #[test]
    fn many_changes_at_once_are_the_changes_in_turn() {
        // A small generator, so that each run makes the same lists.
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for _ in 0..200 {
            let mut ops = Vec::new();
            for _ in 0..40 {
                let (id, x) = (format!("n{}", next(6)), next(100) as f32);
                ops.push(match next(8) {
                    0..=2 => Op::Node {
                        node: node(&id, x, 0.0, None),
                    },
                    3 | 4 => Op::Edge {
                        edge: Edge {
                            id: format!("e{}", next(6)),
                            from: id,
                            to: format!("n{}", next(6)),
                            ..Default::default()
                        },
                    },
                    5 => Op::Group {
                        group: lane(&format!("g{}", next(3)), x, GroupLayout::Free),
                    },
                    _ => Op::Remove {
                        ids: vec![id, format!("e{}", next(6)), format!("g{}", next(3))],
                    },
                });
            }
            ops.push(Op::Order {
                ids: vec!["n3".into(), "n1".into()],
            });
            let (mut one, mut all) = (Doc::default(), Doc::default());
            ops.iter().for_each(|op| apply(&mut one, op.clone()));
            assert!(apply_all(&mut all, ops, 100));
            assert_eq!(one, all);
        }
        let nodes = (0..20).map(|i| Op::Node {
            node: node(&format!("n{i}"), 0.0, 0.0, None),
        });
        let mut doc = Doc::default();
        assert!(!apply_all(&mut doc, nodes.collect(), 15));
        assert_eq!(doc.nodes.len(), 15);
    }

    #[test]
    fn a_long_chain_and_a_deep_nest_are_one_walk() {
        let n = 50_000;
        let follow = |i: usize| Node {
            follow: Some(format!("{}", (i + 1) % n)),
            ..node(&i.to_string(), 0.0, 0.0, None)
        };
        let doc = Doc {
            nodes: (0..n).map(follow).collect(),
            ..Default::default()
        };
        let begun = std::time::Instant::now();
        let all = followers(&doc, &[5].into());
        assert_eq!((all.len(), all[0]), (n - 1, (0, 5)));
        let group = |i: usize| Group {
            group: Some(format!("{}", i + 1)),
            ..lane(&i.to_string(), 0.0, GroupLayout::Free)
        };
        let doc = Doc {
            groups: (0..n).map(group).collect(),
            ..Default::default()
        };
        assert_eq!(nesting(&doc).1[0], n - 1);
        assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
    }

    #[test]
    fn removing_a_node_takes_its_edges() {
        let mut doc = Doc {
            nodes: vec![node("a", 0.0, 0.0, None), node("b", 0.0, 0.0, None)],
            edges: vec![Edge {
                id: "e".into(),
                from: "a".into(),
                to: "b".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        apply(
            &mut doc,
            Op::Remove {
                ids: vec!["b".into()],
            },
        );
        assert!(doc.edges.is_empty() && doc.nodes.len() == 1);
        apply(
            &mut doc,
            Op::Node {
                node: node("a", 5.0, 5.0, None),
            },
        );
        assert_eq!(doc.nodes[0].x, 5.0);
    }
}
