//! The canvas document: what a script sends, what the interface draws, and the operations between.
//!
//! Pure data. A coordinate is in canvas units at 100% zoom. A colour is a **token name**, never a
//! value: the interface maps it onto the theme, so a script cannot put a literal colour on screen.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A theme colour by name. An unknown name draws as `Default`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    Accent,
    Success,
    Warning,
    Danger,
    Info,
    Muted,
    #[serde(rename = "chart-1")]
    Chart1,
    #[serde(rename = "chart-2")]
    Chart2,
    #[serde(rename = "chart-3")]
    Chart3,
    #[serde(rename = "chart-4")]
    Chart4,
    /// Last, because `serde(other)` must be on the last variant.
    #[default]
    #[serde(other)]
    Default,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    /// The house card: a square block with a coloured left edge, as on the Teams board.
    #[default]
    Card,
    Rect,
    Round,
    Ellipse,
    Diamond,
    Hexagon,
    Cylinder,
    Note,
    /// Text only, with no outline.
    Text,
}

/// One small labelled mark on a card.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Badge {
    pub text: String,
    pub tone: Tone,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub shape: Shape,
    pub tone: Tone,
    /// Fill with the soft form of `tone`.
    pub filled: bool,
    pub title: String,
    pub subtitle: String,
    /// Plain text under the title.
    pub text: String,
    /// An icon name of the A2UI `Icon` set.
    pub icon: Option<String>,
    pub badges: Vec<Badge>,
    /// `0..=1`. Draws a bar on the bottom edge.
    pub progress: Option<f32>,
    /// A dot before the title that pulses while `busy`.
    pub status: Option<Tone>,
    pub busy: bool,
    /// The group that holds this node.
    pub group: Option<String>,
    /// The node that this one goes with: a drag of that node moves this one too.
    pub follow: Option<String>,
    /// The id of a surface drawn inside this node: A2UI, HTML or another canvas.
    pub surface: Option<String>,
    pub locked: bool,
    pub resizable: bool,
    /// The script's own data. Comes back with every event of this node.
    pub data: Value,
}

