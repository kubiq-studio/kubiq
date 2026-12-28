//! Where the graph puts things — kept apart from what they are.
//!
//! An agent's definition says what it is, whose work it serves and who spawned it. Nothing in it
//! says where it sits: position lives here, and it is **relative**. A task owns an origin on the
//! canvas and an agent owns an offset inside the task it serves. That one indirection buys two
//! things. Dragging a task moves its origin and every card in it follows, with nothing to keep in
//! step. And the whole arrangement can be thrown away and recomputed by [`Layout::auto`] without
//! touching a single agent, because no agent ever knew where it was.
//!
//! An agent with no task keeps an absolute position — there is no origin to hang it off — which is
//! the one case where the offset is read as a point on the canvas.
//!
//! **There is more than one arrangement, and the relative position is true of all of them.** An
//! [`Algo`] says which one a tidy computes — the calm flow, a compact pack, a spawn-order tree, or
//! narrow columns — and every one of them writes the same two maps: an origin per task, an offset
//! per card. Nothing downstream knows which was chosen, and swapping between them moves cards
//! without changing a record.
//!
//! Coordinates are points at 100% zoom. The zoom control scales them at draw time and a drag
//! writes back the same numbers whatever the zoom was.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use kubiq_proto::ids::{ProjectId, SessionId, TaskId};
use kubiq_proto::work::{AgentId, TaskRecord, WorkAgent};

use super::{pack, shapes};

/// The card's size at 100% zoom. The graph's arithmetic — containers, connectors, hit testing —
/// all works from these, so a card that changes size changes them in one place. The height is
/// four rows: what the agent is, what is answering for it and how full its window is, the line it
/// says, and its branch and spend.
pub const CARD_WIDTH: f32 = 264.0;
pub const CARD_HEIGHT: f32 = 140.0;

/// The Teams graph's own card height — shorter than [`CARD_HEIGHT`], which the engine's own tests
/// and the sink's teamsim bench still pack against. A card's third row (what it is doing) is often
/// empty, and at [`CARD_HEIGHT`] the footer's own flex fills the rest, leaving a card that has
/// nothing to say there noticeably taller than what it draws. Every teams reader of card
/// geometry — the packers by way of the `card` argument threaded through them, and the
/// delegate-under-a-card maths in [`sub_slot`], [`ring_grid`], [`radial_slot`] and [`fence`], which
/// nothing outside Teams ever calls with a non-empty ring — reads this constant instead.
pub const TEAMS_CARD_HEIGHT: f32 = CARD_HEIGHT - 16.0;

/// What a task's container leaves round its cards, and the room its label takes above them.
pub const GROUP_PAD: f32 = 22.0;
pub const GROUP_LABEL: f32 = 26.0;

/// What the automatic arrangement leaves between cards, between containers, and round the lot.
pub const CARD_GAP_X: f32 = 32.0;
pub const CARD_GAP_Y: f32 = 44.0;
pub const TASK_GAP: f32 = 56.0;
pub const LAYOUT_MARGIN: f32 = 24.0;

/// The delegate ring: the fence a card with subagents wears, and the small cards inside it.
///
/// **A subagent is not a [`WorkAgent`], but it is a card.** The host writes `parent: None` on every
/// agent it reports, so a delegate is never a second record; it is read off the conversation and
/// drawn *inside* its parent's fence — as a small card of the same kind, carried the same way, held
/// at an offset of its own against the card that spawned it.
///
/// **The fence is derived, never placed.** It is the box round a card and wherever its delegates
/// have been dragged to, so moving one resizes it and nothing has to keep a rectangle in step.
/// [`sub_slot`] is only where a delegate starts: one to a row under the card, full width, so the
/// fence stays inside the horizontal gap the arrangement already leaves, and the room the rows
/// need is what [`ring_drop`] tells the packers to leave under that card.
pub const RING_PAD: f32 = 14.0;
pub const SUB_WIDTH: f32 = CARD_WIDTH;
/// A delegate wears the same four-row shape as the card that spawned it (`ui/teams/graph.rs`'s
/// `subagent_card`), so a height that only just held three short lines cramped it the moment its
/// command line and its footer both had something to say. Taller, not equal to
/// [`TEAMS_CARD_HEIGHT`] — a delegate still reads as the smaller card the module doc promises.
pub const SUB_HEIGHT: f32 = 112.0;
pub const SUB_GAP: f32 = 12.0;

/// How far under its parent's bottom edge the first row of delegates starts.
pub const SUB_DROP: f32 = 16.0;

/// What one delegate box measures. The one delegate size there is.
///
/// **A block is drawn at the size the interface draws it, under every arrangement.** Six delegates
/// under one card is some 650pt of height nothing else on the canvas can use, and a row is charged
/// for the tallest card in it — but the answer to that is *where* a ring puts a delegate, never a
/// smaller delegate. A ring earns its height by folding across two axes ([`ring_grid`]), not by
/// shrinking what it seats, and a ring wider than its card is the packers' business: they read it
/// off the ring's own slots through [`ring_box`].
pub const SUB_BOX: (f32, f32) = (SUB_WIDTH, SUB_HEIGHT);

/// How many rows a grid ring's columns may reach before it opens another column.
pub const GRID_ROWS: usize = 4;

/// The clear sector at the top **and** the bottom of a radial ring, in degrees either side of the
/// vertical, kept free because that is where a card's connectors arrive and leave. The delegates
/// take the two side flanks, which is also why that fence comes out wide and short.
pub const RADIAL_CLEAR: f32 = 30.0;
/// The breathing room between the card and its first radial ring, and between two rings.
pub const RADIAL_GAP: f32 = 12.0;
/// The most delegates one radial ring is ever asked to seat, however much room the arithmetic finds.
pub const RADIAL_SEATS: usize = 10;

/// The shape an arrangement is read at when nothing says otherwise: a screen, not a square.
///
/// [`View::aspect`] carries the shape of the real frame. This is what stands in for it until a
/// paint has measured the frame, and what [`Layout::auto`] uses.
pub const VIEW_ASPECT: f32 = 1.6;

/// Where the `ix`-th delegate starts, as an offset from its parent card's top-left. One to a row,
/// squared up under the card, so a fence round the default arrangement is never wider than the
/// card plus its padding.
pub fn sub_slot(ix: usize) -> (f32, f32) {
    (
        0.0,
        TEAMS_CARD_HEIGHT + SUB_DROP + ix as f32 * (SUB_HEIGHT + SUB_GAP),
    )
}

/// How much room a card with `count` delegates needs under it, fence included — what the packers
/// leave so the row below clears a ring rather than being drawn under one. Zero for a card with
/// no delegates, which is every card the arrangement used to know about.
pub fn ring_drop(count: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let rows = count as f32;
    SUB_DROP + rows * SUB_HEIGHT + (rows - 1.0) * SUB_GAP + RING_PAD
}

/// The fence round a card and its delegates: `(x, y, w, h)` at 100% zoom, in the caller's frame.
///
/// `subs` are the delegates' top-left corners on the same canvas, and each one measures
/// [`SUB_BOX`], whatever ring shape put it there. An empty slice is a card with no delegates, which
/// wears no fence and is why this answers `None` rather than the bare card.
pub fn fence(at: (f32, f32), subs: &[(f32, f32)]) -> Option<(f32, f32, f32, f32)> {
    if subs.is_empty() {
        return None;
    }
    let (mut x0, mut y0) = (at.0, at.1);
    let (mut x1, mut y1) = (at.0 + CARD_WIDTH, at.1 + TEAMS_CARD_HEIGHT);
    for at in subs {
        x0 = x0.min(at.0);
        y0 = y0.min(at.1);
        x1 = x1.max(at.0 + SUB_WIDTH);
        y1 = y1.max(at.1 + SUB_HEIGHT);
    }
    Some((
        x0 - RING_PAD,
        y0 - RING_PAD,
        (x1 - x0) + RING_PAD * 2.0,
        (y1 - y0) + RING_PAD * 2.0,
    ))
}

/// How many columns a grid ring takes: one, until one would run past [`GRID_ROWS`] rows.
///
/// A delegate is a full [`SUB_WIDTH`] wide, so one column is exactly as wide as the card and is the
/// shape to stay in while it fits. Past [`GRID_ROWS`] deep the ring opens another column beside it
/// rather than growing down — width is the cheap axis, and it is the only one bought here.
fn grid_cols(count: usize) -> usize {
    if count == 0 {
        return 1;
    }
    count.div_ceil(GRID_ROWS).max(1)
}

/// Delegates in a grid under the card, at full size, centred on it.
///
/// One column is card-wide and [`GRID_ROWS`] deep at most; past that a second column opens beside
/// it, then a third. Nothing is scaled to make the ring fit — a wide ring is reserved for by
/// [`ring_box`] and packed round by every packer, which is what lets a ring be wider than its card
/// at all.
pub fn ring_grid(count: usize) -> Vec<(f32, f32)> {
    if count == 0 {
        return Vec::new();
    }
    let cols = grid_cols(count);
    let span = cols as f32 * SUB_WIDTH + (cols - 1) as f32 * SUB_GAP;
    let left = (CARD_WIDTH - span) / 2.0;
    let top = TEAMS_CARD_HEIGHT + SUB_DROP;

    (0..count)
        .map(|ix| {
            let (row, col) = (ix / cols, ix % cols);
            // A short last row is centred in the grid rather than left-aligned under it.
            let wide = cols.min(count - row * cols);
            let held = wide as f32 * SUB_WIDTH + (wide - 1) as f32 * SUB_GAP;
            (
                left + (span - held) / 2.0 + col as f32 * (SUB_WIDTH + SUB_GAP),
                top + row as f32 * (SUB_HEIGHT + SUB_GAP),
            )
        })
        .collect()
}

/// One delegate on the ray `turn` degrees clockwise from straight up, hugging the card.
///
/// Not an ellipse: the box is pushed out along the ray only as far as it takes to clear the card's
/// **rectangle**, grown by the box and the gap. A ring of these follows the card's own outline, so
/// nothing sits on the card and the ring stays as tight as the card is.
pub fn radial_slot(turn: f32, depth: usize) -> (f32, f32) {
    let rad = turn.to_radians();
    let (dx, dy) = (rad.sin(), -rad.cos());
    let wide = (CARD_WIDTH + SUB_WIDTH) / 2.0 + RADIAL_GAP + depth as f32 * (SUB_WIDTH + SUB_GAP);
    let tall =
        (TEAMS_CARD_HEIGHT + SUB_HEIGHT) / 2.0 + RADIAL_GAP + depth as f32 * (SUB_HEIGHT + SUB_GAP);
    let out = (if dx.abs() > 1e-9 {
        wide / dx.abs()
    } else {
        f32::INFINITY
    })
    .min(if dy.abs() > 1e-9 {
        tall / dy.abs()
    } else {
        f32::INFINITY
    });
    (
        CARD_WIDTH / 2.0 + out * dx - SUB_WIDTH / 2.0,
        TEAMS_CARD_HEIGHT / 2.0 + out * dy - SUB_HEIGHT / 2.0,
    )
}

