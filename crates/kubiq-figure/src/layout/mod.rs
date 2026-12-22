//! The layout engine seam: what an engine takes, what it gives back, and the registry.
//!
//! An engine is a library behind one trait. [`Measured`] holds boxes with sizes, groups and edges.
//! [`Placed`] holds positions, frames and routes. No type of an engine library appears in either
//! one. The host seeds the registry with [`Registry::with_defaults`], and an edition or a Cargo
//! feature adds an engine with [`Registry::register`].

use std::sync::Arc;
use std::time::Duration;

use kubiq_archify::scene::Bounds;

use crate::limit::{Stopped, within};

mod channels;
mod dagre;
#[cfg(feature = "elk")]
mod elk;

pub use dagre::Dagre;
#[cfg(feature = "elk")]
pub use elk::Elk;

/// How long one layout may take.
pub const LAYOUT_TIMEOUT: Duration = Duration::from_secs(2);

/// A point of a route, `[x, y]`.
pub type Pt = [f64; 2];

/// Where the edges of a graph run to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Right,
    Down,
    Left,
    Up,
}

impl Direction {
    pub const ALL: [Direction; 4] = [Self::Right, Self::Down, Self::Left, Self::Up];

    pub fn id(self) -> &'static str {
        match self {
            Direction::Right => "right",
            Direction::Down => "down",
            Direction::Left => "left",
            Direction::Up => "up",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.id() == id)
    }

    /// The edges run along the x axis.
    pub fn is_horizontal(self) -> bool {
        matches!(self, Direction::Right | Direction::Left)
    }
}

/// The arrangement a source asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Layered,
    Tree,
    Radial,
}

impl Shape {
    pub const ALL: [Shape; 3] = [Self::Layered, Self::Tree, Self::Radial];

    pub fn id(self) -> &'static str {
        match self {
            Shape::Layered => "layered",
            Shape::Tree => "tree",
            Shape::Radial => "radial",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.id() == id)
    }
}

/// What a request needs, for the choice of an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wants {
    pub shape: Shape,
    pub direction: Direction,
    pub nodes: usize,
    pub edges: usize,
    /// The graph has groups.
    pub groups: bool,
}

/// One end of an edge, as an index into [`Measured::nodes`] or [`Measured::groups`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum End {
    Node(usize),
    /// The route stops at the frame of the group.
    Group(usize),
}

/// A box to place.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasuredNode {
    pub id: String,
    pub width: f64,
    pub height: f64,
    pub group: Option<usize>,
}

/// A frame around nodes and other groups. A group always holds at least one node, directly or
/// through a child, and the parents never form a cycle.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasuredGroup {
    pub id: String,
    /// The size of the title, which sits inside the frame at its top left.
    pub title: [f64; 2],
    pub parent: Option<usize>,
}

/// An edge to route. An edge from a node to itself is valid. An edge between a group and its own
/// content is not, and the caller refuses it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasuredEdge {
    pub from: End,
    pub to: End,
    /// The size of the label plate.
    pub label: Option<[f64; 2]>,
}

/// A checked graph with measured text: the input of an engine.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    pub direction: Direction,
    pub shape: Shape,
    pub nodes: Vec<MeasuredNode>,
    pub groups: Vec<MeasuredGroup>,
    pub edges: Vec<MeasuredEdge>,
}

/// The route of one edge, from its source to its target.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlacedEdge {
    pub points: Vec<Pt>,
    /// The centre of the label plate, where the edge has a label.
    pub label: Option<Pt>,
}

/// The output of an engine. Each list has the order of its input list. The origin is free,
/// because the caller moves the picture to its margin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    pub nodes: Vec<Bounds>,
    pub groups: Vec<Bounds>,
    pub edges: Vec<PlacedEdge>,
}

/// One layout library.
pub trait LayoutEngine: Send + Sync {
    /// The stable id, such as `dagre`. A second engine with the same id replaces the first.
    fn id(&self) -> &'static str;