impl Default for Node {
    fn default() -> Self {
        Node {
            id: String::new(),
            x: 0.,
            y: 0.,
            w: 200.,
            h: 72.,
            shape: Shape::Card,
            tone: Tone::Default,
            filled: false,
            title: String::new(),
            subtitle: String::new(),
            text: String::new(),
            icon: None,
            badges: Vec::new(),
            progress: None,
            status: None,
            busy: false,
            group: None,
            follow: None,
            surface: None,
            locked: false,
            resizable: false,
            data: Value::Null,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Route {
    #[default]
    Curve,
    Straight,
    Elbow,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Dash {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Arrow {
    None,
    #[default]
    End,
    Both,
}

/// Which side of a node an edge meets. `Auto` picks the side that faces the other end.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Side {
    #[default]
    Auto,
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Edge {
    pub id: String,
    /// A node id or a group id.
    pub from: String,
    pub to: String,
    pub from_side: Side,
    pub to_side: Side,
    pub label: String,
    pub tone: Tone,
    pub route: Route,
    pub dash: Dash,
    pub arrow: Arrow,
    /// Marks that travel along the line, for traffic.
    pub animated: bool,
    pub width: Option<f32>,
}

/// How a group places the nodes it holds.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum GroupLayout {
    /// Nodes keep their own positions. The group is the box around them.
    #[default]
    Free,
    /// Stacked top to bottom in node order: a board's lane.
    Column,
    Row,
    /// `columns` across.
    Grid,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub tone: Tone,
    pub icon: Option<String>,
    pub badges: Vec<Badge>,
    /// Used by every layout but `Free`, and by a `Free` group with no nodes.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub layout: GroupLayout,
    pub columns: u32,
    pub gap: f32,
    pub pad: f32,
    /// A solid lane instead of a dashed fence.
    pub solid: bool,
    /// A node may be dropped into this group.
    pub accepts: bool,
    pub locked: bool,
    /// The group that holds this group.
    pub group: Option<String>,
    pub data: Value,
}

impl Default for Group {
    fn default() -> Self {
        Group {
            id: String::new(),
            title: String::new(),
            subtitle: String::new(),
            tone: Tone::Default,
            icon: None,
            badges: Vec::new(),
            x: 0.,
            y: 0.,
            w: 240.,
            h: 160.,
            layout: GroupLayout::Free,
            columns: 2,
            gap: 10.,
            pad: 14.,
            solid: false,
            accepts: true,
            locked: false,
            group: None,
            data: Value::Null,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Default for View {
    fn default() -> Self {
        View {
            x: 0.,
            y: 0.,
            zoom: 1.,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub grid: bool,
    /// Dropped positions round to this many units. `0` is off.
    pub snap: f32,
    /// Nothing moves and nothing connects. Selection and pan still work.
    pub readonly: bool,
    /// Hovering a node shows ports, and a drag from a port draws an edge.
    pub connect: bool,
    /// The user cannot pan and cannot zoom. The last fit holds when the size or the content changes.
    pub locked: bool,
    pub minimap: bool,
    /// The zoom and fit buttons.
    pub controls: bool,
    /// Fit the content to the frame when the canvas is first drawn.
    pub fit: bool,
    /// Under this zoom a node shows its title and not its surface.
    pub surface_from: f32,
    /// Under this zoom a node is a mark, because its text would be too small to read.
    pub detail_from: f32,
}

/// Where a fit puts the content when the frame has room to spare.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum FitAlign {
    #[default]
    Centre,
    Top,
    Left,
    TopLeft,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            grid: true,
            snap: 0.,
            readonly: false,
            connect: false,
            locked: false,
            minimap: false,
            controls: true,
            fit: true,
            surface_from: 0.55,
            detail_from: 0.42,
        }
    }
}

/// A whole canvas. Order in `nodes` is the drawing order and the order inside a laid-out group.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Doc {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub groups: Vec<Group>,
    pub options: Options,
    pub view: Option<View>,
}

/// One change a script makes. An upsert carries the whole record; the SDK merges partials first.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    Reset {
        doc: Doc,
    },
    Node {
        node: Node,
    },
    Edge {
        edge: Edge,
    },
    Group {
        group: Group,
    },
    /// Removes a node, an edge or a group by id. The edges of a removed node go too.
    Remove {
        ids: Vec<String>,
    },
    /// The drawing order of nodes, by id. Ids that are left out keep their order after these.
    Order {
        ids: Vec<String>,
    },
    Options {
        options: Options,
    },
    View {
        view: View,
    },
    /// Fit the named items, or everything.
    Fit {
        ids: Vec<String>,
        #[serde(default)]
        align: FitAlign,
    },
    Select {
        ids: Vec<String>,
    },
}

/// A node that the user moved. `index` is the place inside a laid-out group.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Moved {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub group: Option<String>,
    pub index: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MovedGroup {
    pub id: String,
    pub x: f32,
    pub y: f32,
}

/// What the user did. Every id is the script's own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CanvasEvent {
    /// Sent once for a gesture, on drop, with everything that moved.
    Move {
        #[serde(default)]
        nodes: Vec<Moved>,
        #[serde(default)]
        groups: Vec<MovedGroup>,
    },
    Resize {
        id: String,
        w: f32,
        h: f32,
    },
    Select {
        ids: Vec<String>,
    },
    Open {
        id: String,
    },
    /// A drag from a port of `from` ended on `to`.
    Connect {
        from: String,
        to: String,
        #[serde(rename = "fromSide")]
        from_side: Side,
        #[serde(rename = "toSide")]
        to_side: Side,
    },
    /// Delete or Backspace with a selection. The script decides; nothing is removed by itself.
    Delete {
        ids: Vec<String>,
    },
    /// A click or a double click on empty ground, in canvas units.
    Ground {
        x: f32,
        y: f32,
        double: bool,
    },
    /// The part of the board in view changed. `x`, `y`, `w` and `h` are in canvas units.
    View {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        zoom: f32,
        /// The canvas itself has another size.
        #[serde(default)]
        resized: bool,
        /// A `View` or a `Fit` of the script did it, so its handlers do not hear of it.
        #[serde(default)]
        own: bool,
    },
    /// A key with the canvas in focus, as `mod+z`, `mod+shift+z`, `a`.
    Key {
        key: String,
    },
}
