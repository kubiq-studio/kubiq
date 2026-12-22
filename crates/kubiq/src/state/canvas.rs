//! What this window holds of an agent's canvases: one [`Tab`] for each canvas that is open.
//!
//! The record of a canvas is not here. It is the card in the transcript
//! ([`super::conversation::ConvBlock::Canvas`]), and the tab reads it there. A fork has canvases
//! with the same ids as its origin, so a tab is known by the agent and the canvas together.
//!
//! **What the page says is untrusted.** The functions at the end cut each field of a frame to the
//! limits of [`kubiq_proto::canvas`] before it goes to the host.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::{Entity, Subscription};
use gpui_component::input::InputState;
use kubiq_proto::canvas::{
    Anchor, CanvasComment, CanvasDoc, CanvasId, CanvasRecord, EVENT_BYTES_MAX, Looked, Pack,
    SNAPSHOT_BYTES_MAX, Snapshot, TEXT_BYTES_MAX,
};
use kubiq_proto::work::AgentId;

use super::settings::Status;
use crate::app::HostRef;
use crate::ext::ids::CANVAS_PANEL;
use crate::web_export::bridge::CanvasPalette;

/// The most characters of an element's text in an anchor.
const ANCHOR_TEXT_MAX: usize = 200;
/// The most characters of an element's name or path in an anchor, and of an event's name.
const NAME_MAX: usize = 500;
/// The most lines of errors, and of findings, in one answer to a look.
const LINES_MAX: usize = 20;
/// The most characters of one such line, and of an error that the tab shows.
const LINE_MAX: usize = 500;

/// Every canvas tab of this window, by the key of its panel.
#[derive(Default)]
pub struct Canvases {
    pub tabs: HashMap<String, Tab>,
    /// Where the More panel of a tab's toolbar is open, while `MenuId::Canvas` is.
    pub menu: Option<(String, (f32, f32))>,
    /// Whether the loop that reads the frames runs.
    pub polling: bool,
    /// The setting at the last frame. When it goes on, each tab must watch again.
    pub enabled: bool,
}

/// One open canvas.
pub struct Tab {
    pub agent: AgentId,
    pub canvas: CanvasId,
    /// The host that sends the changes to this window. `None` when the window must ask again.
    pub watched: Option<HostRef>,
    pub doc: Option<CanvasDoc>,
    pub comments: Vec<CanvasComment>,
    pub session: Option<Session>,
    /// Why there is no session, or no browser for it. Reload tries again.
    pub failed: Option<String>,
    pub comment_mode: bool,
    /// The page did not answer. Reload then makes a new session.
    pub hung: bool,
    /// The last thing the user must read, over the page.
    pub notice: Option<(Status, String)>,
    pub confirm_close: bool,
    /// When the user pressed *Pin to chat*, until the picture comes. A picture that nobody asked
    /// for goes nowhere.
    pub pinning: Option<Instant>,
    /// The looks that the page must answer.
    pub looks: HashSet<u64>,
    pub prompt: Option<Prompt>,
}

/// The field under the page.
pub struct Prompt {
    pub input: Entity<InputState>,
    pub _changes: Subscription,
}

/// The web panel behind a tab.
pub struct Session {
    pub token: String,
    pub url: String,
    /// Whether the chrome said that it is ready.
    pub ready: bool,
    /// The packs that the page can load in this session.
    pub packs: HashSet<Pack>,
    /// Whether the chrome does not have the document of the tab yet.
    pub stale: bool,
    /// The colours that the chrome has.
    pub palette: Option<CanvasPalette>,
}

/// The address of a session stops working when its tab goes, or its window.
impl Drop for Session {
    fn drop(&mut self) {
        crate::web_export::close_session(&self.token);
    }
}

impl Tab {
    pub fn new(agent: AgentId, canvas: CanvasId) -> Self {
        Self {
            agent,
            canvas,
            watched: None,
            doc: None,
            comments: Vec::new(),
            session: None,
            failed: None,
            comment_mode: false,
            hung: false,
            notice: None,
            confirm_close: false,
            pinning: None,
            looks: HashSet::new(),
            prompt: None,
        }
    }

    /// The packs that the document needs. Empty until there is a document.
    pub fn packs(&self) -> Vec<Pack> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let needs = |pack: &Pack| *pack == Pack::Core || doc.packs.contains(pack);
        Pack::ALL.iter().copied().filter(needs).collect()
    }

    /// Whether the chrome is ready and has the document of the tab.
    pub fn live(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.ready && !session.stale)
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.notice = Some((Status::Error, text.into()));
    }
}

