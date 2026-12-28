//! One canvas: the document a script sent, the view on it, and what the pointer is doing to it.
//!
//! Nothing here draws. `draw` turns a [`Picture`] of this into elements, and the input methods below
//! take points in the frame and answer the events to send. A move is made in the document at once,
//! so the board never waits for the script, and it is reported once, on drop.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{FocusHandle, Keystroke, Modifiers, MouseButton};
use kubiq_spaces::canvas::{
    CanvasEvent, Doc, FitAlign, GroupLayout, Moved, MovedGroup, Op, Side, View,
};
use kubiq_spaces::canvas_layout::{self as geo, Hit, Item, Path, Pt, Rect, Scene};
use kubiq_spaces::limits::{self, Over};

pub mod draw;
mod edges;
mod node;

/// How far the pointer moves, in pixels, before a press is a drag.
const DRAG_FROM: f32 = 4.0;
/// How near a port or a handle the pointer has to be, in pixels.
const NEAR: f32 = 9.0;
/// The gap round the content when it is fitted.
const FIT_MARGIN: f32 = 40.0;
pub const MINIMAP: (f32, f32) = (184.0, 118.0);

pub struct CanvasState {
    pub doc: Rc<Doc>,
    pub view: View,
    pub focus: FocusHandle,
    pub selection: Rc<Vec<String>>,
    /// The same ids as a set, for a frame. It is of the selection beside it.
    picked: (Rc<Vec<String>>, Rc<HashSet<String>>),
    /// Why the document is not laid out.
    over: Option<Over>,
    /// The script added more than the interface keeps, so the document has a hole until a reset.
    cut: bool,
    scene: Rc<Scene>,
    paths: Rc<Vec<Option<Path>>>,
    /// Where the label of each edge stands.
    labels: Rc<Vec<Pt>>,
    dirty: bool,
    /// The frame in window coordinates, from the last time it was drawn.
    frame: Rect,
    /// A fit that waits for a frame: the first one, or one a script asked for while hidden.
    fit: Option<Fit>,
    /// The last fit, while nothing else has set the view. A locked canvas keeps to it.
    held: Option<Fit>,
    hover: Option<Item>,
    /// The pointer is in the surface of a node, so a click would not take the node.
    in_body: bool,
    gesture: Option<Gesture>,
    space: bool,
    /// The user panned or zoomed since the last report.
    by_user: bool,
    /// The view and the size of the last report.
    told: (View, f32, f32),
}

#[derive(Clone, Default)]
struct Fit {
    ids: Vec<String>,
    align: FitAlign,
}

#[derive(Clone)]
enum Gesture {
    Pan {
        last: Pt,
    },
    /// The button is down and the pointer has not gone far enough to be a drag.
    Press {
        from: Pt,
        hit: Hit,
        was_selected: bool,
        clicks: usize,
        shift: bool,
    },
    Move(Box<Carry>),
    Marquee {
        from: Pt,
        to: Pt,
        base: Vec<String>,
    },
    Resize {
        node: usize,
        from: Pt,
        size: (f32, f32),
        across: bool,
        down: bool,
    },
    Connect {
        from: Item,
        side: Side,
        to: Pt,
        over: Option<Item>,
    },
    Minimap,
}

/// What is in the air.
#[derive(Clone)]
struct Carry {
    /// The outermost items that move. What a group holds moves with it.
    items: Vec<Item>,
    nodes: HashSet<String>,
    /// Those of `nodes` that only follow, and that a drop does not put into another group.
    stay: HashSet<String>,
    /// The item under the hand. Its corner snaps, and the rest keeps its distance to it.
    lead: String,
    from: Pt,
    at: Pt,
    origin: Rc<Scene>,
    drop: Option<Drop>,
}

#[derive(Clone, Copy, PartialEq)]
struct Drop {
    group: usize,
    index: Option<usize>,
    mark: Option<Rect>,
}

/// What one frame draws. Cheap to take: the document and the geometry are shared.
#[derive(Clone)]
pub struct Picture {
    pub doc: Rc<Doc>,
    pub scene: Rc<Scene>,
    pub paths: Rc<Vec<Option<Path>>>,
    pub labels: Rc<Vec<Pt>>,
    pub view: View,
    pub selection: Rc<Vec<String>>,
    /// The ids of `selection`, to ask for one.
    pub selected: Rc<HashSet<String>>,
    pub hover: Option<Item>,
    pub in_body: bool,
    /// Nodes in the air, drawn last and lifted.
    pub carried: HashSet<usize>,
    pub drop_group: Option<usize>,
    pub drop_mark: Option<Rect>,
    pub marquee: Option<Rect>,
    /// A connect drag: the line, and the item it would join.
    pub live: Option<(Path, Option<Rect>)>,
    pub busy: bool,
    pub panning: bool,
}

impl CanvasState {
    pub fn new(focus: FocusHandle) -> Self {
        CanvasState {
            doc: Rc::default(),
            view: View::default(),
            focus,
            selection: Rc::default(),
            picked: Default::default(),
            over: None,
            cut: false,
            scene: Rc::default(),
            paths: Rc::default(),
            labels: Rc::default(),
            dirty: true,
            frame: Rect::default(),
            fit: Some(Fit::default()),
            held: None,
            hover: None,
            in_body: false,
            gesture: None,
            space: false,
            by_user: false,
            told: Default::default(),
        }
    }