    /// Whether the engine can do this request.
    fn supports(&self, wants: &Wants) -> bool;

    fn layout(&self, graph: &Measured) -> Result<Placed, String>;
}

/// The layout engines of this host, in order of preference.
#[derive(Clone, Default)]
pub struct Registry {
    engines: Vec<Arc<dyn LayoutEngine>>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// The engines of the base: `dagre`, and `elk` with the Cargo feature of that name.
    pub fn with_defaults() -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(Dagre));
        #[cfg(feature = "elk")]
        registry.register(Arc::new(Elk));
        registry
    }

    /// Add an engine. An engine with the same id gives up its place to the new one.
    pub fn register(&mut self, engine: Arc<dyn LayoutEngine>) {
        match self.engines.iter_mut().find(|it| it.id() == engine.id()) {
            Some(held) => *held = engine,
            None => self.engines.push(engine),
        }
    }

    /// Take one engine away. The answer says whether it was there.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.engines.len();
        self.engines.retain(|held| held.id() != id);
        before != self.engines.len()
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn LayoutEngine>> {
        self.engines.iter().find(|held| held.id() == id)
    }

    pub fn all(&self) -> &[Arc<dyn LayoutEngine>] {
        &self.engines
    }

    /// The engines that support the request, in the order to try them. The preferred one is first.
    pub fn choose(&self, wants: &Wants, preferred: Option<&str>) -> Vec<&Arc<dyn LayoutEngine>> {
        let able = self.engines.iter().filter(|it| it.supports(wants));
        let mut able: Vec<_> = able.collect();
        able.sort_by_key(|it| Some(it.id()) != preferred);
        able
    }

    /// The shapes that an engine here can place.
    pub fn shapes(&self) -> Vec<Shape> {
        let able = |shape: &Shape| {
            let wants = Wants {
                shape: *shape,
                direction: Direction::default(),
                nodes: 2,
                edges: 1,
                groups: false,
            };
            self.engines.iter().any(|engine| engine.supports(&wants))
        };
        Shape::ALL.into_iter().filter(able).collect()
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.engines.iter().map(|it| it.id()))
            .finish()
    }
}

/// Run one engine on a thread of its own, with a time limit. A panic becomes an error. An engine
/// that does not stop keeps its thread, but the caller goes on.
pub fn run(
    engine: &Arc<dyn LayoutEngine>,
    graph: &Arc<Measured>,
    limit: Duration,
) -> Result<Placed, String> {
    let id = engine.id();
    let (worker, input) = (engine.clone(), graph.clone());
    let placed = match within(id, limit, move || worker.layout(&input)) {
        Ok(done) => done.map_err(|error| format!("the layout engine {id} failed: {error}"))?,
        Err(Stopped::Late) => {
            return Err(format!(
                "the layout took more than {} seconds: draw fewer nodes or fewer edges",
                LAYOUT_TIMEOUT.as_secs()
            ));
        }
        Err(Stopped::Panicked) => {
            return Err(format!("the layout engine {id} stopped on this graph"));
        }
        Err(Stopped::NotStarted(error)) => {
            return Err(format!("the layout engine {id} did not start: {error}"));
        }
    };
    if fits(graph, &placed) {
        Ok(placed)
    } else {
        Err(format!("the layout engine {id} gave an incomplete layout"))
    }
}

/// Every input has a finite output.
fn fits(graph: &Measured, placed: &Placed) -> bool {
    let finite = |b: &Bounds| [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite());
    placed.nodes.len() == graph.nodes.len()
        && placed.groups.len() == graph.groups.len()
        && placed.edges.len() == graph.edges.len()
        && placed.nodes.iter().chain(&placed.groups).all(finite)
        && placed.edges.iter().zip(&graph.edges).all(|(edge, asked)| {
            edge.points.len() >= 2
                && edge.label.is_some() == asked.label.is_some()
                && edge
                    .points
                    .iter()
                    .chain(&edge.label)
                    .all(|p| p[0].is_finite() && p[1].is_finite())
        })
}
