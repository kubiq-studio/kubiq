//! Figures on the wire: one static picture an agent drew into its conversation.
//!
//! A figure reaches the window as `ConvUpdate::Figure`, which is an **upsert**: the first one for
//! an id places the block, and any later one replaces it in place. The record carries every
//! revision, so a window holds nothing the message did not say. A change outside the
//! conversation's own stream (the illustrator finished) is `Message::FigureChanged`.
//!
//! The model itself is [`kubiq_figure::model`], a pure leaf. No layout engine is reached from here.

pub use kubiq_figure::model::*;
/// The check of an `html` figure and the time limit, which both halves need.
pub use kubiq_figure::{html, limit};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::conversation::Subagent;

/// How long the host waits for a window to draw a figure it cannot draw itself.
pub const FIGURE_RENDER_TIMEOUT_SECS: u64 = 15;

/// The longest side of a preview picture, in pixels.
pub const PREVIEW_MAX_DIMENSION: u32 = 1200;

/// One figure, `fig_` and a ULID. A revision keeps the id of the figure it revises.
///
/// Reading one from the wire or from a file takes the same strict form as [`FigureId::parse`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct FigureId(String);

impl TryFrom<String> for FigureId {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        // The error does not repeat the text, which came from outside.
        Self::parse(&text).ok_or("this is not a figure id")
    }
}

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
    /// How many older revisions the host dropped. An index in `revisions` moves when the host drops
    /// one, so name a revision by its number ([`FigureRecord::number`]), which never changes.
    #[serde(default)]
    pub dropped: u64,
    /// The brief, where a background agent draws the figure.
    #[serde(default)]
    pub brief: Option<String>,
    /// The model of the background agent, where the harness named one.
    #[serde(default)]
    pub model: Option<String>,
    /// How many times the host saved this figure. Two threads of the host can send the same figure,
    /// so an older record can arrive last. A window ignores a record that [`Self::is_older`].
    #[serde(default)]
    pub saves: u64,
}

impl FigureRecord {
    /// Whether the host saved `held` after this record.
    pub fn is_older(&self, held: &Self) -> bool {
        self.saves < held.saves
    }

    /// The revision a card shows.
    pub fn latest(&self) -> Option<&Drawn> {
        self.revisions.last()
    }

    /// The number of the revision at `index`, from 1. It stays the same for the life of the figure.
    pub fn number(&self, index: usize) -> u64 {
        self.dropped.saturating_add(index as u64 + 1)
    }

    /// Where the revision `number` is in `revisions`. `None` when the host dropped it, or when it
    /// is not there yet.
    pub fn index_of(&self, number: u64) -> Option<usize> {
        let index = number.checked_sub(self.dropped.saturating_add(1))?;
        usize::try_from(index)
            .ok()
            .filter(|index| *index < self.revisions.len())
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

    #[test]
    fn an_id_that_arrives_is_read_as_strictly() {
        let id = FigureId::generate();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{id}\""));
        assert_eq!(serde_json::from_str::<FigureId>(&json).unwrap(), id);
        let packed = rmp_serde::to_vec_named(&id).unwrap();
        assert_eq!(rmp_serde::from_slice::<FigureId>(&packed).unwrap(), id);
        for bad in ["fig_../../../../etc/passwd000", "", "fig_"] {
            let error = serde_json::from_value::<FigureId>(bad.into()).unwrap_err();
            assert!(!error.to_string().contains("passwd"), "{error}");
        }
    }

    #[test]
    fn a_revision_keeps_its_number_when_an_older_one_goes() {
        let drawn = |source: &str| Drawn::source_only(Format::Svg, source.to_string());
        // A record from before the field has dropped nothing.
        let mut record: FigureRecord = serde_json::from_value(serde_json::json!({
            "id": FigureId::generate(), "title": "T",
        }))
        .unwrap();
        assert_eq!((record.dropped, record.saves), (0, 0));
        record.revisions = vec![drawn("a"), drawn("b"), drawn("c")];
        let number = record.number(1);
        assert_eq!(number, 2);

        record.revisions.remove(0);
        record.dropped += 1;
        let at = record.index_of(number).unwrap();
        assert_eq!(record.revisions[at].source, "b");
        assert_eq!(record.index_of(1), None, "the host dropped it");
        assert_eq!(record.index_of(4), None, "it is not there yet");
        assert_eq!(record.index_of(0), None);
    }
}