    /// Take changes of the script. Many messages in one call cost one walk over the document.
    pub fn apply(&mut self, ops: Vec<Op>) {
        // The changes of the records, until something needs the document that they make.
        let mut edits = Vec::new();
        let mut ids_go = false;
        for op in ops {
            match op {
                Op::View { view } => {
                    let zoom = match view.zoom > 0.0 {
                        true => view.zoom.clamp(geo::ZOOM_MIN, geo::ZOOM_MAX),
                        false => self.view.zoom,
                    };
                    self.view = View { zoom, ..view };
                    (self.fit, self.held) = (None, None);
                }
                Op::Fit { ids, align } => self.fit = Some(Fit { ids, align }),
                Op::Select { ids } => self.selection = Rc::new(ids),
                Op::Reset { doc } => {
                    self.edit(std::mem::take(&mut edits));
                    (self.cut, ids_go) = (false, true);
                    // The view and the fit belong to the first document. A later reset is an edit.
                    if self.doc.nodes.is_empty() && self.doc.groups.is_empty() {
                        match (doc.view, doc.options.fit) {
                            (Some(view), _) => (self.view, self.fit) = (view, None),
                            (None, true) => self.fit = Some(Fit::default()),
                            (None, false) => self.fit = None,
                        }
                    }
                    self.doc = Rc::new(doc);
                }
                Op::Options { options } => {
                    if !options.fit && self.frame == Rect::default() {
                        self.fit = None;
                    }
                    Rc::make_mut(&mut self.doc).options = options;
                }
                op => {
                    ids_go |= matches!(op, Op::Remove { .. });
                    edits.push(op);
                }
            }
        }
        self.edit(edits);
        self.keep_known(ids_go);
        self.hover = None;
        self.dirty = true;
        self.over = match self.cut {
            true => self.outgrown().or(self.over),
            false => limits::canvas_ok(&self.doc).err(),
        };
        if self.over.is_some() {
            // Nothing is laid out, so nothing can be in the air.
            self.gesture = None;
            return;
        }
        if let Some(Gesture::Move(carry)) = &mut self.gesture {
            let scene = Scene::new(&self.doc, &HashSet::new());
            let ids: Vec<Item> = carry.nodes.iter().filter_map(|id| scene.item(id)).collect();
            if ids.len() != carry.nodes.len()
                || carry.items.iter().any(|i| matches!(i, Item::Group(_)))
            {
                self.gesture = None;
            } else {
                carry.items = ids;
                carry.origin = Rc::new(scene);
            }
        } else if !matches!(
            self.gesture,
            Some(Gesture::Pan { .. } | Gesture::Minimap | Gesture::Marquee { .. })
        ) {
            self.gesture = None;
        }
    }

    fn edit(&mut self, ops: Vec<Op>) {
        if ops.is_empty() {
            return;
        }
        let most = limits::NODES.max(limits::EDGES) * limits::HELD;
        self.cut |= !geo::apply_all(Rc::make_mut(&mut self.doc), ops, most);
    }

    /// Take the ids that the document does not have out of the selection. A script can select an id
    /// that it never made, so a new selection is looked at too.
    fn keep_known(&mut self, ids_go: bool) {
        let seen = Rc::ptr_eq(&self.selection, &self.picked.0);
        if self.selection.is_empty() || (seen && !ids_go) {
            return;
        }
        let known: HashSet<&str> = self.ids().collect();
        if self.selection.iter().any(|id| !known.contains(id.as_str())) {
            let kept = self
                .selection
                .iter()
                .filter(|id| known.contains(id.as_str()))
                .cloned()
                .collect();
            self.selection = Rc::new(kept);
        }
    }

    /// The list that the script made larger than the interface keeps.
    fn outgrown(&self) -> Option<Over> {
        let lists = [
            ("nodes", self.doc.nodes.len(), limits::NODES),
            ("edges", self.doc.edges.len(), limits::EDGES),
            ("groups", self.doc.groups.len(), limits::GROUPS),
        ];
        let most = lists.into_iter().max_by_key(|(_, size, _)| *size)?;
        Over::check(most.0, most.1, most.2).err()
    }

    /// The script gave more bytes than the interface keeps. The canvas is empty until a reset.
    pub fn drop_all(&mut self, over: Over) {
        self.doc = Rc::default();
        (self.over, self.cut, self.dirty) = (Some(over), true, true);
        (self.gesture, self.hover, self.selection) = (None, None, Rc::default());
    }

    /// Why the canvas shows a message and not its content.
    pub fn over(&self) -> Option<Over> {
        self.over
    }

    fn ids(&self) -> impl Iterator<Item = &str> {
        let (n, g, e) = (&self.doc.nodes, &self.doc.groups, &self.doc.edges);
        n.iter()
            .map(|n| n.id.as_str())
            .chain(g.iter().map(|g| g.id.as_str()))
            .chain(e.iter().map(|e| e.id.as_str()))
    }

