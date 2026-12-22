//! What a drawn figure is, on the wire and on disk.

use std::collections::BTreeMap;

use kubiq_archify::scene::Scene;
use serde::{Deserialize, Serialize};

/// The largest source a figure takes, in bytes.
pub const SOURCE_MAX: usize = 64 * 1024;

/// The most figures one conversation holds.
pub const FIGURES_MAX: usize = 200;

/// The width of the chat card a figure is laid out for, in scene units.
pub const CHAT_WIDTH: f64 = 720.0;

/// The most height a card gives its picture. The card fades the rest.
pub const CARD_MAX_HEIGHT: f64 = 420.0;

/// The most height of an `html` figure: ten cards. The page itself can ask for millions of pixels.
pub const HTML_MAX_HEIGHT: f64 = 10.0 * CARD_MAX_HEIGHT;

/// How a figure's source is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Graph,
    Chart,
    Mermaid,
    Svg,
    Blocks,
    Archify,
    Excalidraw,
    Drawio,
    Html,
}

impl Format {
    pub const ALL: &'static [Format] = &[
        Format::Graph,
        Format::Chart,
        Format::Mermaid,
        Format::Blocks,
        Format::Svg,
        Format::Archify,
        Format::Excalidraw,
        Format::Drawio,
        Format::Html,
    ];

    /// The word the tool takes.
    pub fn id(self) -> &'static str {
        match self {
            Format::Graph => "graph",
            Format::Chart => "chart",
            Format::Mermaid => "mermaid",
            Format::Svg => "svg",
            Format::Blocks => "blocks",
            Format::Archify => "archify",
            Format::Excalidraw => "excalidraw",
            Format::Drawio => "drawio",
            Format::Html => "html",
        }
    }

    pub fn parse(id: &str) -> Option<Format> {
        Format::ALL.iter().copied().find(|it| it.id() == id)
    }

    /// The host draws it to a [`Scene`]. Any other format is drawn by the interface.
    pub fn is_scene(self) -> bool {
        matches!(self, Format::Graph | Format::Chart | Format::Archify)
    }

    /// Only the interface can say whether the source is right and how large the picture is. The
    /// host reads any other format itself.
    pub fn needs_window(self) -> bool {
        matches!(self, Format::Mermaid | Format::Svg | Format::Html)
    }

    /// The file extension that *Save to project* gives the source.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Graph => "graph.json",
            Format::Chart => "chart.json",
            Format::Mermaid => "mmd",
            Format::Svg => "svg",
            Format::Blocks => "a2ui.json",
            Format::Archify => "archify",
            Format::Excalidraw => "excalidraw",
            Format::Drawio => "drawio",
            Format::Html => "html",
        }
    }
}

/// What a mark says about a node or an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    New,
    Changed,
    Problem,
}

/// What a node carries beyond its picture. Keyed by node id in [`Drawn::nodes`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeMeta {
    pub label: String,
    /// A file or a folder, relative to the project. The host checked that it is inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
}

/// One step of the playback the dialog offers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// The `Scene` group ids to light (`node-ui`, `edge-0`). The rest is dimmed.
    pub groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

/// One drawn revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drawn {
    pub format: Format,
    /// The source as the agent wrote it.
    pub source: String,
    /// The picture, for a format where [`Format::is_scene`] holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Scene>,
    /// The natural size. The interface reports it for a format it draws. Zero is unknown.
    pub width: f64,
    pub height: f64,
    /// The layout engine that placed it, where one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nodes: BTreeMap<String, NodeMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// How many nodes and edges, or series and points.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub counts: String,
    /// Geometry defects, in words: `edge ui -> host crosses "Bus"`. These hold a figure back once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
    /// Remarks that never hold a figure back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Drawn {
    /// A revision the interface draws from the source.
    pub fn source_only(format: Format, source: String) -> Self {
        Self {
            format,
            source,
            scene: None,
            width: 0.0,
            height: 0.0,
            engine: None,
            nodes: BTreeMap::new(),
            steps: Vec::new(),
            counts: String::new(),
            findings: Vec::new(),
            notes: Vec::new(),
        }
    }
}
