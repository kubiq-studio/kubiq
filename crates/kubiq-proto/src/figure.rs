//! Figures on the wire: one static picture an agent drew into its conversation.
//!
//! A figure reaches the window as `ConvUpdate::Figure`, which is an **upsert**: the first one for
//! an id places the block, and any later one replaces it in place. The record carries every
//! revision, so a window holds nothing the message did not say. A change outside the
//! conversation's own stream (the illustrator finished) is `Message::FigureChanged`.
//!
//! The model itself is [`kubiq_figure::model`], a pure leaf. No layout engine is reached from here.

pub use kubiq_figure::model::*;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::conversation::Subagent;

/// How long the host waits for a window to draw a figure it cannot draw itself.
pub const FIGURE_RENDER_TIMEOUT_SECS: u64 = 15;

/// The longest side of a preview picture, in pixels.
pub const PREVIEW_MAX_DIMENSION: u32 = 1200;

/// One figure, `fig_` and a ULID. A revision keeps the id of the figure it revises.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FigureId(String);

impl FigureId {
    pub const PREFIX: &'static str = "fig_";

    pub fn generate() -> Self {
        Self(format!("{}{}", Self::PREFIX, crate::ids::mint()))
    }

    /// Reads an id. The strict form is what makes it safe as a file name.
    pub fn parse(text: &str) -> Option<Self> {
        let ulid = text.strip_prefix(Self::PREFIX)?;
        // `Ulid` reads lower case and the ambiguous letters too. Only the canonical form is an id.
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

impl std::fmt::Display for FigureId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a figure has got to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FigureState {
    /// A background agent draws it. The card is a placeholder.
    Drawing,
    #[default]
    Ready,
    /// The background agent failed. The card offers *Retry*.
    Failed { reason: String },
}

/// One figure, whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FigureRecord {
    pub id: FigureId,
    pub title: String,
    #[serde(default)]
    pub state: FigureState,
    /// Oldest first. Empty while the first one is being drawn.
    #[serde(default)]
    pub revisions: Vec<Drawn>,
    /// The brief, where a background agent draws the figure.
    #[serde(default)]
    pub brief: Option<String>,
    /// The model of the background agent, where the harness named one.
    #[serde(default)]
    pub model: Option<String>,
}

impl FigureRecord {
    /// The revision a card shows.
    pub fn latest(&self) -> Option<&Drawn> {
        self.revisions.last()
    }
}

/// A figure at its place in a transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FigureBlock {
    pub figure: FigureRecord,
    /// The tool call whose result named it. `None` is a figure no result claimed, placed at the
    /// end of the turn.
    #[serde(default)]
    pub tool_call: Option<String>,
    /// Which spawned subagent drew it.
    #[serde(default)]
    pub subagent: Option<Subagent>,
}

/// What the host asks a window to do with a figure only the interface can draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FigureRenderAsk {
    pub title: String,
    pub drawn: Drawn,
    /// Return the picture too, for the model to look at.
    pub picture: bool,
}

/// What the window found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FigureRendered {
    pub width: f64,
    pub height: f64,
    pub findings: Vec<String>,
    /// A PNG, base64. Present where the ask wanted a picture.
    #[serde(default)]
    pub png_base64: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_found_in_a_sentence_and_a_look_alike_is_not() {
        let id = FigureId::generate();
        let text = format!("figure {id} drawn, 4 nodes. Again {id}. fig_nope fig_");
        assert_eq!(FigureId::find_all(&text), vec![id]);
    }

    #[test]
    fn an_id_never_carries_a_path() {
        assert_eq!(FigureId::parse("fig_../../../../etc/passwd000"), None);
        assert_eq!(FigureId::parse("01JBTESTAGENTIDULID0000000"), None);
    }
}