    /// Bring the geometry up to date with the document and with what is in the air.
    fn refresh(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if self.over.is_some() {
            (self.scene, self.paths, self.labels) = Default::default();
            return;
        }
        let scene = match &self.gesture {
            Some(Gesture::Move(carry)) => {
                let mut scene = Scene::new(&self.doc, &carry.nodes);
                // A fence keeps its shape while one of its nodes is away, so the user can see what
                // the node leaves.
                for (i, g) in self.doc.groups.iter().enumerate() {
                    if g.layout == GroupLayout::Free {
                        scene.groups[i] = carry.origin.groups[i];
                    }
                }
                let d = (carry.at.0 - carry.from.0, carry.at.1 - carry.from.1);
                for item in &carry.items {
                    match item {
                        Item::Node(i) => scene.nodes[*i] = carry.origin.nodes[*i].shift(d),
                        group => {
                            let now = scene.rect(*group);
                            let to = carry.origin.rect(*group).shift(d);
                            scene.move_by(*group, (to.x - now.x, to.y - now.y));
                        }
                    }
                }
                scene
            }
            Some(Gesture::Resize { node, size, .. }) => {
                let mut scene = Scene::new(&self.doc, &HashSet::new());
                if let Some(r) = scene.nodes.get_mut(*node) {
                    (r.w, r.h) = *size;
                }
                scene
            }
            _ => Scene::new(&self.doc, &HashSet::new()),
        };
        self.paths = Rc::new(geo::paths(&self.doc, &scene));
        self.labels = Rc::new(edges::places(&self.doc, &scene, &self.paths));
        self.scene = Rc::new(scene);
    }

    /// The picture for a frame of this size, at this place in the window.
    pub fn picture(&mut self, frame: Rect) -> Picture {
        let changed = self.dirty || (frame.w, frame.h) != (self.frame.w, self.frame.h);
        self.refresh();
        self.frame = frame;
        if changed && self.locked() && self.fit.is_none() {
            self.fit = self.held.clone();
        }
        if let Some(fit) = self.fit.take_if(|_| frame.w > 1.0 && frame.h > 1.0) {
            if let Some(bounds) = self.scene.bounds(&fit.ids) {
                // A fitted item keeps its own size at most, so a small board is not blown up.
                let room = (frame.w, frame.h);
                self.view = geo::fit(&bounds, room, FIT_MARGIN, 1.0, fit.align);
            }
            self.held = Some(fit);
        }
        if !Rc::ptr_eq(&self.selection, &self.picked.0) {
            let set = self.selection.iter().cloned().collect();
            self.picked = (self.selection.clone(), Rc::new(set));
        }
        let mut picture = Picture {
            doc: self.doc.clone(),
            scene: self.scene.clone(),
            paths: self.paths.clone(),
            labels: self.labels.clone(),
            view: self.view,
            selection: self.selection.clone(),
            selected: self.picked.1.clone(),
            hover: self.hover,
            in_body: self.in_body,
            carried: HashSet::new(),
            drop_group: None,
            drop_mark: None,
            marquee: None,
            live: None,
            busy: self.gesture.is_some(),
            panning: self.space || matches!(self.gesture, Some(Gesture::Pan { .. })),
        };
        match &self.gesture {
            Some(Gesture::Move(carry)) => {
                picture.carried = carry
                    .items
                    .iter()
                    .flat_map(|i| self.scene.nodes_in(*i))
                    .collect();
                picture.drop_group = carry.drop.map(|d| d.group);
                picture.drop_mark = carry.drop.and_then(|d| d.mark);
            }
            Some(Gesture::Marquee { from, to, .. }) => {
                picture.marquee = Some(Rect::between(*from, *to));
            }
            Some(Gesture::Connect {
                from,
                side,
                to,
                over,
            }) => {
                let start = self.scene.rect(*from).side(*side);
                let over = over.map(|i| self.scene.rect(i));
                let (end, end_side) = match over {
                    Some(r) => {
                        let s = geo::nearest_side(&r, *to);
                        (r.side(s), Some(s))
                    }
                    None => (*to, None),
                };
                let path = geo::free_route(start, Some(*side), end, end_side, Default::default());
                picture.live = Some((path, over));
            }
            _ => {}
        }
        picture
    }

    /// The view and the size, when they are not those of the last report. Ask after a frame.
    pub fn report(&mut self) -> Option<CanvasEvent> {
        let Rect { w, h, .. } = self.frame;
        let by_user = std::mem::take(&mut self.by_user);
        let now = (self.view, w, h);
        if w <= 1.0 || h <= 1.0 || self.told == now {
            return None;
        }
        let resized = (self.told.1, self.told.2) != (w, h);
        self.told = now;
        let View { x, y, zoom } = self.view;
        Some(CanvasEvent::View {
            x,
            y,
            w: w / zoom,
            h: h / zoom,
            zoom,
            resized,
            own: !resized && !by_user,
        })
    }

    fn at(&self, p: Pt) -> Pt {
        geo::to_canvas(&self.view, p)
    }

    /// A window point as a point in the frame.
    pub fn local(&self, x: f32, y: f32) -> Pt {
        (x - self.frame.x, y - self.frame.y)
    }

    /// Forget where the frame was. A canvas that is still not placed after the next frame is not on
    /// the screen. Give the answer back to [`Self::place_back`] then.
    pub fn unplace(&mut self) -> Rect {
        std::mem::take(&mut self.frame)
    }

    /// Put the old frame back where no draw gave a new one. True when a draw did.
    pub fn place_back(&mut self, old: Rect) -> bool {
        let drawn = self.frame != Rect::default();
        if !drawn {
            self.frame = old;
        }
        drawn
    }