/// Whether every pair of slots stays a readable [`SUB_GAP`] apart, at the delegate's own box.
pub fn apart_enough(slots: &[(f32, f32)]) -> bool {
    for i in 0..slots.len() {
        for j in i + 1..slots.len() {
            let (a, b) = (slots[i], slots[j]);
            let gap_x = (a.0 - b.0).abs() - SUB_WIDTH;
            let gap_y = (a.1 - b.1).abs() - SUB_HEIGHT;
            if gap_x.max(gap_y) < SUB_GAP - EPS {
                return false;
            }
        }
    }
    true
}

/// One side's delegates, spread evenly down the flank between the two clear sectors.
fn radial_flank(seats: usize, depth: usize, left: bool) -> Vec<(f32, f32)> {
    if seats == 0 {
        return Vec::new();
    }
    let (lo, hi) = if left {
        (180.0 + RADIAL_CLEAR, 360.0 - RADIAL_CLEAR)
    } else {
        (RADIAL_CLEAR, 180.0 - RADIAL_CLEAR)
    };
    let step = (hi - lo) / seats as f32;
    (0..seats)
        .map(|ix| radial_slot(lo + (ix as f32 + 0.5) * step, depth))
        .collect()
}

/// One whole ring, its delegates shared between the right flank and the left.
fn radial_ring(seats: usize, depth: usize) -> Vec<(f32, f32)> {
    let right = seats.div_ceil(2);
    let mut out = radial_flank(right, depth, false);
    out.extend(radial_flank(seats - right, depth, true));
    out
}

/// How many delegates ring `depth` seats while they stay a readable [`SUB_GAP`] apart.
fn radial_room(depth: usize) -> usize {
    let mut room = 1;
    for seats in 2..=RADIAL_SEATS {
        if !apart_enough(&radial_ring(seats, depth)) {
            break;
        }
        room = seats;
    }
    room
}

/// How the delegates split between the rings: one, until a readable spacing runs out.
fn radial_rings(count: usize) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    let inner = radial_room(0);
    if count <= inner {
        return vec![count];
    }
    // Past one ring, share them out evenly rather than filling the inner one — an even constellation
    // reads as one card's delegates, a full inner ring with two strays hanging off it does not.
    let share = inner.min(count.div_ceil(2));
    vec![share, count - share]
}

/// Narrow delegates round the card rather than under it, on its two side flanks.
///
/// The sectors straight up and straight down are left clear, because that is where the card's
/// connectors arrive and leave — a delegate never sits on one. What is left is the two flanks, so
/// the fence comes out wide and short, which is the trade a rectangular viewport wants: width is
/// cheap, height is not. Past one ring's worth, a second opens outside the first.
pub fn ring_radial(count: usize) -> Vec<(f32, f32)> {
    radial_rings(count)
        .into_iter()
        .enumerate()
        .flat_map(|(depth, seats)| radial_ring(seats, depth))
        .collect()
}

/// The union of some rectangles. An empty set is the empty rectangle at the origin.
pub fn union(rects: &[(f32, f32, f32, f32)]) -> (f32, f32, f32, f32) {
    let mut out: Option<(f32, f32, f32, f32)> = None;
    for r in rects {
        out = Some(match out {
            None => *r,
            Some(held) => {
                let x0 = held.0.min(r.0);
                let y0 = held.1.min(r.1);
                let x1 = (held.0 + held.2).max(r.0 + r.2);
                let y1 = (held.1 + held.3).max(r.1 + r.3);
                (x0, y0, x1 - x0, y1 - y0)
            }
        });
    }
    out.unwrap_or((0.0, 0.0, 0.0, 0.0))
}

/// The room a card and its delegates take, in the card's own frame.
///
/// The fence the canvas draws round the ring, [`RING_PAD`] off the card and off every delegate on
/// all four sides — so what a packer reserves is exactly what appears, whatever shape the ring is
/// in. A card with no delegates takes its own rectangle.
///
/// `card` is the caller's own card size — [`CARD_WIDTH`]/[`TEAMS_CARD_HEIGHT`] for Teams — rather
/// than a literal, because this one function decides the row height every packer reserves for a
/// plain card, whoever is packing.
pub fn ring_box(slots: &[(f32, f32)], card: (f32, f32)) -> (f32, f32, f32, f32) {
    fence((0.0, 0.0), slots).unwrap_or((0.0, 0.0, card.0, card.1))
}

/// What one card reserves, in **both** axes — the fix a ring wider than its card needs.
///
/// A card used to reserve a *height* alone, so a ring wider than its card was invisible to every
/// packer: nothing could reserve room for a shape other than the one already there. This is derived
/// from the ring function's own slots, so a new ring shape is reserved for the moment it exists.
pub fn card_box(agent: AgentId, rings: &Rings, ring: RingFn, card: (f32, f32)) -> (f32, f32) {
    let held = ring_box(&ring(rings.get(&agent).copied().unwrap_or(0)), card);
    (held.2, held.3)
}

/// Where the card itself sits inside that box. `(0, 0)` unless the ring reaches past it.
pub fn card_lead(agent: AgentId, rings: &Rings, ring: RingFn, card: (f32, f32)) -> (f32, f32) {
    let held = ring_box(&ring(rings.get(&agent).copied().unwrap_or(0)), card);
    (-held.0, -held.1)
}

/// Where a card's delegates go inside its own fence. One function per ring shape, named by
/// [`Algo::ring`], so a packer and the drawing always agree about the shape being reserved for.
pub type RingFn = fn(usize) -> Vec<(f32, f32)>;

/// What a packer answers: a position per box, in the order it was given them, and the extent the
/// lot takes. Named because five functions return it and the tuple says nothing on its own.
pub type Packing = (Vec<(f32, f32)>, (f32, f32));

/// The slack a float comparison is allowed. Geometry is accumulated by addition, so two edges that
/// should meet rarely meet exactly, and a packer that believes the difference leaves seams.
pub const EPS: f32 = 0.01;

/// Which arrangement a tidy computes.
///
/// The same graph reads differently depending on what the user is looking for, and no single
/// arrangement wins: a canvas that fits on screen and a canvas that shows who spawned whom are
/// different pictures of the same records. The choice is the user's, and it is remembered nowhere
/// here — it arrives as an argument to every tidy.
///
/// **A name this build does not know is [`Algo::Radial`]**, not an error: a settings file written
/// when there were more arrangements still loads. The default is [`Algo::Islands`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algo {
    Multiradial,
    Spider,
    Hex,
    #[default]
    Islands,
    /// Last, because `serde(other)` has to be.
    #[serde(other)]
    Radial,
}

impl Algo {
    pub const ALL: [Algo; 5] = [
        Algo::Radial,
        Algo::Multiradial,
        Algo::Spider,
        Algo::Hex,
        Algo::Islands,
    ];

    /// The name the menu row carries.
    pub fn label(self) -> &'static str {
        match self {
            Algo::Radial => "Radial",
            Algo::Multiradial => "Multiradial",
            Algo::Spider => "Spider",
            Algo::Hex => "Hex",
            Algo::Islands => "Islands",
        }
    }

    /// One line saying what it does, for the row's second line / a tooltip.
    pub fn hint(self) -> &'static str {
        match self {
            Algo::Radial => "delegates round their card, packed against the screen's rectangle",
            Algo::Multiradial => "every parent a hub, its children on arcs below it",
            Algo::Spider => "one hub per container, cards on arcs, spokes to the parent",
            Algo::Hex => "cards on a honeycomb, a row per hand-off, rows half a cell over",
            Algo::Islands => "disjoint families as separate islands, no root assumed",
        }
    }

    /// Where this arrangement puts a card's delegates inside its own fence.
    pub fn ring(self) -> RingFn {
        match self {
            Algo::Islands => ring_grid,
            Algo::Radial => ring_radial,
            Algo::Multiradial | Algo::Spider => shapes::ring_fan,
            Algo::Hex => shapes::ring_hex,
        }
    }

    /// How much wider than usual this arrangement makes the margins round a mission, a session
    /// and a project. Islands reads as islands because of it.
    fn spread(self) -> f32 {
        match self {
            Algo::Islands => 1.25,
            _ => 1.0,
        }
    }

    /// The half cell every second row of groups is moved over by, where the arrangement is a
    /// honeycomb. Zero is rows that are not moved.
    fn brick(self, card: (f32, f32)) -> f32 {
        match self {
            Algo::Hex => (card.0 + TASK_GAP) / 2.0,
            _ => 0.0,
        }
    }

    /// Arrange the cards of one unit. The inner arrangement fixes the unit's box, which is what
    /// the levels above then treat as rigid — the whole thing is solved bottom-up.
    pub(super) fn inside_of(
        self,
        members: &[&WorkAgent],
        rings: &Rings,
        card: (f32, f32),
        target: f32,
    ) -> Contents {
        let ring = self.ring();
        match self {
            Algo::Radial => stack_aspect(members, rings, ring, target, card),
            Algo::Multiradial => shapes::inside_multiradial(members, rings, ring, target, card),
            Algo::Spider => shapes::inside_spider(members, rings, ring, target, card),
            Algo::Hex => shapes::inside_hex(members, rings, ring, target, card),
            Algo::Islands => shapes::inside_islands(members, rings, ring, target, card),
        }
    }
}

/// How many delegates each card is drawing, for the packers that have to leave room round it.
///
/// A card the map does not name has none, which is why every reader goes through [`card_box`]
/// rather than the map: the arrangement is the same one it always was for a graph with no
/// delegates in it.
pub type Rings = HashMap<AgentId, usize>;

/// Every position the graph draws from.
#[derive(Default, Debug)]
pub struct Layout {
    /// Where a task's first card sits — the top-left of the container's contents, not of its box.
    /// The box is derived from the cards, so this is the frame they hang off rather than an
    /// outline anybody drew.
    tasks: HashMap<TaskId, (f32, f32)>,
    /// An agent's offset inside its task, or its absolute position when it has no task.
    agents: HashMap<AgentId, (f32, f32)>,
    /// The container each offset in `agents` is measured from. The record can name another task
    /// than this one: the host filed the card elsewhere, and the offset means nothing there.
    homes: HashMap<AgentId, Option<TaskId>>,
    /// A delegate's offset inside the card that spawned it, by the id of the `Task` call that
    /// did. Nested rather than keyed on the pair, so a card's delegates can be looked up by the
    /// `&str` the conversation holds without building an owned key to ask.
    subs: HashMap<AgentId, HashMap<String, (f32, f32)>>,
}

/// What the arrangement is told about the canvas it is for.
///
/// The frame's shape decides which packing fits at the highest zoom, and the project map is the
/// one level of grouping the records do not carry.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    /// The frame's width over its height.
    pub aspect: f32,
    /// Which project each session is in. `None`, or a session the map does not name, is one
    /// project with no name.
    pub projects: Option<&'a HashMap<SessionId, ProjectId>>,
}

impl Default for View<'_> {
    fn default() -> Self {
        View {
            aspect: VIEW_ASPECT,
            projects: None,
        }
    }
}

