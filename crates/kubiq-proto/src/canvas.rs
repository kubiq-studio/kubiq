//! Canvases on the wire: one live page beside a conversation, which a background agent keeps.
//!
//! The host owns the canvas: its files, its data, its revisions and its comments. A window shows the
//! card ([`CanvasRecord`], an upsert in the transcript through `ConvUpdate::Canvas`) and, while its
//! tab is open, the document ([`CanvasDoc`]).
//!
//! **The page is untrusted code.** It runs in a sandboxed frame with no network (`D295`). What comes
//! out of it is data: an event of the page never approves anything and never starts a turn of the
//! main agent.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// The most canvases one conversation has.
pub const CANVASES_MAX: usize = 3;
/// The most files one canvas has.
pub const FILES_MAX: usize = 20;
/// The most bytes in all files of one canvas.
pub const FILES_BYTES_MAX: usize = 1024 * 1024;
/// The most bytes of data one canvas has, as JSON.
pub const DATA_BYTES_MAX: usize = 1024 * 1024;
/// The most bytes in one message to the canvas agent: a prompt, a comment, or `send`.
pub const TEXT_BYTES_MAX: usize = 16 * 1024;
/// The most bytes of one event that the page emits, as JSON.
pub const EVENT_BYTES_MAX: usize = 8 * 1024;
/// The most bytes of one picture that the page makes of itself.
pub const SNAPSHOT_BYTES_MAX: usize = 4 * 1024 * 1024;
/// The most revisions the host keeps.
pub const REVISIONS_MAX: usize = 50;
/// The most comments one canvas has.
pub const COMMENTS_MAX: usize = 200;
/// How long the host waits for a window to look at a page.
pub const LOOK_TIMEOUT_SECS: u64 = 15;
/// The file that the stage opens. Each canvas has one.
pub const ENTRY_FILE: &str = "index.html";

/// One canvas, `can_` and a ULID. The strict form makes it safe as a file name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct CanvasId(String);

impl TryFrom<String> for CanvasId {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        // The error does not repeat the text, which came from outside.
        Self::parse(&text).ok_or("this is not a canvas id")
    }
}

impl CanvasId {
    pub const PREFIX: &'static str = "can_";

    pub fn generate() -> Self {
        Self(format!("{}{}", Self::PREFIX, crate::ids::mint()))
    }

    /// Reads an id. Only the canonical form is one.
    pub fn parse(text: &str) -> Option<Self> {
        let ulid = text.strip_prefix(Self::PREFIX)?;
        let read: Ulid = ulid.parse().ok()?;
        (read.to_string() == ulid).then(|| Self(text.to_string()))
    }

    /// Every id a text names, in order and without repeats.
    pub fn find_all(text: &str) -> Vec<Self> {
        let mut found: Vec<Self> = Vec::new();
        for (at, _) in text.match_indices(Self::PREFIX) {
            let end = at + Self::PREFIX.len() + 26;
            if let Some(id) = text.get(at..end).and_then(Self::parse)
                && !found.contains(&id)
            {
                found.push(id);
            }
        }
        found
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CanvasId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The libraries a page can ask for. A pack is one hash-verified web bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pack {
    /// D3, anime.js and Rough.js. Always present.
    Core,
    /// mermaid.js, Cytoscape.js and elk.js.
    Diagrams,
    /// ECharts.
    Charts,
    /// Three.js.
    #[serde(rename = "3d")]
    ThreeD,
}

impl Pack {
    pub const ALL: &'static [Self] = &[Self::Core, Self::Diagrams, Self::Charts, Self::ThreeD];

    /// The name an agent writes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Diagrams => "diagrams",
            Self::Charts => "charts",
            Self::ThreeD => "3d",
        }
    }

    /// The `app` of the pack's bundle in `Message::EnsureWebBundle`.
    pub fn app(self) -> &'static str {
        match self {
            Self::Core => "canvas-core",
            Self::Diagrams => "canvas-diagrams",
            Self::Charts => "canvas-charts",
            Self::ThreeD => "canvas-3d",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|pack| pack.name() == name)
    }
}

/// What the canvas agent does now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanvasState {
    /// The agent works, or a message waits for it.
    Working,
    #[default]
    Idle,
    /// The last turn failed. The last good revision stays, and a new message tries again.
    Failed { reason: String },
    /// The main agent or the user closed it. The page stays readable.
    Closed,
}

/// One revision, without its files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionInfo {
    /// From 1. It never changes, also when the host drops older ones.
    pub number: u64,
    /// Milliseconds since the Unix epoch.
    pub at: i64,
    /// What changed, in a few words.
    #[serde(default)]
    pub note: String,
}