    /// The window point that a click on this node or group goes to. `Err` holds why there is none.
    ///
    /// A node with a surface is clicked on its head, because its body belongs to the surface.
    pub fn point_of(&mut self, id: &str) -> Result<Pt, &'static str> {
        self.refresh();
        let item = self.scene.item(id).ok_or("is not on the canvas")?;
        let r = self.scene.rect(item);
        let headed = match item {
            Item::Node(i) => self.doc.nodes[i].surface.is_some(),
            Item::Group(_) => true,
        };
        let y = match headed {
            true => r.y + (geo::SURFACE_HEAD / 2.0).min(r.h / 2.0),
            false => r.centre().1,
        };
        let (x, y) = geo::to_frame(&self.view, (r.centre().0, y));
        match x >= 0.0 && y >= 0.0 && x < self.frame.w && y < self.frame.h {
            true => Ok((x + self.frame.x, y + self.frame.y)),
            false => Err("is outside the view of the canvas"),
        }
    }

    pub fn gesturing(&self) -> bool {
        self.gesture.is_some()
    }

    fn locked(&self) -> bool {
        self.doc.options.locked
    }

    fn can_edit(&self) -> bool {
        !self.doc.options.readonly
    }

    fn id_of(&self, item: Item) -> String {
        match item {
            Item::Node(i) => self.doc.nodes[i].id.clone(),
            Item::Group(i) => self.doc.groups[i].id.clone(),
        }
    }

    fn id_of_hit(&self, hit: Hit) -> Option<String> {
        match hit {
            Hit::Node(i) | Hit::Body(i) => Some(self.doc.nodes[i].id.clone()),
            Hit::Edge(i) => Some(self.doc.edges[i].id.clone()),
            Hit::Group(i) => Some(self.doc.groups[i].id.clone()),
            Hit::Ground => None,
        }
    }

    fn hit(&mut self, p: Pt) -> Hit {
        self.refresh();
        let (at, slack) = (self.at(p), 6.0 / self.view.zoom);
        match geo::hit(&self.doc, &self.scene, &self.paths, at, slack) {
            // Too small to use, so the box is drawn as a plain card and is one to the pointer too.
            Hit::Body(i) if self.view.zoom < self.doc.options.surface_from => Hit::Node(i),
            hit => hit,
        }
    }

    /// Whether a wheel here belongs to the surface inside a node.
    pub fn over_surface(&mut self, p: Pt) -> bool {
        matches!(self.hit(p), Hit::Body(_))
    }

    /// The port near a point, on the node or the group that the pointer was last over.
    fn port(&self, p: Pt) -> Option<(Item, Side)> {
        if !self.doc.options.connect || !self.can_edit() {
            return None;
        }
        let item = self.hover?;
        let r = self.scene.rect(item);
        [Side::Top, Side::Right, Side::Bottom, Side::Left]
            .into_iter()
            .find(|s| near(geo::to_frame(&self.view, r.side(*s)), p))
            .map(|s| (item, s))
    }

    /// The resize handle near a point: `(node, across, down)`.
    fn handle(&self, p: Pt) -> Option<(usize, bool, bool)> {
        let i = self.resizable()?;
        let r = self.scene.nodes[i];
        [
            ((r.right(), r.bottom()), true, true),
            ((r.right(), r.centre().1), true, false),
            ((r.centre().0, r.bottom()), false, true),
        ]
        .into_iter()
        // A side has a port in its middle where nodes connect. The corner is left for the size.
        .take(if self.doc.options.connect { 1 } else { 3 })
        .find(|(at, ..)| near(geo::to_frame(&self.view, *at), p))
        .map(|(_, across, down)| (i, across, down))
    }

    /// The one selected node, when it has handles.
    fn resizable(&self) -> Option<usize> {
        let [id] = self.selection.as_slice() else {
            return None;
        };
        match self.scene.item(id) {
            Some(Item::Node(i)) if self.can_edit() => {
                (self.doc.nodes[i].resizable && !self.doc.nodes[i].locked).then_some(i)
            }
            _ => None,
        }
    }

    fn select(&mut self, ids: Vec<String>, out: &mut Vec<CanvasEvent>) {
        if *self.selection != ids {
            self.selection = Rc::new(ids.clone());
            out.push(CanvasEvent::Select { ids });
        }
    }

    pub fn down(
        &mut self,
        p: Pt,
        button: MouseButton,
        mods: Modifiers,
        clicks: usize,
    ) -> Vec<CanvasEvent> {
        let mut out = Vec::new();
        self.refresh();
        if button == MouseButton::Middle || (button == MouseButton::Left && self.space) {
            self.gesture = (!self.locked()).then_some(Gesture::Pan { last: p });
            return out;
        }
        if button != MouseButton::Left {
            return out;
        }
        if self.minimap_contains(p) {
            self.gesture = Some(Gesture::Minimap);
            self.minimap_to(p);
            return out;
        }
        if let Some((node, across, down)) = self.handle(p) {
            let r = self.scene.nodes[node];
            self.gesture = Some(Gesture::Resize {
                node,
                from: self.at(p),
                size: (r.w, r.h),
                across,
                down,
            });
            return out;
        }
        if let Some((from, side)) = self.port(p) {
            self.gesture = Some(Gesture::Connect {
                from,
                side,
                to: self.at(p),
                over: None,
            });
            return out;
        }
        let hit = self.hit(p);
        // The pointer inside a surface is the surface's. The title row and the frame are the node's.
        if matches!(hit, Hit::Body(_)) {
            return out;
        }
        let id = self.id_of_hit(hit);
        let was_selected = id.as_ref().is_some_and(|id| self.selection.contains(id));
        if let Some(id) = id
            && !was_selected
        {
            let ids = match mods.shift {
                true => self.selection.iter().cloned().chain([id]).collect(),
                false => vec![id],
            };
            self.select(ids, &mut out);
        }
        self.gesture = Some(Gesture::Press {
            from: p,
            hit,
            was_selected,
            clicks,
            shift: mods.shift,
        });
        out
    }

    /// The pointer moved. Answers whether anything has to be drawn again.
    pub fn moved(&mut self, p: Pt) -> bool {
        let at = self.at(p);
        match self.gesture.clone() {
            None => {
                self.refresh();
                // A little outside the box still counts, or the ports at the edge would go away
                // under the pointer.
                let reach = NEAR / self.view.zoom;
                let held = self
                    .hover
                    .filter(|i| self.scene.rect(*i).inflate(reach).contains(at));
                let hit = geo::hit(&self.doc, &self.scene, &[], at, 0.0);
                let hover = match hit {
                    Hit::Node(i) | Hit::Body(i) => Some(Item::Node(i)),
                    _ => held,
                };
                let in_body = matches!(hit, Hit::Body(_));
                let changed = (hover, in_body) != (self.hover, self.in_body);
                (self.hover, self.in_body) = (hover, in_body);
                return changed;
            }
            Some(Gesture::Press {
                from, hit, shift, ..
            }) => {
                if (p.0 - from.0).hypot(p.1 - from.1) < DRAG_FROM {
                    return false;
                }
                self.gesture = self.start_drag(self.at(from), from, hit, shift);
                self.dirty = true;
                return self.moved(p);
            }
            Some(Gesture::Pan { last }) => {
                self.pan((p.0 - last.0, p.1 - last.1));
                self.gesture = Some(Gesture::Pan { last: p });
            }
            Some(Gesture::Move(mut carry)) => {
                carry.at = at;
                carry.drop = None;
                self.gesture = Some(Gesture::Move(carry));
                self.dirty = true;
                self.refresh();
                self.aim(at);
            }
            Some(Gesture::Marquee { from, base, .. }) => {
                let hits = geo::inside_marquee(&self.scene, &Rect::between(from, at));
                let held: HashSet<&String> = base.iter().collect();
                let hits = hits.into_iter().map(|i| &self.doc.nodes[i].id);
                let new = hits.filter(|id| !held.contains(id));
                let ids = base.iter().chain(new).cloned().collect();
                // Reported on release, so a sweep over forty nodes is one event.
                self.selection = Rc::new(ids);
                self.gesture = Some(Gesture::Marquee { from, to: at, base });
            }
            Some(Gesture::Resize {
                node,
                from,
                across,
                down,
                ..
            }) => {
                let held = &self.doc.nodes[node];
                let step = self.doc.options.snap;
                let size = (
                    match across {
                        true => geo::snap((held.w + at.0 - from.0).max(40.0), step),
                        false => held.w,
                    },
                    match down {
                        true => geo::snap((held.h + at.1 - from.1).max(28.0), step),
                        false => held.h,
                    },
                );
                self.gesture = Some(Gesture::Resize {
                    node,
                    from,
                    size,
                    across,
                    down,
                });
                self.dirty = true;
            }
            Some(Gesture::Connect { from, side, .. }) => {
                // A line that ends just beside a node means the node, and not the fence round it.
                let r = 14.0 / self.view.zoom;
                let reach = Rect {
                    x: at.0 - r,
                    y: at.1 - r,
                    w: 2.0 * r,
                    h: 2.0 * r,
                };
                let beside = geo::inside_marquee(&self.scene, &reach)
                    .last()
                    .map(|i| Item::Node(*i));
                let over = match self.hit(p) {
                    Hit::Node(i) | Hit::Body(i) => Some(Item::Node(i)),
                    Hit::Group(i) => beside.or(Some(Item::Group(i))),
                    _ => beside,
                }
                .filter(|item| *item != from)
                // Its own fence is round it at every step of the way, and is no end for a line.
                .filter(|item| match (item, from) {
                    (Item::Group(g), Item::Node(n)) => {
                        self.doc.nodes[n].group.as_ref() != Some(&self.doc.groups[*g].id)
                    }
                    _ => true,
                });
                self.gesture = Some(Gesture::Connect {
                    from,
                    side,
                    to: at,
                    over,
                });
            }
            Some(Gesture::Minimap) => self.minimap_to(p),
        }
        true
    }

    fn start_drag(&self, at: Pt, from: Pt, hit: Hit, shift: bool) -> Option<Gesture> {
        let marquee = || match self.can_edit() {
            true => Some(Gesture::Marquee {
                from: at,
                to: at,
                base: if shift {
                    self.selection.to_vec()
                } else {
                    Vec::new()
                },
            }),
            // A board that nobody can edit is a map: a drag on it moves the view.
            false => (!self.locked()).then_some(Gesture::Pan { last: from }),
        };
        let pressed = match hit {
            Hit::Node(i) => Item::Node(i),
            Hit::Group(i) => Item::Group(i),
            _ => return marquee(),
        };
        if !self.can_edit() || !self.movable(pressed) {
            return match pressed {
                Item::Group(_) => marquee(),
                Item::Node(_) if !self.can_edit() => marquee(),
                Item::Node(_) => None,
            };
        }
        // Everything selected moves with the item that was pressed. What a moving group holds is
        // not named again.
        let mut items: Vec<Item> = self
            .selection
            .iter()
            .filter_map(|id| self.scene.item(id))
            .filter(|i| self.movable(*i))
            .collect();
        if !items.contains(&pressed) {
            items = vec![pressed];
        }
        let inside: HashSet<usize> = items
            .iter()
            .filter(|i| matches!(i, Item::Group(_)))
            .flat_map(|i| self.scene.nodes_in(*i))
            .collect();
        items.retain(|i| !matches!(i, Item::Node(n) if inside.contains(n)));
        let moved = items.iter().flat_map(|i| self.scene.nodes_in(*i)).collect();
        let mut stay = HashSet::new();
        for (i, of) in geo::followers(&self.doc, &moved) {
            let group = &self.doc.nodes[i].group;
            // A follower goes into another group with its node when both start in the same one.
            if inside.contains(&of) || *group != self.doc.nodes[of].group {
                if self.placed(group) {
                    continue;
                }
                stay.insert(self.doc.nodes[i].id.clone());
            }
            items.push(Item::Node(i));
        }
        let nodes = items
            .iter()
            .filter(|i| matches!(i, Item::Node(_)))
            .map(|i| self.id_of(*i))
            .collect();
        Some(Gesture::Move(Box::new(Carry {
            items,
            nodes,
            stay,
            lead: self.id_of(pressed),
            from: at,
            at,
            origin: self.scene.clone(),
            drop: None,
        })))
    }

    /// Whether a group with this id places its nodes itself.
    fn placed(&self, group: &Option<String>) -> bool {
        let laid = |g: &&kubiq_spaces::canvas::Group| g.layout != GroupLayout::Free;
        let mut groups = self.doc.groups.iter().filter(laid);
        group.as_ref().is_some_and(|id| groups.any(|g| g.id == *id))
    }

    fn movable(&self, item: Item) -> bool {
        match item {
            Item::Node(i) => !self.doc.nodes[i].locked,
            Item::Group(i) => !self.doc.groups[i].locked,
        }
    }

    /// Work out where a drop at `at` would land.
    fn aim(&mut self, at: Pt) {
        let Some(Gesture::Move(carry)) = &self.gesture else {
            return;
        };
        if carry.nodes.len() == carry.stay.len() {
            return;
        }
        let drop = self
            .scene
            .drop_group(&self.doc, at, &HashSet::new())
            .map(|group| {
                let placed = self.scene.insertion(&self.doc, group, at, &carry.nodes);
                Drop {
                    group,
                    index: placed.map(|p| p.0),
                    mark: placed.map(|p| p.1),
                }
            });
        if let Some(Gesture::Move(carry)) = &mut self.gesture {
            carry.drop = drop;
        }
    }

    pub fn up(&mut self, p: Pt) -> Vec<CanvasEvent> {
        let mut out = Vec::new();
        let at = self.at(p);
        let Some(gesture) = self.gesture.take() else {
            return out;
        };
        self.dirty = true;
        match gesture {
            Gesture::Press {
                hit,
                was_selected,
                clicks,
                shift,
                ..
            } => match self.id_of_hit(hit) {
                Some(id) => {
                    if clicks >= 2 {
                        out.push(CanvasEvent::Open { id });
                    } else if shift && was_selected {
                        let rest = self
                            .selection
                            .iter()
                            .filter(|s| **s != id)
                            .cloned()
                            .collect();
                        self.select(rest, &mut out);
                    } else if !shift && was_selected {
                        self.select(vec![id], &mut out);
                    }
                }
                None => {
                    self.select(Vec::new(), &mut out);
                    out.push(CanvasEvent::Ground {
                        x: at.0,
                        y: at.1,
                        double: clicks >= 2,
                    });
                }
            },
            Gesture::Move(carry) => self.drop_carry(*carry, &mut out),
            Gesture::Marquee { base, .. } => {
                if *self.selection != base {
                    out.push(CanvasEvent::Select {
                        ids: self.selection.to_vec(),
                    });
                }
            }
            Gesture::Resize { node, size, .. } => {
                let held = &self.doc.nodes[node];
                if (held.w, held.h) != size {
                    let id = held.id.clone();
                    self.commit(
                        CanvasEvent::Resize {
                            id,
                            w: size.0,
                            h: size.1,
                        },
                        &mut out,
                    );
                }
            }
            Gesture::Connect {
                from,
                side,
                over: Some(to),
                ..
            } => {
                let to_side = geo::nearest_side(&self.scene.rect(to), at);
                out.push(CanvasEvent::Connect {
                    from: self.id_of(from),
                    to: self.id_of(to),
                    from_side: side,
                    to_side,
                });
            }
            _ => {}
        }
        out
    }

    fn commit(&mut self, event: CanvasEvent, out: &mut Vec<CanvasEvent>) {
        geo::commit(Rc::make_mut(&mut self.doc), &event);
        self.dirty = true;
        out.push(event);
    }

    fn drop_carry(&mut self, carry: Carry, out: &mut Vec<CanvasEvent>) {
        let d = (carry.at.0 - carry.from.0, carry.at.1 - carry.from.1);
        let step = self.doc.options.snap;
        // One corner snaps for all, so what moves together keeps its distances.
        let snapped = match carry.origin.find(&carry.lead) {
            Some(r) => (
                geo::snap(r.x + d.0, step) - r.x,
                geo::snap(r.y + d.1, step) - r.y,
            ),
            None => d,
        };
        let doc = self.doc.clone();
        let (mut nodes, mut groups) = (Vec::new(), Vec::new());
        let mut own: Vec<usize> = Vec::new();
        for item in &carry.items {
            match item {
                Item::Node(i) => own.push(*i),
                Item::Group(i) => {
                    shift_group(&doc, &carry.origin, *i, snapped, &mut nodes, &mut groups)
                }
            }
        }
        own.sort_unstable();
        let mut entered = 0;
        for i in own {
            let node = &doc.nodes[i];
            // A group that takes no drops still keeps the node that came from it.
            let home = node
                .group
                .as_ref()
                .and_then(|g| match carry.origin.item(g) {
                    Some(Item::Group(g)) if !doc.groups[g].accepts => Some(g),
                    _ => None,
                });
            let (group, index) = match (carry.drop, home) {
                _ if carry.stay.contains(&node.id) => (node.group.clone(), None),
                (Some(drop), _) => {
                    let index = drop.index.map(|at| at + entered);
                    entered += 1;
                    (Some(doc.groups[drop.group].id.clone()), index)
                }
                (None, Some(home)) if carry.origin.groups[home].contains(carry.at) => {
                    (node.group.clone(), None)
                }
                _ => (None, None),
            };
            let r = carry.origin.nodes[i].shift(match index {
                Some(_) => d,
                None => snapped,
            });
            nodes.push(Moved {
                id: node.id.clone(),
                x: r.x,
                y: r.y,
                group,
                index,
            });
        }
        self.commit(CanvasEvent::Move { nodes, groups }, out);
    }

    fn touched_view(&mut self) {
        self.by_user = true;
        (self.fit, self.held) = (None, None);
    }

    fn pan(&mut self, d: Pt) {
        if self.locked() {
            return;
        }
        self.view.x -= d.0 / self.view.zoom;
        self.view.y -= d.1 / self.view.zoom;
        self.touched_view();
    }

    /// Answers whether the canvas took the wheel. What is round a locked one scrolls.
    pub fn wheel(&mut self, p: Pt, d: Pt, mods: Modifiers) -> bool {
        if self.locked() {
            return false;
        }
        if secondary(mods) || mods.control {
            self.zoom((d.1 * 0.01).exp(), p);
        } else if mods.shift && d.0 == 0.0 {
            self.pan((d.1, 0.0));
        } else {
            self.pan(d);
        }
        // The board moves under a pointer that stands still, so what is in the air moves too.
        if self.gesture.is_some() {
            self.moved(p);
        }
        true
    }

    pub fn zoom(&mut self, factor: f32, p: Pt) {
        if self.locked() {
            return;
        }
        self.view = geo::zoom_at(&self.view, factor, p);
        self.touched_view();
    }

    /// Zoom to the next round step, round the middle of the frame.
    pub fn step_zoom(&mut self, up: bool) {
        const STEPS: [f32; 11] = [0.1, 0.25, 0.4, 0.5, 0.67, 0.8, 1.0, 1.25, 1.5, 2.0, 3.0];
        let now = self.view.zoom;
        let to = match up {
            true => STEPS.into_iter().find(|s| *s > now + 0.01),
            false => STEPS.into_iter().rev().find(|s| *s < now - 0.01),
        };
        if let Some(to) = to {
            self.zoom(to / now, (self.frame.w / 2.0, self.frame.h / 2.0));
        }
    }

    pub fn reset_zoom(&mut self) {
        self.zoom(
            1.0 / self.view.zoom,
            (self.frame.w / 2.0, self.frame.h / 2.0),
        );
    }

    pub fn fit_all(&mut self) {
        self.touched_view();
        self.fit = Some(Fit::default());
    }

    /// A key with the canvas in focus. `None` is a key that is not the canvas's.
    pub fn key(&mut self, key: &Keystroke) -> Option<Vec<CanvasEvent>> {
        let mut out = Vec::new();
        let m = key.modifiers;
        let plain = !secondary(m) && !m.control && !m.alt;
        match key.key.as_str() {
            "space" if plain && !self.locked() => {
                self.space = true;
                return Some(out);
            }
            "escape" => {
                if self.gesture.take().is_some() {
                    self.dirty = true;
                    return Some(out);
                }
                if !self.selection.is_empty() {
                    self.select(Vec::new(), &mut out);
                    return Some(out);
                }
            }
            "a" if secondary(m) && !m.shift => {
                let all = self.doc.nodes.iter().map(|n| n.id.clone()).collect();
                self.select(all, &mut out);
                return Some(out);
            }
            "delete" | "backspace" if plain && !self.selection.is_empty() && self.can_edit() => {
                out.push(CanvasEvent::Delete {
                    ids: self.selection.to_vec(),
                });
                return Some(out);
            }
            "left" | "right" | "up" | "down" if plain && self.can_edit() => {
                let step = self.doc.options.snap.max(1.0) * if m.shift { 10.0 } else { 1.0 };
                let d = match key.key.as_str() {
                    "left" => (-step, 0.0),
                    "right" => (step, 0.0),
                    "up" => (0.0, -step),
                    _ => (0.0, step),
                };
                if self.nudge(d, &mut out) {
                    return Some(out);
                }
            }
            "shift" | "control" | "alt" | "platform" | "function" | "" => return None,
            _ => {}
        }
        let mut name = String::new();
        for (on, word) in [
            (secondary(m) || m.control, "mod+"),
            (m.alt, "alt+"),
            (m.shift, "shift+"),
        ] {
            if on {
                name.push_str(word);
            }
        }
        name.push_str(&key.key);
        out.push(CanvasEvent::Key { key: name });
        Some(out)
    }

    pub fn key_up(&mut self, key: &Keystroke) -> bool {
        key.key == "space" && std::mem::take(&mut self.space)
    }

    /// Move the selected nodes that stand free. A laid-out group places its own.
    fn nudge(&mut self, d: Pt, out: &mut Vec<CanvasEvent>) -> bool {
        self.refresh();
        let doc = self.doc.clone();
        let selected: HashSet<&String> = self.selection.iter().collect();
        let mut moved: HashSet<usize> = (0..doc.nodes.len())
            .filter(|i| selected.contains(&doc.nodes[*i].id) && !doc.nodes[*i].locked)
            .collect();
        moved.extend(geo::followers(&doc, &moved).into_iter().map(|f| f.0));
        let nodes: Vec<Moved> = (0..doc.nodes.len())
            .filter(|i| moved.contains(i) && !self.placed(&doc.nodes[*i].group))
            .map(|i| {
                let n = &doc.nodes[i];
                Moved {
                    id: n.id.clone(),
                    x: n.x + d.0,
                    y: n.y + d.1,
                    group: n.group.clone(),
                    index: None,
                }
            })
            .collect();
        if nodes.is_empty() {
            return false;
        }
        let groups = Vec::new();
        self.commit(CanvasEvent::Move { nodes, groups }, out);
        true
    }

    /// Where the minimap is in the frame, when it is drawn.
    pub fn minimap_rect(&self) -> Option<Rect> {
        let (w, h) = MINIMAP;
        (self.doc.options.minimap
            && !self.locked()
            && self.frame.w > w * 2.2
            && self.frame.h > h * 1.8)
            .then(|| Rect::new(self.frame.w - w - 12.0, self.frame.h - h - 12.0, w, h))
    }

    fn minimap_contains(&self, p: Pt) -> bool {
        self.minimap_rect().is_some_and(|r| r.contains(p))
    }

    /// Centre the view on a point of the minimap.
    fn minimap_to(&mut self, p: Pt) {
        let Some(map) = self.minimap_rect() else {
            return;
        };
        let world = minimap_world(&self.scene, &self.view, &self.frame);
        let to = geo::to_canvas(&map_view(&world), (p.0 - map.x, p.1 - map.y));
        self.view.x = to.0 - self.frame.w / 2.0 / self.view.zoom;
        self.view.y = to.1 - self.frame.h / 2.0 / self.view.zoom;
        self.touched_view();
    }
}