impl View<'_> {
    /// The aspect kept in the range a packing is worth aiming at.
    fn shape(&self) -> f32 {
        if self.aspect.is_finite() {
            self.aspect.clamp(ASPECT_MIN, ASPECT_MAX)
        } else {
            VIEW_ASPECT
        }
    }

    fn project_of(&self, session: SessionId) -> Option<ProjectId> {
        self.projects.and_then(|map| map.get(&session).copied())
    }
}

/// The narrowest and the widest frame an arrangement aims at.
pub const ASPECT_MIN: f32 = 0.5;
pub const ASPECT_MAX: f32 = 3.5;

/// What a tidy leaves round each level of grouping. The margins add up, so two units are
/// [`TASK_GAP`] apart, two missions are more, two sessions more again and two projects the most.
pub const UNIT_MARGIN: f32 = TASK_GAP / 2.0;
pub const MISSION_MARGIN: f32 = 8.0;
pub const SESSION_MARGIN: f32 = 12.0;
pub const PROJECT_MARGIN: f32 = 24.0;

/// What a unit keeps between itself and the unit it hangs under, where the connectors run.
pub const SPAWN_DROP: f32 = TASK_GAP + 8.0;

/// How much better a tree that grows to the right has to fit before it is taken over one that
/// grows down.
pub const SIDEWAYS_COST: f32 = 1.2;

/// The least room [`Layout::make_room`] leaves between two cards of one unit, two units of one
/// session, two units of two sessions and two units of two projects. All are smaller than what a
/// tidy leaves, so a ring that grows uses the spare room before anything moves. The room between
/// two cards is what the fence of a card outside every container takes, twice.
pub const CARD_ROOM: f32 = 30.0;
pub const UNIT_ROOM: f32 = 24.0;
pub const SESSION_ROOM: f32 = 56.0;
pub const PROJECT_ROOM: f32 = 104.0;

/// A set of cards that is arranged as one rigid piece: the cards of a task's container, or a
/// family of cards outside any container that spawned each other.
struct Unit {
    session: SessionId,
    /// The container the cards are in. `None` is a family outside any container.
    task: Option<TaskId>,
    /// Indices into the agent list, in its order.
    members: Vec<usize>,
    /// The unit that holds the card that spawned this one, in the same session.
    up: Option<usize>,
    /// The parent of the task. Units with the same one are one mission.
    mission: Option<TaskId>,
}

fn find(up: &mut [usize], mut at: usize) -> usize {
    while up[at] != at {
        let grand = up[up[at]];
        up[at] = grand;
        at = grand;
    }
    at
}

/// Every unit of the graph: the containers in record order, then the families outside them.
fn units(agents: &[WorkAgent], tasks: &[TaskRecord]) -> Vec<Unit> {
    let index: HashMap<AgentId, usize> = agents
        .iter()
        .enumerate()
        .map(|(ix, a)| (a.id, ix))
        .collect();
    let mut unit_of = vec![usize::MAX; agents.len()];
    let mut out: Vec<Unit> = Vec::new();
    for task in tasks {
        let members: Vec<usize> = (0..agents.len())
            .filter(|&ix| agents[ix].task == Some(task.id) && unit_of[ix] == usize::MAX)
            .collect();
        let Some(&first) = members.first() else {
            continue;
        };
        for &member in &members {
            unit_of[member] = out.len();
        }
        out.push(Unit {
            session: task.session.unwrap_or(agents[first].session),
            task: Some(task.id),
            members,
            up: None,
            mission: task.parent,
        });
    }

    // The cards outside every container. A card and the card that spawned it are one family.
    let mut family: Vec<usize> = (0..agents.len()).collect();
    for (ix, agent) in agents.iter().enumerate() {
        if unit_of[ix] != usize::MAX {
            continue;
        }
        if let Some(&parent) = agent.parent.as_ref().and_then(|id| index.get(id))
            && unit_of[parent] == usize::MAX
            && agents[parent].session == agent.session
        {
            let (a, b) = (find(&mut family, ix), find(&mut family, parent));
            if a != b {
                family[a.max(b)] = a.min(b);
            }
        }
    }
    let mut unit_at: HashMap<usize, usize> = HashMap::new();
    for ix in 0..agents.len() {
        if unit_of[ix] != usize::MAX {
            continue;
        }
        let root = find(&mut family, ix);
        let unit = *unit_at.entry(root).or_insert_with(|| {
            out.push(Unit {
                session: agents[ix].session,
                task: None,
                members: Vec::new(),
                up: None,
                mission: None,
            });
            out.len() - 1
        });
        out[unit].members.push(ix);
        unit_of[ix] = unit;
    }

    // Which unit each one hangs under: the unit of the card that spawned one of its cards, or the
    // container of its parent task.
    let by_task: HashMap<TaskId, usize> = out
        .iter()
        .enumerate()
        .filter_map(|(ix, unit)| Some((unit.task?, ix)))
        .collect();
    for ix in 0..out.len() {
        let spawner = out[ix]
            .members
            .iter()
            .filter_map(|&member| agents[member].parent.as_ref().and_then(|id| index.get(id)))
            .map(|&parent| unit_of[parent])
            .chain(out[ix].mission.and_then(|task| by_task.get(&task).copied()))
            .find(|&above| above != ix && out[above].session == out[ix].session);
        let Some(above) = spawner else { continue };
        // An edge that closes a loop is dropped.
        let mut at = Some(above);
        let mut steps = 0;
        while let Some(node) = at
            && node != ix
            && steps <= out.len()
        {
            at = out[node].up;
            steps += 1;
        }
        if at.is_none() {
            out[ix].up = Some(above);
        }
    }
    out
}

/// The groups of units that belong together inside a session: joined by a spawn or by a mission.
/// Answers a group number per unit.
fn missions(units: &[Unit]) -> Vec<usize> {
    let mut group: Vec<usize> = (0..units.len()).collect();
    let join = |group: &mut Vec<usize>, a: usize, b: usize| {
        let (a, b) = (find(group, a), find(group, b));
        if a != b {
            group[a.max(b)] = a.min(b);
        }
    };
    let mut by_mission: HashMap<(SessionId, TaskId), usize> = HashMap::new();
    for (ix, unit) in units.iter().enumerate() {
        if let Some(above) = unit.up {
            join(&mut group, ix, above);
        }
        if let Some(mission) = unit.mission {
            let first = *by_mission.entry((unit.session, mission)).or_insert(ix);
            join(&mut group, ix, first);
        }
    }
    (0..units.len()).map(|ix| find(&mut group, ix)).collect()
}

/// The box a card and its delegates are drawn in, with the card at `at`: the card alone, or the
/// fence round the ring. `moved` are the delegates a drag put somewhere else.
fn drawn(
    at: (f32, f32),
    slots: &[(f32, f32)],
    moved: &[(f32, f32)],
    card: (f32, f32),
) -> pack::Rect {
    let subs: Vec<(f32, f32)> = slots
        .iter()
        .chain(moved)
        .map(|slot| (at.0 + slot.0, at.1 + slot.1))
        .collect();
    fence(at, &subs).unwrap_or((at.0, at.1, card.0, card.1))
}

/// The fence a unit is drawn in, from the box round its cards. A container has a label above it.
fn fenced(hull: pack::Rect, labelled: bool) -> pack::Rect {
    let label = if labelled { GROUP_LABEL } else { 0.0 };
    (
        hull.0 - RING_PAD,
        hull.1 - RING_PAD - label,
        hull.2 + RING_PAD * 2.0,
        hull.3 + RING_PAD * 2.0 + label,
    )
}

/// One way to arrange a node: its size, where each of its parts sits, and which shape each part
/// takes.
struct Shape {
    size: (f32, f32),
    at: Vec<(f32, f32)>,
    picks: Vec<usize>,
}

/// One level of the arrangement. A node with `kids` packs them, and a node with none places its
/// `units` directly.
struct Node {
    /// What the level above leaves round this node.
    margin: f32,
    units: Vec<usize>,
    kids: Vec<Node>,
    shapes: Vec<Shape>,
}

impl Node {
    fn leaf(unit: usize, size: (f32, f32)) -> Node {
        Node {
            margin: UNIT_MARGIN,
            units: vec![unit],
            kids: Vec::new(),
            shapes: vec![Shape {
                size,
                at: vec![(0.0, 0.0)],
                picks: Vec::new(),
            }],
        }
    }