/// One canvas, without its document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasRecord {
    pub id: CanvasId,
    pub title: String,
    #[serde(default)]
    pub state: CanvasState,
    /// The last status line, from the canvas agent.
    #[serde(default)]
    pub status: String,
    /// Oldest first. Empty until the agent writes the page.
    #[serde(default)]
    pub revisions: Vec<RevisionInfo>,
    /// The revision that the canvas shows. The user can go back to an older one.
    #[serde(default)]
    pub current: u64,
    /// The packs the current revision declares. [`Pack::Core`] is implied.
    #[serde(default)]
    pub packs: Vec<Pack>,
    /// How many messages wait for the agent.
    #[serde(default)]
    pub waiting: u32,
    #[serde(default)]
    pub model: Option<String>,
    /// How many times the host saved this record. A window ignores one that [`Self::is_older`].
    #[serde(default)]
    pub saves: u64,
}

impl CanvasRecord {
    /// Whether the host saved `held` after this record.
    pub fn is_older(&self, held: &Self) -> bool {
        self.saves < held.saves
    }
}

/// What the stage shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CanvasDoc {
    pub revision: u64,
    /// By relative path. [`ENTRY_FILE`] is always one.
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub data: serde_json::Value,
    #[serde(default)]
    pub packs: Vec<Pack>,
}

/// Where a comment is. The page can forge every field, so each one is only text to show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    /// The `data-id` of the element.
    #[serde(default)]
    pub data_id: Option<String>,
    /// The CSS path, where the element has no `data-id`.
    #[serde(default)]
    pub path: Option<String>,
    /// The first 200 characters of the element.
    #[serde(default)]
    pub text: String,
    /// The position in the element, from 0 to 1.
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub revision: u64,
}

/// One entry of a comment's thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentEntry {
    pub from_agent: bool,
    pub text: String,
    pub at: i64,
}

/// A comment that the user pinned to an element.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasComment {
    /// From 1, in one canvas. The pin shows it.
    pub number: u64,
    pub anchor: Anchor,
    pub thread: Vec<CommentEntry>,
    #[serde(default)]
    pub resolved: bool,
}

/// A picture that the page made of itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Snapshot {
    Svg(String),
    /// Base64, without the `data:` prefix.
    Png(String),
}

/// What a look at the page found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Looked {
    /// The revision that was on screen.
    pub revision: u64,
    /// `None` for a page of plain HTML, which cannot draw itself.
    #[serde(default)]
    pub snapshot: Option<Snapshot>,
    /// The script errors and the console errors, oldest first.
    #[serde(default)]
    pub errors: Vec<String>,
    /// What the checks of the page found: overlap, clipped text, low contrast.
    #[serde(default)]
    pub findings: Vec<String>,
}

/// A window asks this of a canvas. Only the window that drives the conversation can.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CanvasRequest {
    /// Send the document and the comments, and each change until [`Self::Leave`].
    Watch,
    Leave,
    /// The prompt line under the canvas.
    Prompt { text: String },
    Comment { anchor: Anchor, text: String },
    /// The user answers in the thread of a comment.
    ReplyComment { number: u64, text: String },
    ResolveComment { number: u64, resolved: bool },
    /// The page emitted an event. It is data for the canvas agent, for its next turn.
    PageEvent {
        revision: u64,
        name: String,
        value: serde_json::Value,
    },
    /// Show this revision from now on.
    ShowRevision { number: u64 },
    /// Run the agent again after a failure.
    Retry,
    /// Stop the turn that runs.
    Stop,
    Close,
    /// Make a figure of this picture, in the conversation.
    Pin { snapshot: Snapshot },
    /// Write the files and one stand-alone HTML file into the project.
    Save,
    /// The answer to [`CanvasEvent::Look`].
    Looked {
        look: u64,
        result: Result<Box<Looked>, String>,
    },
}

/// The host says this about a canvas, to the windows that watch it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CanvasEvent {
    /// The card changed. This one goes to the owner of the conversation also when it does not watch.
    Changed(Box<CanvasRecord>),
    /// The document: after [`CanvasRequest::Watch`], and at each new revision.
    Doc(Box<CanvasDoc>),
    /// New values without a change of code.
    Data { revision: u64, data: serde_json::Value },
    /// All comments, after each change of one.
    Comments(Vec<CanvasComment>),
    /// Look at the page and answer with [`CanvasRequest::Looked`] in [`LOOK_TIMEOUT_SECS`].
    Look { look: u64 },
    /// `Save` wrote this folder, relative to the project.
    Saved { path: String },
    /// A request did not work. The window shows the text.
    Refused { reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_canonical_form_is_an_id() {
        let id = CanvasId::generate();
        assert_eq!(CanvasId::parse(id.as_str()), Some(id.clone()));
        for wrong in ["", "can_", "can_../../etc", &id.as_str().to_lowercase()] {
            assert_eq!(CanvasId::parse(wrong), None, "{wrong}");
            assert!(serde_json::from_value::<CanvasId>(wrong.into()).is_err());
        }
        assert_eq!(CanvasId::find_all(&format!("can_no, {id}. {id}")), vec![id]);
    }

    #[test]
    fn a_pack_has_one_name_everywhere() {
        for pack in Pack::ALL {
            assert_eq!(Pack::from_name(pack.name()), Some(*pack));
            assert_eq!(serde_json::to_value(pack).unwrap(), pack.name());
        }
    }
}