/// A fence is the box round its nodes, so to move one is to move each of them. A lane places its
/// nodes itself, so there the group alone moves.
fn shift_group(
    doc: &Doc,
    scene: &Scene,
    at: usize,
    d: Pt,
    nodes: &mut Vec<Moved>,
    groups: &mut Vec<MovedGroup>,
) {
    if doc.groups[at].layout == GroupLayout::Free {
        for m in scene.members(at) {
            match m {
                Item::Node(i) => {
                    let (node, r) = (&doc.nodes[*i], scene.nodes[*i].shift(d));
                    nodes.push(Moved {
                        id: node.id.clone(),
                        x: r.x,
                        y: r.y,
                        group: node.group.clone(),
                        index: None,
                    });
                }
                Item::Group(i) => shift_group(doc, scene, *i, d, nodes, groups),
            }
        }
    }
    let r = scene.groups[at].shift(d);
    groups.push(MovedGroup {
        id: doc.groups[at].id.clone(),
        x: r.x,
        y: r.y,
    });
}

/// What the minimap shows: the content, with the part in view.
pub fn minimap_world(scene: &Scene, view: &View, frame: &Rect) -> Rect {
    let seen = Rect::new(view.x, view.y, frame.w / view.zoom, frame.h / view.zoom);
    match scene.bounds(&[]) {
        // Far from the content the map would shrink to a dot, so it follows the view a little way.
        Some(b) => {
            let reach = b.inflate(b.w.max(b.h) * 0.5);
            match reach.intersects(&seen) {
                true => {
                    let (x, y) = (seen.x.max(reach.x), seen.y.max(reach.y));
                    let near = Rect::new(
                        x,
                        y,
                        (seen.right().min(reach.right()) - x).max(1.0),
                        (seen.bottom().min(reach.bottom()) - y).max(1.0),
                    );
                    b.union(&near)
                }
                false => b,
            }
        }
        None => seen,
    }
}

/// The minimap's own view. It goes under the least zoom of a board, or a large one would not fit.
fn map_view(world: &Rect) -> View {
    let (w, h) = MINIMAP;
    let zoom = ((w - 12.0) / world.w.max(1.0)).min((h - 12.0) / world.h.max(1.0));
    let (cx, cy) = world.centre();
    View {
        x: cx - w / 2.0 / zoom,
        y: cy - h / 2.0 / zoom,
        zoom,
    }
}

/// ⌘ on macOS and Ctrl elsewhere. GPUI asks its `App` for this, which a [`Canvas`] does not have.
fn secondary(m: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    }
}

fn near(a: Pt, b: Pt) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= NEAR
}