    /// Units hung under the units that spawned them, in up to five shapes.
    fn hung(
        members: &[usize],
        units: &[Unit],
        sizes: &[(f32, f32)],
        margin: f32,
        aspect: f32,
    ) -> Node {
        let local: HashMap<usize, usize> =
            members.iter().enumerate().map(|(n, &u)| (u, n)).collect();
        let held: Vec<(f32, f32)> = members.iter().map(|&u| sizes[u]).collect();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); members.len()];
        let mut roots: Vec<usize> = Vec::new();
        for (n, &unit) in members.iter().enumerate() {
            match units[unit].up.and_then(|above| local.get(&above)) {
                Some(&above) => kids[above].push(n),
                None => roots.push(n),
            }
        }
        // A tree that grows down in five widths, and one that grows to the right in three
        // heights. Down is the way a connector reads, so a tree to the right has to fit clearly
        // better to be taken.
        let gap = (TASK_GAP, SPAWN_DROP);
        let down = pack::tree(&held, &kids, &roots, gap, f32::INFINITY, false);
        let right = pack::tree(
            &held,
            &kids,
            &roots,
            (SPAWN_DROP, TASK_GAP),
            f32::INFINITY,
            true,
        );
        let mut tried: Vec<(Packing, f32)> = Vec::new();
        for part in [0.7f32, 0.5, 0.35, 0.25] {
            tried.push((
                pack::tree(&held, &kids, &roots, gap, down.1.0 * part, false),
                1.0,
            ));
        }
        for part in [0.6f32, 0.35] {
            let wrap = right.1.1 * part;
            tried.push((
                pack::tree(&held, &kids, &roots, (SPAWN_DROP, TASK_GAP), wrap, true),
                SIDEWAYS_COST,
            ));
        }
        tried.push((down, 1.0));
        tried.push((right, SIDEWAYS_COST));
        let mut shapes: Vec<Shape> = Vec::new();
        for target in targets(aspect, members.len()) {
            let (best, _) = tried
                .iter()
                .min_by(|a, b| {
                    (pack::cost(a.0.1, target) * a.1).total_cmp(&(pack::cost(b.0.1, target) * b.1))
                })
                .expect("eight trees");
            if !shapes.iter().any(|shape| shape.size == best.1) {
                shapes.push(Shape {
                    size: best.1,
                    at: best.0.clone(),
                    picks: Vec::new(),
                });
            }
        }
        Node {
            margin,
            units: members.to_vec(),
            kids: Vec::new(),
            shapes,
        }
    }

    /// Nodes packed against the frame, in up to five shapes. `only` keeps the one shape that
    /// fits `aspect`, which is what the canvas itself asks for.
    fn packed(kids: Vec<Node>, margin: f32, aspect: f32, brick: f32, only: bool) -> Node {
        let wanted = if only {
            vec![aspect]
        } else {
            targets(aspect, kids.len())
        };
        let mut shapes: Vec<Shape> = Vec::new();
        if kids.len() == 1 {
            // One part: every shape of it is a shape of this node.
            let pad = kids[0].margin;
            for (pick, shape) in kids[0].shapes.iter().enumerate() {
                shapes.push(Shape {
                    size: (shape.size.0 + pad * 2.0, shape.size.1 + pad * 2.0),
                    at: vec![(pad, pad)],
                    picks: vec![pick],
                });
            }
        } else {
            for target in wanted {
                let shape = Node::fit(&kids, target, brick);
                if !shapes.iter().any(|held| held.size == shape.size) {
                    shapes.push(shape);
                }
            }
        }
        Node {
            margin,
            units: Vec::new(),
            kids,
            shapes,
        }
    }

    /// The packing of `kids` that fits `target` best, with the shape of each part chosen for it.
    fn fit(kids: &[Node], target: f32, brick: f32) -> Shape {
        let pack = |picks: &[usize]| {
            let sizes: Vec<(f32, f32)> = kids
                .iter()
                .zip(picks)
                .map(|(kid, &pick)| {
                    let size = kid.shapes[pick].size;
                    (size.0 + kid.margin * 2.0, size.1 + kid.margin * 2.0)
                })
                .collect();
            pack::pack_fit(&sizes, target, brick)
        };
        // Every part starts in the same one of its shapes, once for each shape there is. From each
        // start, one part at a time takes another shape where the whole then fits better, until a
        // pass changes nothing. One start alone stops at a long strip with an empty corner.
        let most = kids.iter().map(|kid| kid.shapes.len()).max().unwrap_or(1);
        let mut held: Option<(Packing, Vec<usize>)> = None;
        for start in 0..most {
            let mut picks: Vec<usize> = kids
                .iter()
                .map(|kid| start.min(kid.shapes.len() - 1))
                .collect();
            let mut best = pack(&picks);
            for _ in 0..FIT_PASSES {
                let mut moved = false;
                for (ix, kid) in kids.iter().enumerate() {
                    for alt in 0..kid.shapes.len() {
                        let was = picks[ix];
                        if alt == was {
                            continue;
                        }
                        picks[ix] = alt;
                        let tried = pack(&picks);
                        if pack::cost(tried.1, target) < pack::cost(best.1, target) * 0.995 {
                            best = tried;
                            moved = true;
                        } else {
                            picks[ix] = was;
                        }
                    }
                }
                if !moved {
                    break;
                }
            }
            // The first start is the shape of the frame itself, so it wins a near tie.
            if held.as_ref().is_none_or(|(was, _)| {
                pack::cost(best.1, target) < pack::cost(was.1, target) * 0.995
            }) {
                held = Some((best, picks));
            }
        }
        let (best, picks) = held.expect("one start at least");
        Shape {
            size: best.1,
            at: best
                .0
                .iter()
                .zip(kids)
                .map(|(at, kid)| (at.0 + kid.margin, at.1 + kid.margin))
                .collect(),
            picks,
        }
    }

    /// Write where every unit under this node sits, with the node's own corner at `origin`.
    fn settle(&self, pick: usize, origin: (f32, f32), out: &mut [(f32, f32)]) {
        let shape = &self.shapes[pick];
        if self.kids.is_empty() {
            for (unit, at) in self.units.iter().zip(&shape.at) {
                out[*unit] = (origin.0 + at.0, origin.1 + at.1);
            }
            return;
        }
        for ((kid, at), pick) in self.kids.iter().zip(&shape.at).zip(&shape.picks) {
            kid.settle(*pick, (origin.0 + at.0, origin.1 + at.1), out);
        }
    }
}

/// How many times [`Node::fit`] goes over the parts from one start.
const FIT_PASSES: usize = 3;

/// The frame shapes a group is packed for: the canvas's own, two wider ones and two taller ones.
/// The level above takes the one that makes the whole fit best.
fn targets(aspect: f32, parts: usize) -> Vec<f32> {
    if parts < 2 {
        vec![aspect]
    } else {
        vec![
            aspect,
            aspect * 1.6,
            aspect / 1.6,
            aspect * 2.6,
            aspect / 2.6,
        ]
    }
}

/// The values of `keys` in the order they first appear, and the position of each key in them.
fn ranked<K: PartialEq>(keys: impl Iterator<Item = K>) -> (Vec<K>, Vec<usize>) {
    let mut seen: Vec<K> = Vec::new();
    let mut rank: Vec<usize> = Vec::new();
    for key in keys {
        let at = seen
            .iter()
            .position(|held| *held == key)
            .unwrap_or_else(|| {
                seen.push(key);
                seen.len() - 1
            });
        rank.push(at);
    }
    (seen, rank)
}

impl Layout {
    /// Arrange everything from scratch for a frame of the usual shape, with no project level.
    /// [`Self::auto_in`] is the same with both said.
    pub fn auto(
        agents: &[WorkAgent],
        tasks: &[TaskRecord],
        algo: Algo,
        rings: &Rings,
        card: (f32, f32),
    ) -> Self {
        Self::auto_in(agents, tasks, algo, rings, card, &View::default())
    }

    /// Arrange everything from scratch, reading only the definitions.
    ///
    /// The arrangement is solved bottom-up, and every level packs the rigid boxes of the level
    /// below: a ring fixes a card's box, the cards a unit's, the units a mission's, the missions a
    /// session's, the sessions a project's, and the projects the canvas. A group is packed for
    /// five frame shapes, and the level above takes the one that makes the whole canvas fit
    /// `view`'s frame at the highest zoom. A unit sits under the unit that spawned it.
    ///
    /// `card` is the plain card size to lay out at and reserve room for — [`CARD_WIDTH`] and
    /// [`TEAMS_CARD_HEIGHT`] for Teams. The size is an argument rather than a constant read here,
    /// so one engine lays out any card size its callers draw.
    pub fn auto_in(
        agents: &[WorkAgent],
        tasks: &[TaskRecord],
        algo: Algo,
        rings: &Rings,
        card: (f32, f32),
        view: &View,
    ) -> Self {
        let mut layout = Self::default();
        let aspect = view.shape();
        let ring = algo.ring();
        let defs = units(agents, tasks);

        // The cards of each unit, and the fence they are drawn in.
        let mut insides: Vec<Contents> = Vec::with_capacity(defs.len());
        let mut fences: Vec<pack::Rect> = Vec::with_capacity(defs.len());
        for unit in &defs {
            let members: Vec<&WorkAgent> = unit.members.iter().map(|&ix| &agents[ix]).collect();
            let inside = algo.inside_of(&members, rings, card, aspect);
            let boxes: Vec<pack::Rect> = inside
                .cards
                .iter()
                .map(|(id, at)| drawn(*at, &ring(rings.get(id).copied().unwrap_or(0)), &[], card))
                .collect();
            fences.push(fenced(union(&boxes), unit.task.is_some()));
            insides.push(inside);
        }
        let sizes: Vec<(f32, f32)> = fences.iter().map(|rect| (rect.2, rect.3)).collect();

        // The levels above the unit: mission, session, project, canvas.
        let spread = algo.spread();
        let brick = algo.brick(card);
        let group = missions(&defs);
        let (sessions, session_of) = ranked(defs.iter().map(|unit| unit.session));
        let (projects, project_of) = ranked(sessions.iter().map(|id| view.project_of(*id)));
        let mut project_nodes: Vec<Vec<Node>> = projects.iter().map(|_| Vec::new()).collect();
        for (session, _) in sessions.iter().enumerate() {
            let held: Vec<usize> = (0..defs.len())
                .filter(|&ix| session_of[ix] == session)
                .collect();
            let (roots, rank) = ranked(held.iter().map(|&ix| group[ix]));
            let mut parts: Vec<Node> = Vec::with_capacity(roots.len());
            for mission in 0..roots.len() {
                let members: Vec<usize> = held
                    .iter()
                    .zip(&rank)
                    .filter(|(_, at)| **at == mission)
                    .map(|(ix, _)| *ix)
                    .collect();
                let margin = UNIT_MARGIN + MISSION_MARGIN * spread;
                parts.push(if members.len() == 1 {
                    Node::leaf(members[0], sizes[members[0]])
                } else if members.iter().any(|&ix| defs[ix].up.is_some()) {
                    Node::hung(&members, &defs, &sizes, margin, aspect)
                } else {
                    let leaves = members
                        .iter()
                        .map(|&ix| Node::leaf(ix, sizes[ix]))
                        .collect();
                    Node::packed(leaves, margin - UNIT_MARGIN, aspect, brick, false)
                });
            }
            project_nodes[project_of[session]].push(Node::packed(
                parts,
                SESSION_MARGIN * spread,
                aspect,
                brick,
                false,
            ));
        }
        let several = project_nodes.len() > 1;
        let mut tops: Vec<Node> = Vec::new();
        for nodes in project_nodes {
            if several {
                tops.push(Node::packed(
                    nodes,
                    PROJECT_MARGIN * spread,
                    aspect,
                    brick,
                    false,
                ));
            } else {
                tops.extend(nodes);
            }
        }
        let canvas = Node::packed(tops, 0.0, aspect, brick, true);

        let mut at = vec![(0.0f32, 0.0f32); defs.len()];
        if !canvas.shapes.is_empty() {
            canvas.settle(0, (0.0, 0.0), &mut at);
        }
        // The first fence starts at the margin, whatever the margins of the levels came to.
        let left = at.iter().map(|spot| spot.0).fold(f32::INFINITY, f32::min);
        let top = at.iter().map(|spot| spot.1).fold(f32::INFINITY, f32::min);
        for (ix, unit) in defs.iter().enumerate() {
            // Where the frame of the unit's cards is: the fence's corner, less where the fence
            // starts in that frame.
            let frame = (
                at[ix].0 - left + LAYOUT_MARGIN - fences[ix].0,
                at[ix].1 - top + LAYOUT_MARGIN - fences[ix].1,
            );
            if let Some(task) = unit.task {
                layout.tasks.insert(task, frame);
            }
            for (id, offset) in &insides[ix].cards {
                let Some(agent) = agents.iter().find(|agent| agent.id == *id) else {
                    continue;
                };
                layout.put_card(agent, (frame.0 + offset.0, frame.1 + offset.1));
            }
        }

        // A container with nothing in it is not drawn, so it takes no room — but it still gets an
        // origin, because a card dropped into it needs a frame to hang off.
        for task in tasks {
            if layout.tasks.contains_key(&task.id) {
                continue;
            }
            let corner = defs
                .iter()
                .enumerate()
                .filter(|(_, unit)| Some(unit.session) == task.session)
                .map(|(ix, _)| (at[ix].0 - left, at[ix].1 - top))
                .fold(None, |best: Option<(f32, f32)>, spot| match best {
                    Some(held) => Some((held.0.min(spot.0), held.1.min(spot.1))),
                    None => Some(spot),
                })
                .unwrap_or((0.0, 0.0));
            layout.tasks.insert(
                task.id,
                (
                    corner.0 + LAYOUT_MARGIN + GROUP_PAD,
                    corner.1 + LAYOUT_MARGIN + GROUP_PAD + GROUP_LABEL,
                ),
            );
        }
        layout
    }