/// The key of the panel that shows this canvas.
pub fn panel_key(agent: AgentId, canvas: &CanvasId) -> String {
    format!("{}/{agent}/{canvas}", CANVAS_PANEL.0)
}

/// The number of the revision `by` places after the one that the canvas shows.
pub fn neighbour(record: &CanvasRecord, by: isize) -> Option<u64> {
    let revisions = &record.revisions;
    let at = revisions
        .iter()
        .position(|revision| revision.number == record.current)?;
    Some(revisions.get(at.checked_add_signed(by)?)?.number)
}

/// A text of the user for the canvas agent: a prompt, a comment or an answer. An error is a
/// sentence for the user.
pub fn message(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Write a message first.".to_string());
    }
    if text.len() > TEXT_BYTES_MAX {
        return Err(format!(
            "The message is too long. The limit is {} KB.",
            TEXT_BYTES_MAX / 1024
        ));
    }
    Ok(text.to_string())
}

/// Whether an event of the page is small enough for the host.
pub fn event_fits(name: &str, value: &serde_json::Value) -> bool {
    name.chars().count() <= NAME_MAX
        && serde_json::to_vec(value).is_ok_and(|json| json.len() <= EVENT_BYTES_MAX)
}

pub fn snapshot_fits(snapshot: &Snapshot) -> bool {
    let (Snapshot::Svg(text) | Snapshot::Png(text)) = snapshot;
    text.len() <= SNAPSHOT_BYTES_MAX
}

/// The anchor of a comment, cut to its limits.
pub fn trim_anchor(anchor: Anchor) -> Anchor {
    let part = |at: f32| match at.is_finite() {
        true => at.clamp(0.0, 1.0),
        false => 0.0,
    };
    Anchor {
        data_id: anchor.data_id.map(|id| clip(&id, NAME_MAX)),
        path: anchor.path.map(|path| clip(&path, NAME_MAX)),
        text: clip(&anchor.text, ANCHOR_TEXT_MAX),
        x: part(anchor.x),
        y: part(anchor.y),
        revision: anchor.revision,
    }
}

/// What a look found, cut to its limits. A picture that is too large becomes a finding.
pub fn trim_looked(mut looked: Looked) -> Looked {
    for lines in [&mut looked.errors, &mut looked.findings] {
        lines.truncate(LINES_MAX);
        for line in lines {
            *line = clip(line, LINE_MAX);
        }
    }
    if looked
        .snapshot
        .as_ref()
        .is_some_and(|it| !snapshot_fits(it))
    {
        looked.snapshot = None;
        looked
            .findings
            .push("The picture of the page is too large to send.".to_string());
    }
    looked
}

/// An error of the page, on one line, as the tab shows it.
pub fn trim_error(text: &str) -> String {
    clip(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        LINE_MAX,
    )
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_cannot_send_more_than_the_limits() {
        let anchor = trim_anchor(Anchor {
            data_id: Some("n".repeat(9_000)),
            text: "é".repeat(9_000),
            x: f32::NAN,
            y: 7.0,
            ..Anchor::default()
        });
        assert_eq!(anchor.data_id.unwrap().len(), NAME_MAX);
        assert_eq!(anchor.text.chars().count(), ANCHOR_TEXT_MAX);
        assert_eq!((anchor.x, anchor.y), (0.0, 1.0));

        let looked = trim_looked(Looked {
            snapshot: Some(Snapshot::Svg("x".repeat(SNAPSHOT_BYTES_MAX + 1))),
            errors: vec!["e".repeat(9_000); 90],
            ..Looked::default()
        });
        assert_eq!(looked.snapshot, None);
        assert_eq!(looked.errors.len(), LINES_MAX);
        assert_eq!(looked.errors[0].len(), LINE_MAX);
        assert_eq!(looked.findings.len(), 1);

        assert!(event_fits("pick", &serde_json::json!({ "id": 1 })));
        assert!(!event_fits("pick", &"x".repeat(EVENT_BYTES_MAX).into()));
        assert!(message(" \n ").is_err());
        assert!(message(&"x".repeat(TEXT_BYTES_MAX + 1)).is_err());
        assert_eq!(message(" hi ").unwrap(), "hi");
    }
}