    /// [`Self::place_new_in`] for a frame of the usual shape, with no project level.
    pub fn place_new(
        &mut self,
        agents: &[WorkAgent],
        tasks: &[TaskRecord],
        algo: Algo,
        rings: &Rings,
        card: (f32, f32),
    ) {
        self.place_new_in(agents, tasks, algo, rings, card, &View::default());
    }

    /// Give anything the arrangement has never seen a place of its own, in free room near its
    /// relatives. `auto` is the whole arrangement recomputed and discards every hand-placed
    /// position, which is why only a tidy may call it. This is what an arriving card gets.
    ///
    /// What is already placed is read where it really is, hand-placed positions included, and it
    /// does not move while the arrival fits. A new card in a placed unit goes under the card that
    /// spawned it. A new unit, and a whole new mission, session or project, is arranged the way a
    /// tidy arranges it and put down as one piece next to the group it belongs to. Then
    /// [`Self::make_room`] runs, because a unit that got a card may have grown into its neighbour.
    pub fn place_new_in(
        &mut self,
        agents: &[WorkAgent],
        tasks: &[TaskRecord],
        algo: Algo,
        rings: &Rings,
        card: (f32, f32),
        view: &View,
    ) {
        // A card that the host filed under another task arrives in that task. Its old offset is
        // from the corner of another container.
        for agent in agents {
            if self
                .homes
                .get(&agent.id)
                .is_some_and(|home| *home != agent.task)
            {
                self.agents.remove(&agent.id);
                self.homes.remove(&agent.id);
            }
        }
        let tidy = Self::auto_in(agents, tasks, algo, rings, card, view);
        let defs = units(agents, tasks);
        let placed = |layout: &Self, unit: &Unit| {
            unit.members
                .iter()
                .any(|&ix| layout.agents.contains_key(&agents[ix].id))
        };
        if !defs.iter().any(|unit| placed(self, unit)) {
            // Nothing is on the canvas: the tidy arrangement is the arrangement.
            self.tasks.extend(tidy.tasks);
            self.agents.extend(tidy.agents);
            self.homes.extend(tidy.homes);
            return;
        }
        let aspect = view.shape();
        let ring = algo.ring();

        // A new card in a unit that is on the canvas.
        let old: Vec<bool> = defs.iter().map(|unit| placed(self, unit)).collect();
        let mut arrived = old.iter().any(|old| !old);
        for (at, (unit, _)) in defs
            .iter()
            .zip(&old)
            .enumerate()
            .filter(|(_, (_, old))| **old)
        {
            for &ix in &unit.members {
                if !self.agents.contains_key(&agents[ix].id) {
                    // The fences of the other units: the card takes room that is clear of them
                    // where the unit has some, so its unit does not grow into a neighbour.
                    let others: Vec<pack::Rect> = defs
                        .iter()
                        .enumerate()
                        .filter(|(other, _)| *other != at)
                        .filter_map(|(_, other)| self.unit_rect(other, agents, rings, ring, card))
                        .collect();
                    self.seat(ix, unit, &others, agents, rings, ring, card, aspect);
                    arrived = true;
                }
            }
        }

        // The new units, gathered into the largest groups that are new as a whole.
        let group = missions(&defs);
        let (_, session_of) = ranked(defs.iter().map(|unit| unit.session));
        let (_, project_of) = ranked(defs.iter().map(|unit| view.project_of(unit.session)));
        let keys: Vec<[usize; 3]> = (0..defs.len())
            .map(|ix| [project_of[ix], session_of[ix], group[ix]])
            .collect();
        // How many levels of keys a unit shares with something on the canvas.
        let shared = |ix: usize, old: &[bool]| {
            (0..defs.len())
                .filter(|&other| old[other])
                .map(|other| {
                    (0..3)
                        .take_while(|&l| keys[ix][l] == keys[other][l])
                        .count()
                })
                .max()
                .unwrap_or(0)
        };
        let mut real: Vec<Option<pack::Rect>> = defs
            .iter()
            .zip(&old)
            .map(|(unit, old)| {
                old.then(|| self.unit_rect(unit, agents, rings, ring, card))
                    .flatten()
            })
            .collect();
        let was = old.clone();
        let mut done = old;
        for first in 0..defs.len() {
            if done[first] {
                continue;
            }
            let depth = shared(first, &was);
            // The piece is the whole new group one level under what is shared: a project, a
            // session or a mission. A new unit of a mission that is on the canvas goes alone.
            let batch: Vec<usize> = (first..defs.len())
                .filter(|&ix| !done[ix])
                .filter(|&ix| match depth {
                    3 => ix == first,
                    _ => keys[ix][..=depth] == keys[first][..=depth],
                })
                .collect();
            let rects: Vec<pack::Rect> = batch
                .iter()
                .filter_map(|&ix| tidy.unit_rect(&defs[ix], agents, rings, ring, card))
                .collect();
            let hull = union(&rects);

            let level = |other: usize| {
                (0..3)
                    .take_while(|&l| keys[first][l] == keys[other][l])
                    .count()
            };
            let blocks: Vec<pack::Block> = (0..defs.len())
                .filter_map(|other| {
                    Some(pack::Block {
                        rect: real[other]?,
                        gap: [
                            2.0 * (UNIT_MARGIN + SESSION_MARGIN + PROJECT_MARGIN),
                            2.0 * (UNIT_MARGIN + SESSION_MARGIN),
                            2.0 * UNIT_MARGIN + MISSION_MARGIN,
                            2.0 * UNIT_MARGIN,
                        ][level(other)],
                    })
                })
                .collect();
            let everything: Vec<pack::Rect> = real.iter().flatten().copied().collect();
            let kin: Vec<pack::Rect> = (0..defs.len())
                .filter(|&other| level(other) >= depth)
                .filter_map(|other| real[other])
                .collect();
            // The unit this one hangs under, where it is on the canvas: the place is under it.
            let above = (batch.len() == 1)
                .then(|| defs[first].up.and_then(|up| real[up]))
                .flatten();
            let wish = pack::Wish {
                size: (hull.2, hull.3),
                near: above.or((!kin.is_empty()).then(|| union(&kin))),
                ideal: above.map(|up| (up.0 + (up.2 - hull.2) / 2.0, up.1 + up.3 + SPAWN_DROP)),
                canvas: union(&everything),
                aspect,
                grow: 1.5,
            };
            // The regions of the other groups, one level at a time: the piece and its own group
            // together stay out of them, so a project does not grow into another one.
            let regions: Vec<(pack::Rect, Vec<pack::Rect>)> = (1..=2usize)
                .map(|l| {
                    let own: Vec<pack::Rect> = (0..defs.len())
                        .filter(|&other| level(other) >= l)
                        .filter_map(|other| real[other])
                        .collect();
                    let (_, rank) = ranked((0..defs.len()).map(|other| keys[other][..l].to_vec()));
                    let mut others: HashMap<usize, Vec<pack::Rect>> = HashMap::new();
                    for other in 0..defs.len() {
                        if level(other) == l - 1
                            && let Some(rect) = real[other]
                        {
                            others.entry(rank[other]).or_default().push(rect);
                        }
                    }
                    (
                        union(&own),
                        others.values().map(|rects| union(rects)).collect(),
                    )
                })
                .collect();
            let spot = pack::find_spot(&wish, &blocks, |rect| {
                regions.iter().all(|(own, others)| {
                    let grown = if own.2 > 0.0 {
                        union(&[*own, rect])
                    } else {
                        rect
                    };
                    others
                        .iter()
                        .all(|other| !pack::near(grown, *other, UNIT_ROOM))
                })
            });

            let by = (spot.0 - hull.0, spot.1 - hull.1);
            for &ix in &batch {
                let unit = &defs[ix];
                if let Some(task) = unit.task {
                    let origin = tidy.task_origin(task);
                    self.tasks.insert(task, (origin.0 + by.0, origin.1 + by.1));
                }
                for &member in &unit.members {
                    let at = tidy.at(&agents[member]);
                    self.put_card(&agents[member], (at.0 + by.0, at.1 + by.1));
                }
                real[ix] = self.unit_rect(unit, agents, rings, ring, card);
                done[ix] = true;
            }
        }

        // A container nobody is in yet still gets the frame a tidy gives it.
        for (task, origin) in tidy.tasks {
            self.tasks.entry(task).or_insert(origin);
        }
        // With no arrival nothing grew, and what is on the canvas stays as it was put.
        if arrived {
            self.make_room(agents, tasks, algo, rings, card, view);
        }
    }

    /// Give boxes that grew into each other their room back. Answers whether anything moved.
    ///
    /// A ring grows after the cards are placed, and a container grows when a card arrives. First
    /// the cards of one unit are pushed apart, then the units. A clash of two units of one session
    /// moves one unit. A clash across two sessions moves a whole session, and a clash across two
    /// projects a whole project, so a group keeps its shape. Everything moves right or down only,
    /// by the least that clears the clash, so neighbours keep their order. With no clash nothing
    /// moves, hand-placed cards included.
    pub fn make_room(
        &mut self,
        agents: &[WorkAgent],
        tasks: &[TaskRecord],
        algo: Algo,
        rings: &Rings,
        card: (f32, f32),
        view: &View,
    ) -> bool {
        let defs = units(agents, tasks);
        let ring = algo.ring();
        let mut moved = false;

        for unit in &defs {
            let held: Vec<usize> = unit
                .members
                .iter()
                .copied()
                .filter(|&ix| self.agents.contains_key(&agents[ix].id))
                .collect();
            if held.len() < 2 {
                continue;
            }
            let was: Vec<pack::Rect> = held
                .iter()
                .map(|&ix| self.card_rect(&agents[ix], rings, ring, card))
                .collect();
            let mut now = was.clone();
            let keys = vec![[0u64; 0]; held.len()];
            if !pack::separate(&mut now, &keys, &[CARD_ROOM], None) {
                continue;
            }
            moved = true;
            for ((&ix, was), now) in held.iter().zip(&was).zip(&now) {
                let at = self.at(&agents[ix]);
                self.put_card(&agents[ix], (at.0 + now.0 - was.0, at.1 + now.1 - was.1));
            }
        }

        let (_, session_of) = ranked(defs.iter().map(|unit| unit.session));
        let (_, project_of) = ranked(defs.iter().map(|unit| view.project_of(unit.session)));
        let held: Vec<(usize, pack::Rect)> = defs
            .iter()
            .enumerate()
            .filter_map(|(ix, unit)| Some((ix, self.unit_rect(unit, agents, rings, ring, card)?)))
            .collect();
        let mut now: Vec<pack::Rect> = held.iter().map(|(_, rect)| *rect).collect();
        let keys: Vec<[u64; 2]> = held
            .iter()
            .map(|(ix, _)| [project_of[*ix] as u64, session_of[*ix] as u64])
            .collect();
        if pack::separate(
            &mut now,
            &keys,
            &[PROJECT_ROOM, SESSION_ROOM, UNIT_ROOM],
            Some(view.shape()),
        ) {
            moved = true;
            for ((ix, was), now) in held.iter().zip(&now) {
                let by = (now.0 - was.0, now.1 - was.1);
                if by == (0.0, 0.0) {
                    continue;
                }
                let unit = &defs[*ix];
                match unit.task {
                    // The cards of a container hang off its origin, so the origin is all that moves.
                    Some(task) => {
                        let origin = self.task_origin(task);
                        self.tasks.insert(task, (origin.0 + by.0, origin.1 + by.1));
                    }
                    None => {
                        for &member in &unit.members {
                            if let Some(at) = self.agents.get_mut(&agents[member].id) {
                                *at = (at.0 + by.0, at.1 + by.1);
                            }
                        }
                    }
                }
            }
        }
        moved
    }

    /// Put one new card into a unit that is on the canvas: under the card that spawned it where
    /// that is free, or in the nearest free room beside the unit's cards.
    #[allow(clippy::too_many_arguments)] // The arguments are independent inputs of one draw.
    fn seat(
        &mut self,
        ix: usize,
        unit: &Unit,
        others: &[pack::Rect],
        agents: &[WorkAgent],
        rings: &Rings,
        ring: RingFn,
        card: (f32, f32),
        aspect: f32,
    ) {
        let agent = &agents[ix];
        let rect_of =
            |layout: &Self, member: usize| layout.card_rect(&agents[member], rings, ring, card);
        let count = rings.get(&agent.id).copied().unwrap_or(0);
        // The room the card takes, measured with the card at the origin.
        let own = drawn((0.0, 0.0), &ring(count), &[], card);
        let held: Vec<(usize, pack::Rect)> = unit
            .members
            .iter()
            .filter(|&&member| self.agents.contains_key(&agents[member].id))
            .map(|&member| (member, rect_of(self, member)))
            .collect();
        let gap = CARD_GAP_Y;
        let blocks: Vec<pack::Block> = held
            .iter()
            .map(|(_, rect)| pack::Block { rect: *rect, gap })
            .collect();
        let rects: Vec<pack::Rect> = held.iter().map(|(_, rect)| *rect).collect();
        let above = held
            .iter()
            .find(|(member, _)| Some(agents[*member].id) == agent.parent)
            .map(|(_, rect)| *rect);
        let wish = pack::Wish {
            size: (own.2, own.3),
            near: above.or(Some(union(&rects))),
            ideal: above.map(|up| (up.0 + (up.2 - own.2) / 2.0, up.1 + up.3 + CARD_GAP_Y)),
            canvas: union(&rects),
            aspect,
            // Under its spawner first: the shape of the unit matters less than the connector.
            grow: 0.25,
        };
        let labelled = unit.task.is_some();
        let spot = pack::find_spot(&wish, &blocks, |rect| {
            let fence = fenced(rect, labelled);
            !others
                .iter()
                .any(|other| pack::near(fence, *other, SESSION_ROOM))
        });
        self.put_card(agent, (spot.0 - own.0, spot.1 - own.1));
    }

    /// Put a card at a point on the canvas, whatever frame it hangs off.
    fn put_card(&mut self, agent: &WorkAgent, at: (f32, f32)) {
        let origin = agent
            .task
            .map(|task| self.task_origin(task))
            .unwrap_or((0.0, 0.0));
        self.file_agent(agent.id, agent.task, (at.0 - origin.0, at.1 - origin.1));
    }

    /// The box one card and its delegates are drawn in, where the card is now.
    ///
    /// The delegates a drag moved are read from their offsets. Which of the ring's slots they
    /// left is not known here, so the slots count too and the box can be a little too large.
    fn card_rect(
        &self,
        agent: &WorkAgent,
        rings: &Rings,
        ring: RingFn,
        card: (f32, f32),
    ) -> pack::Rect {
        let count = rings.get(&agent.id).copied().unwrap_or(0);
        let moved: Vec<(f32, f32)> = if count == 0 {
            Vec::new()
        } else {
            self.subs
                .get(&agent.id)
                .map(|subs| subs.values().copied().collect())
                .unwrap_or_default()
        };
        drawn(self.at(agent), &ring(count), &moved, card)
    }

    /// The fence a unit is drawn in, from where its placed cards are. `None` with none placed.
    fn unit_rect(
        &self,
        unit: &Unit,
        agents: &[WorkAgent],
        rings: &Rings,
        ring: RingFn,
        card: (f32, f32),
    ) -> Option<pack::Rect> {
        let boxes: Vec<pack::Rect> = unit
            .members
            .iter()
            .filter(|&&ix| self.agents.contains_key(&agents[ix].id))
            .map(|&ix| self.card_rect(&agents[ix], rings, ring, card))
            .collect();
        (!boxes.is_empty()).then(|| fenced(union(&boxes), unit.task.is_some()))
    }

    pub fn task_origin(&self, task: TaskId) -> (f32, f32) {
        self.tasks.get(&task).copied().unwrap_or((
            LAYOUT_MARGIN + GROUP_PAD,
            LAYOUT_MARGIN + GROUP_PAD + GROUP_LABEL,
        ))
    }

    /// An agent's offset inside its task, or its position when it has none.
    pub fn offset(&self, agent: AgentId) -> (f32, f32) {
        self.agents.get(&agent).copied().unwrap_or_default()
    }

    /// Where a card is drawn, on the canvas.
    pub fn at(&self, agent: &WorkAgent) -> (f32, f32) {
        let origin = agent
            .task
            .map(|task| self.task_origin(task))
            .unwrap_or((0.0, 0.0));
        let offset = self.offset(agent.id);
        (origin.0 + offset.0, origin.1 + offset.1)
    }

    pub fn place_task(&mut self, task: TaskId, origin: (f32, f32)) {
        self.tasks.insert(task, origin);
    }

    pub fn place_agent(&mut self, agent: AgentId, offset: (f32, f32)) {
        self.agents.insert(agent, offset);
    }

    /// Put a card at an offset inside a task, or at a point on the canvas for `None`. What a drop
    /// into a container calls: the record names the new task only after the host confirms it.
    pub fn file_agent(&mut self, agent: AgentId, task: Option<TaskId>, offset: (f32, f32)) {
        self.agents.insert(agent, offset);
        self.homes.insert(agent, task);
    }

    /// A delegate's offset inside its parent card, where it has been given one. `None` is a
    /// delegate nobody has moved, which draws in the slot [`sub_slot`] gives it.
    pub fn sub_offset(&self, agent: AgentId, sub: &str) -> Option<(f32, f32)> {
        self.subs.get(&agent)?.get(sub).copied()
    }

    pub fn place_sub(&mut self, agent: AgentId, sub: String, offset: (f32, f32)) {
        self.subs.entry(agent).or_default().insert(sub, offset);
    }
}

/// One container's contents: an offset per card, and the size those cards take up.
pub struct Contents {
    pub cards: Vec<(AgentId, (f32, f32))>,
    pub width: f32,
    pub height: f32,
}

impl Contents {
    pub fn empty() -> Self {
        Contents {
            cards: Vec::new(),
            width: 0.0,
            height: 0.0,
        }
    }
}

/// Every card's reserved box and where the card sits inside it, for one container's members.
///
/// **A row is laid out by these, not by `CARD_WIDTH`.** A ring wider than its card moves the card
/// that wears it, and the neighbour beside it, and until this existed no arrangement could say so.
pub struct Boxes {
    boxes: HashMap<AgentId, (f32, f32)>,
    leads: HashMap<AgentId, (f32, f32)>,
    /// The plain card size this set was measured at — [`box_of`](Self::box_of)'s answer for a
    /// member the map never heard of, which is what it would have gotten from [`card_box`] anyway.
    card: (f32, f32),
}

impl Boxes {
    pub fn of(members: &[&WorkAgent], rings: &Rings, ring: RingFn, card: (f32, f32)) -> Self {
        Boxes {
            boxes: members
                .iter()
                .map(|m| (m.id, card_box(m.id, rings, ring, card)))
                .collect(),
            leads: members
                .iter()
                .map(|m| (m.id, card_lead(m.id, rings, ring, card)))
                .collect(),
            card,
        }
    }

    pub fn box_of(&self, agent: AgentId) -> (f32, f32) {
        self.boxes.get(&agent).copied().unwrap_or(self.card)
    }

    pub fn lead_of(&self, agent: AgentId) -> (f32, f32) {
        self.leads.get(&agent).copied().unwrap_or((0.0, 0.0))
    }

    /// How wide a row of cards is once each one is as wide as its own ring.
    pub fn span(&self, row: &[AgentId]) -> f32 {
        if row.is_empty() {
            return 0.0;
        }
        row.iter().map(|a| self.box_of(*a).0).sum::<f32>() + CARD_GAP_X * (row.len() - 1) as f32
    }

    /// The tallest box on a row.
    pub fn tall(&self, row: &[AgentId]) -> f32 {
        row.iter().map(|a| self.box_of(*a).1).fold(0.0f32, f32::max)
    }

    /// Rows of cards, each centred in `width`, each as tall and as wide as its own ring needs.
    pub fn lay(&self, chunks: &[Vec<AgentId>], width: f32) -> Contents {
        let mut cards = Vec::new();
        let mut y = 0.0f32;
        let mut height = 0.0f32;
        for chunk in chunks {
            // Short rows are centred over long ones, so a coordinator sits above the middle of its
            // workers rather than over the leftmost one.
            let mut x = (width - self.span(chunk)) / 2.0;
            for agent in chunk {
                let lead = self.lead_of(*agent);
                cards.push((*agent, (x + lead.0, y + lead.1)));
                x += self.box_of(*agent).0 + CARD_GAP_X;
            }
            let tall = self.tall(chunk);
            height = y + tall;
            y += tall + CARD_GAP_Y;
        }
        Contents {
            cards,
            width,
            height,
        }
    }

    /// The rows folded so each block it makes reads at `target`, and laid out.
    ///
    /// **The one place a row is folded to the screen's shape.** Both the wrapped stacks here and
    /// the island shapes in [`super::shapes`] ask this rather than each working the fold out, so a
    /// change to what "reads at the target" means moves one number and not three.
    pub fn fold_to(&self, rows: &[Vec<AgentId>], target: f32) -> Contents {
        let per_line: Vec<usize> = rows
            .iter()
            .map(|row| {
                let biggest =
                    row.iter()
                        .map(|a| self.box_of(*a))
                        .fold((0.0f32, 0.0f32), |best, b| {
                            if b.0 * b.1 > best.0 * best.1 { b } else { best }
                        });
                break_to(row.len(), biggest, target)
            })
            .collect();
        let chunks = chunked(rows, &per_line);
        let width = chunks
            .iter()
            .map(|chunk| self.span(chunk))
            .fold(0.0f32, f32::max);
        self.lay(&chunks, width)
    }
}

/// The same depth rows, folded to the shape of the screen rather than to a square.
///
/// `target` is the shape to fold to, width over height.
fn stack_aspect(
    members: &[&WorkAgent],
    rings: &Rings,
    ring: RingFn,
    target: f32,
    card: (f32, f32),
) -> Contents {
    let rows = rows_by_depth(members);
    if rows.is_empty() {
        return Contents::empty();
    }
    Boxes::of(members, rings, ring, card).fold_to(&rows, target)
}

/// Each row cut into lines of at most its own `per`.
pub fn chunked(rows: &[Vec<AgentId>], per_line: &[usize]) -> Vec<Vec<AgentId>> {
    let mut out = Vec::new();
    for (row, per) in rows.iter().zip(per_line) {
        for chunk in row.chunks((*per).max(1)) {
            out.push(chunk.to_vec());
        }
    }
    out
}

/// How many cards a row takes before it folds, so the block it makes reads at `target`.
pub fn break_to(cards: usize, size: (f32, f32), target: f32) -> usize {
    if cards <= 1 {
        return 1;
    }
    let (mut best, mut mark) = (1usize, f32::INFINITY);
    for per in 1..=cards {
        let lines = cards.div_ceil(per);
        let wide = per as f32 * size.0 + (per - 1) as f32 * CARD_GAP_X;
        let tall = lines as f32 * size.1 + (lines - 1) as f32 * CARD_GAP_Y;
        let off = if tall > 0.0 {
            ((wide / tall) / target).ln().abs()
        } else {
            f32::INFINITY
        };
        if off < mark - 1e-9 {
            best = per;
            mark = off;
        }
    }
    best
}

/// The cards of one set, gathered into a row per hand-off depth. What every inner arrangement
/// starts from, so they disagree about shape rather than about who answers to whom.
pub fn rows_by_depth(members: &[&WorkAgent]) -> Vec<Vec<AgentId>> {
    if members.is_empty() {
        return Vec::new();
    }

    // Only a parent inside the same set counts. An agent answering to one outside it is a root
    // here, and the connector to its parent is drawn across the boundary.
    let mut parents: HashMap<AgentId, AgentId> = HashMap::new();
    for agent in members {
        if let Some(parent) = agent.parent
            && members.iter().any(|m| m.id == parent)
        {
            parents.insert(agent.id, parent);
        }
    }

    let mut rows: Vec<Vec<AgentId>> = Vec::new();
    for agent in members {
        let depth = depth_of(agent.id, &parents);
        if rows.len() <= depth {
            rows.resize(depth + 1, Vec::new());
        }
        rows[depth].push(agent.id);
    }
    rows
}

/// How many hand-offs deep an agent is inside its own container. The walk is bounded by the number
/// of edges, so a parent chain that loops stops rather than spinning.
fn depth_of(agent: AgentId, parents: &HashMap<AgentId, AgentId>) -> usize {
    let mut depth = 0;
    let mut at = agent;
    while let Some(&parent) = parents.get(&at) {
        depth += 1;
        at = parent;
        if depth > parents.len() {
            break;
        }
    }
    depth
}

/// Best-fit skyline packing into a container `width`.
///
/// Boxes are placed biggest first — a large box dropped into a nearly full canvas has nowhere to go
/// — and each takes the ledge that grows the bounding box least, so the result stays compact
/// instead of merely filling rows. **Positions come back indexed the same as `sizes`** even though
/// the packer visits them sorted, because the caller is placing containers it named in record
/// order.
/// The same packing, told whether the container width is a decision already taken.
///
/// The greedy "smallest bounding box so far" rule has one failure: a set of boxes of much the same
/// width stacks into a single column whatever `width` it is given, because starting a second column
/// always grows the box more than another row does. `commit` charges a slot for the **height** it
/// costs against the width already chosen, which is what makes sweeping widths in [`pack_best`]
/// mean anything. The four original arrangements never pass it.
pub(super) fn pack_skyline_in(sizes: &[(f32, f32)], width: f32, gap: f32, commit: bool) -> Packing {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| {
        longest(sizes[b])
            .total_cmp(&longest(sizes[a]))
            .then(a.cmp(&b))
    });

    // Every box carries its gap on the right and below, so nothing downstream has to reason about
    // the space between two of them: boxes that touch in the packer are `gap` apart on the canvas.
    let room = width + gap;
    // The skyline is a fence: each node is (x, height) and holds until the next node's x.
    let mut fence: Vec<(f32, f32)> = vec![(0.0, 0.0)];
    let mut at = vec![(0.0f32, 0.0f32); sizes.len()];
    let mut extent = (0.0f32, 0.0f32);

    for ix in order {
        let (w, h) = (sizes[ix].0 + gap, sizes[ix].1 + gap);
        let mut best: Option<(f32, f32, f32)> = None;
        for node in 0..fence.len() {
            let x = fence[node].0;
            if x + w > room + EPS {
                continue;
            }
            let y = ledge(&fence, x, w);
            let wide = if commit {
                width
            } else {
                extent.0.max(x + w - gap)
            };
            let grown = wide * extent.1.max(y + h - gap);
            // Ties go to the topmost, then the leftmost: two placements that cost the same should
            // resolve the same way every tidy, and reading order is the one the eye expects.
            if best.is_none_or(|(bg, bx, by)| {
                grown < bg - EPS || (grown < bg + EPS && (y < by - EPS || (y < by + EPS && x < bx)))
            }) {
                best = Some((grown, x, y));
            }
        }
        // Nothing fits only when a single box is wider than the container, which `pack_best` rules
        // out by clamping. On top of the pile is then the one placement that cannot overlap.
        let (x, y) = match best {
            Some((_, x, y)) => (x, y),
            None => (0.0, fence.iter().map(|n| n.1).fold(0.0f32, f32::max)),
        };
        raise(&mut fence, x, w, y + h);
        at[ix] = (x, y);
        extent.0 = extent.0.max(x + w - gap);
        extent.1 = extent.1.max(y + h - gap);
    }
    (at, extent)
}

fn longest(size: (f32, f32)) -> f32 {
    size.0.max(size.1)
}

/// How high a box starting at `x` and `w` wide has to sit to clear the fence under it.
fn ledge(fence: &[(f32, f32)], x: f32, w: f32) -> f32 {
    let mut y = 0.0f32;
    for (ix, &(sx, height)) in fence.iter().enumerate() {
        let end = fence.get(ix + 1).map(|n| n.0).unwrap_or(f32::INFINITY);
        if end <= x + EPS || sx >= x + w - EPS {
            continue;
        }
        y = y.max(height);
    }
    y
}

/// Raise the fence over `[x, x + w)` to `top`, which is what placing a box does to it.
fn raise(fence: &mut Vec<(f32, f32)>, x: f32, w: f32, top: f32) {
    let right = x + w;
    let beyond = height_at(fence, right);
    fence.retain(|&(sx, _)| sx < x - EPS || sx > right + EPS);
    fence.push((x, top));
    fence.push((right, beyond));
    fence.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Two nodes at one x, or a node at the height it already was, say nothing.
    fence.dedup_by(|b, a| b.0 <= a.0 + EPS || (b.1 - a.1).abs() < EPS);
}

fn height_at(fence: &[(f32, f32)], x: f32) -> f32 {
    fence
        .iter()
        .rev()
        .find(|(sx, _)| *sx <= x + EPS)
        .map(|(_, height)| *height)
        .unwrap_or(0.0)
}

/// How bad a packing is — smaller is better.
///
/// Area alone would take a long ribbon over a square of the same size, and a square is what fits on
/// a screen, so the bounding box is charged for how far it is from square and for the room it
/// wastes. Both charges are fractions of the area, which keeps them unitless: **these two weights
/// are the whole tuning surface**, and the gaps between boxes count as waste because they are
/// constant across the candidates being compared.
/// `target` is the shape the packing is wanted at: `1.0` is the square the four original
/// arrangements ask for, and a viewport's `w / h` is what a screen actually is. The penalty is the
/// distance from that shape either way, so a ribbon and a tower are both charged and a rectangle
/// is not — and at `target = 1.0` the arithmetic is the square one, unchanged.
fn score(extent: (f32, f32), content: f32, target: f32) -> f32 {
    /// What a bounding box twice as far from the target as it should be costs: a third of its area.
    const OFF_TARGET: f32 = 0.35;
    /// What a bounding box of pure whitespace would cost: half as much again.
    const WASTED: f32 = 0.5;

    let area = extent.0 * extent.1;
    if area <= 0.0 {
        return 0.0;
    }
    let ratio = (extent.0 / extent.1) / target;
    let off = ratio.max(1.0 / ratio);
    let waste = ((area - content) / area).clamp(0.0, 1.0);
    area * (1.0 + OFF_TARGET * (off - 1.0) + WASTED * waste)
}

/// Pack against a handful of container widths and keep the best-scoring result.
///
/// Nothing here searches. Four candidates either side of the square root of the content's area,
/// never narrower than the widest single box, is enough to beat any fixed width; a local search
/// over the same boxes would cost a frame's arithmetic for a difference nobody can see.
/// The widths tried hang off the side of the `target`-shaped rectangle of the same area, so asking
/// for a 1.6:1 screen tries wider containers than asking for a square — and `target = 1.0` is the
/// square, arithmetic for arithmetic.
pub fn pack_best(sizes: &[(f32, f32)], gap: f32, target: f32, commit: bool) -> Packing {
    let content: f32 = sizes.iter().map(|(w, h)| w * h).sum();
    let widest = sizes.iter().map(|s| s.0).fold(0.0f32, f32::max);
    let side = (content * target).sqrt();

    let mut best: Option<(Packing, f32)> = None;
    for ratio in [0.7f32, 1.0, 1.4, 1.9] {
        let packed = pack_skyline_in(sizes, (side * ratio).max(widest), gap, commit);
        let marked = score(packed.1, content, target);
        if best.as_ref().is_none_or(|(_, was)| marked < *was) {
            best = Some((packed, marked));
        }
    }
    best.map(|(packed, _)| packed)
        .unwrap_or((Vec::new(), (0.0, 0.0)))
}

/// Pack only the containers that are actually drawn, and answer positions for all of them.
///
/// An empty container has no box, so a packer that reasons about area would be packing nothing and
/// charging a gap for it. It gets the session's own corner instead — a frame for a card to be
/// dropped into, costing no room.
pub fn without_empties(
    sizes: &[(f32, f32)],
    pack: impl FnOnce(&[(f32, f32)]) -> Packing,
) -> Packing {
    let kept: Vec<usize> = (0..sizes.len())
        .filter(|&ix| sizes[ix].0 > 0.0 || sizes[ix].1 > 0.0)
        .collect();
    let dense: Vec<(f32, f32)> = kept.iter().map(|&ix| sizes[ix]).collect();
    let (packed, extent) = pack(&dense);

    let mut at = vec![(0.0f32, 0.0f32); sizes.len()];
    for (dense_ix, &ix) in kept.iter().enumerate() {
        at[ix] = packed[dense_ix];
    }
    (at, extent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::work::{Activity, Priority, Status};

    fn agent(session: SessionId, task: Option<TaskId>, parent: Option<AgentId>) -> WorkAgent {
        WorkAgent {
            id: AgentId::generate(),
            session,
            task,
            parent,
            name: "card".to_string(),
            summary: None,
            title: None,
            definition: None,
            activity: Activity::Writing,
            branch: "main".to_string(),
            tokens: 0.0,
            harness: "Claude Code".to_string(),
            account: String::new(),
            model: String::new(),
            context_pct: 0,
            persistent: false,
            accept_all: false,
            restorable: false,
            debug_dump: None,
            run_dir: None,
            config_dir: None,
            control: Default::default(),
            thread: Vec::new(),
        }
    }

    fn task(id: TaskId, session: SessionId) -> TaskRecord {
        TaskRecord {
            id,
            session: Some(session),
            status: Status::Backlog,
            priority: Priority::Normal,
            shape: None,
            kind: None,
            level: None,
            parent: None,
            references: Vec::new(),
            prerequisites: Vec::new(),
            attachments: Vec::new(),
            complexity: None,
            key: None,
            link: None,
            assigned_to: None,
            labels: Vec::new(),
            colour: None,
            title: "task".to_string(),
            description: String::new(),
            steps: Vec::new(),
            comments: Vec::new(),
            approve: false,
            review_of: None,
            worker: None,
            auto_fails: 0,
            mission: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    /// A spread of boxes wide, tall and square, which is what a real session looks like.
    fn spread() -> Vec<(f32, f32)> {
        vec![
            (300.0, 200.0),
            (120.0, 480.0),
            (640.0, 160.0),
            (240.0, 240.0),
            (180.0, 90.0),
            (520.0, 320.0),
            (90.0, 700.0),
        ]
    }

    fn overlaps(a: ((f32, f32), (f32, f32)), b: ((f32, f32), (f32, f32)), gap: f32) -> bool {
        let apart_x = a.0.0 + a.1.0 + gap <= b.0.0 + EPS || b.0.0 + b.1.0 + gap <= a.0.0 + EPS;
        let apart_y = a.0.1 + a.1.1 + gap <= b.0.1 + EPS || b.0.1 + b.1.1 + gap <= a.0.1 + EPS;
        !(apart_x || apart_y)
    }

    fn clear(at: &[(f32, f32)], sizes: &[(f32, f32)], gap: f32) {
        for i in 0..sizes.len() {
            for j in i + 1..sizes.len() {
                assert!(
                    !overlaps((at[i], sizes[i]), (at[j], sizes[j]), gap),
                    "box {i} at {:?} and box {j} at {:?} are closer than {gap}",
                    at[i],
                    at[j]
                );
            }
        }
    }

    #[test]
    fn a_skyline_keeps_its_boxes_apart() {
        let sizes = spread();
        let (at, extent) = pack_skyline_in(&sizes, 800.0, TASK_GAP, false);
        clear(&at, &sizes, TASK_GAP);
        for (ix, (w, h)) in sizes.iter().enumerate() {
            assert!(at[ix].0 >= -EPS && at[ix].1 >= -EPS);
            assert!(at[ix].0 + w <= extent.0 + EPS && at[ix].1 + h <= extent.1 + EPS);
        }
    }

    /// The packer must keep its boxes apart and read as a block, not a ribbon.
    #[test]
    fn packing_keeps_boxes_apart_and_stays_squarish() {
        let sizes = spread();
        let (packed, tight) = pack_best(&sizes, TASK_GAP, 1.0, false);
        clear(&packed, &sizes, TASK_GAP);
        let aspect = (tight.0 / tight.1).max(tight.1 / tight.0);
        assert!(
            aspect <= 2.5,
            "and reads as a block, not a ribbon: {aspect}"
        );
    }

    /// A unit sits under the unit that spawned it, whichever arrangement is chosen: the card
    /// outside every container is above the container it spawned into, and that container is above
    /// the one its own card spawned into.
    #[test]
    fn every_arrangement_hangs_a_unit_under_its_spawner() {
        let session = SessionId::generate();
        let first = TaskId::generate();
        let second = TaskId::generate();
        let boss = agent(session, None, None);
        let one = agent(session, Some(first), Some(boss.id));
        let two = agent(session, Some(second), Some(one.id));
        let agents = vec![boss.clone(), one.clone(), two.clone()];
        let tasks = vec![task(first, session), task(second, session)];

        for algo in Algo::ALL {
            let layout = Layout::auto(
                &agents,
                &tasks,
                algo,
                &Rings::new(),
                (CARD_WIDTH, CARD_HEIGHT),
            );
            let at = layout.at(&boss);
            assert_eq!(at.1, LAYOUT_MARGIN + RING_PAD, "{}", algo.label());
            assert!(
                layout.at(&one).1 >= at.1 + CARD_HEIGHT + SPAWN_DROP,
                "{} draws a container beside its spawner",
                algo.label()
            );
            assert!(
                layout.at(&two).1 >= layout.at(&one).1 + CARD_HEIGHT + SPAWN_DROP,
                "{} draws the second container beside the first",
                algo.label()
            );
        }
    }

    /// An empty container is drawn nowhere and still has a frame, so a card dropped into it lands
    /// somewhere sensible rather than at the canvas origin.
    #[test]
    fn an_empty_container_still_gets_a_frame() {
        let session = SessionId::generate();
        let job = TaskId::generate();
        let nobodys = TaskId::generate();
        let agents = vec![agent(session, Some(job), None)];
        let tasks = vec![task(job, session), task(nobodys, session)];

        for algo in Algo::ALL {
            let layout = Layout::auto(
                &agents,
                &tasks,
                algo,
                &Rings::new(),
                (CARD_WIDTH, CARD_HEIGHT),
            );
            let origin = layout.task_origin(nobodys);
            assert!(
                origin.0 >= LAYOUT_MARGIN && origin.1 >= LAYOUT_MARGIN,
                "{} left the empty container off the canvas",
                algo.label()
            );
        }
    }

    /// A task with no session is still placed when an agent is on it. Two of them do not pile up.
    #[test]
    fn a_task_with_no_session_goes_with_its_agent() {
        let session = SessionId::generate();
        let (one, two) = (TaskId::generate(), TaskId::generate());
        let agents = vec![
            agent(session, None, None),
            agent(session, Some(one), None),
            agent(session, Some(two), None),
        ];
        let tasks: Vec<TaskRecord> = [one, two]
            .map(|id| TaskRecord {
                session: None,
                ..task(id, session)
            })
            .into();
        for algo in Algo::ALL {
            let card = (CARD_WIDTH, CARD_HEIGHT);
            let layout = Layout::auto(&agents, &tasks, algo, &Rings::new(), card);
            for (ix, a) in agents.iter().enumerate() {
                for b in &agents[ix + 1..] {
                    let (a, b) = (layout.at(a), layout.at(b));
                    assert!(
                        (a.0 - b.0).abs() >= card.0 || (a.1 - b.1).abs() >= card.1,
                        "{} piled two cards up",
                        algo.label()
                    );
                }
            }
        }
    }

    /// A container hangs under the one holding whoever spawned its cards, and under the container
    /// of its parent task. Tasks with one parent are one mission, with or without that parent.
    #[test]
    fn units_know_their_spawner_and_their_mission() {
        let session = SessionId::generate();
        let up = TaskId::generate();
        let down = TaskId::generate();
        let lead = agent(session, Some(up), None);
        let worker = agent(session, Some(down), Some(lead.id));
        let agents = [lead.clone(), worker.clone()];
        let tasks = [task(up, session), task(down, session)];
        let found = units(&agents, &tasks);
        assert_eq!(
            found.iter().map(|unit| unit.up).collect::<Vec<_>>(),
            vec![None, Some(0)]
        );

        let mission = TaskId::generate();
        let (mut a, mut b) = (task(up, session), task(down, session));
        a.parent = Some(mission);
        b.parent = Some(mission);
        let agents = [
            agent(session, Some(up), None),
            agent(session, Some(down), None),
            agent(session, None, None),
        ];
        let found = units(&agents, &[a, b]);
        let groups = missions(&found);
        assert_eq!(groups[0], groups[1], "one mission");
        assert_ne!(groups[0], groups[2], "and the card outside it is not in it");
    }

    /// A settings file naming an arrangement this build removed still loads, on Radial.
    #[test]
    fn a_removed_arrangement_falls_back_to_radial() {
        let old: Algo = serde_json::from_str("\"columns\"").expect("loads");
        assert_eq!(old, Algo::Radial);
        let kept: Algo = serde_json::from_str("\"hex\"").expect("loads");
        assert_eq!(kept, Algo::Hex);
    }

    #[test]
    fn a_fence_grows_round_wherever_a_delegate_was_put() {
        let snug = fence((0.0, 0.0), &[sub_slot(0), sub_slot(1)]).expect("a card with delegates");
        assert_eq!(snug.0, -RING_PAD, "the fence starts a pad left of the card");
        assert!(
            snug.2 <= CARD_WIDTH + RING_PAD * 2.0 + EPS,
            "and the default row is no wider than the card: {snug:?}"
        );

        // One delegate dragged out to the right, and the fence is the box round where it landed.
        let moved = fence((0.0, 0.0), &[sub_slot(0), (600.0, 40.0)]).expect("still a fence");
        assert!(
            moved.2 > snug.2,
            "the fence widened: {moved:?} from {snug:?}"
        );
        assert_eq!(moved.0 + moved.2, 600.0 + SUB_WIDTH + RING_PAD);

        assert!(
            fence((0.0, 0.0), &[]).is_none(),
            "a card with no delegates wears none"
        );
    }

    #[test]
    fn a_row_of_cards_clears_the_fence_above_it() {
        let session = SessionId::generate();
        let job = TaskId::generate();
        let lead = agent(session, Some(job), None);
        let worker = agent(session, Some(job), Some(lead.id));
        let members = [lead.clone(), worker.clone()];

        // Rings are drawn only by Teams (`ring_drop`, `sub_slot` and friends read
        // `TEAMS_CARD_HEIGHT`, never the plain `CARD_HEIGHT`), so this is the one
        // internal test that has to pass Teams' own card size — [`ring_drop`]'s expectation is
        // measured off it.
        let card = (CARD_WIDTH, TEAMS_CARD_HEIGHT);
        let members: Vec<&WorkAgent> = members.iter().collect();
        let bare = Algo::Islands.inside_of(&members, &Rings::new(), card, VIEW_ASPECT);
        let rings: Rings = [(lead.id, 3usize)].into_iter().collect();
        let ringed = Algo::Islands.inside_of(&members, &rings, card, VIEW_ASPECT);

        let row_of = |contents: &Contents, id: AgentId| {
            contents
                .cards
                .iter()
                .find(|(card, _)| *card == id)
                .expect("placed")
                .1
                .1
        };
        assert_eq!(row_of(&bare, lead.id), 0.0);
        assert_eq!(
            row_of(&ringed, lead.id),
            RING_PAD,
            "a ringed card sits a pad inside its fence"
        );
        assert!(
            row_of(&ringed, worker.id) - row_of(&bare, worker.id) >= ring_drop(3) - EPS,
            "the row under a card with three delegates is pushed clear of its fence"
        );
        assert!(
            ringed.height > bare.height,
            "and the container grew with it"
        );
    }
}
