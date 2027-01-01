//! The typed bridge: the JSON frames a web panel exchanges with the interface.
//!
//! Two enums per tenant, internally tagged, JSON on the wire. The plumbing underneath
//! (`open_session`, `send`, `receive`) is generic over `serde_json::Value`, so a second tenant
//! declares its own pair here and nothing else changes.
//!
//! **Frames are documents, not commands.** Nothing in `FromWeb` may ask the interface to read a
//! file, list a directory or run anything — the web side receives content and returns content.
//! That is what keeps the bridge from becoming an RPC surface with the interface's authority
//! behind it.
//!
//! **Unknown variants are logged and dropped, never an error.** A frame from a newer chrome page
//! must not be able to break the panel, so both enums carry a catch-all and `decode_from_web`
//! answers `None` rather than a `Result`.

use std::collections::BTreeMap;

use kubiq_proto::canvas::{Anchor, CanvasComment, CanvasDoc, Looked, Snapshot};
use serde::{Deserialize, Serialize};

use crate::state::editor::ViewerKind;
use crate::theme::Theme;
use crate::ui::archify::theme::css;

/// The demo tenant's id, as it appears in `/_web/<app>/<token>/`.
pub const DEMO_APP: &str = "demo";

/// The Excalidraw tenant's id. It is also the `app` the host is asked for a bundle under
/// (`Message::EnsureWebBundle`), and the `<app>` segment of both the route and the cache path —
/// one name, so a session's origin and its vendor bytes cannot drift apart.
pub const EXCALIDRAW_APP: &str = "excalidraw";

/// The draw.io tenant's id, under the same one-name rule as [`EXCALIDRAW_APP`]: the route
/// segment, the `app` on `Message::EnsureWebBundle`, and the `<app>` segment of the cache path.
pub const DRAWIO_APP: &str = "drawio";

/// The canvas tenant's id: a page that an agent writes (`D295`). It is only the route segment. Its
/// vendor bytes come from one bundle for each pack, and `kubiq_proto::canvas::Pack::app` names those.
/// Give a session its bundles with `web_export::set_pack_root`.
pub const CANVAS_APP: &str = "canvas";

/// The tenant of a notebook's chart: plotly.js over the data of a figure. Its panel is a tab and
/// not the editor of a file (`app/notebook_outputs.rs`).
pub const PLOTLY_APP: &str = "plotly";

/// The bundle-backed tenant a viewer opens `Edit` into, or `None` for a viewer with no web panel
/// at all. The one place a `ViewerKind` becomes an `app` id — everything downstream of `Edit`
/// (the bundle fetch, the session, the bridge routing) is keyed by the string this returns.
///
/// Mermaid's `Interactive` position is the Excalidraw tenant in a read-only mode, not a tenant of
/// its own: the converter it needs is already in the Excalidraw bundle, so one origin, one bundle
/// and one chrome page serve both.
pub fn web_app(kind: ViewerKind) -> Option<&'static str> {
    match kind {
        ViewerKind::Excalidraw | ViewerKind::Mermaid => Some(EXCALIDRAW_APP),
        ViewerKind::Drawio => Some(DRAWIO_APP),
        _ => None,
    }
}

/// The source format a viewer hands its tenant to convert, or `None` when the document is the
/// tenant's own format. A session with a format is read-only: the chrome draws what it converted
/// and sends nothing back, and the interface drops any `Dirty`, `Changed` or `Save` it gets.
pub fn web_format(kind: ViewerKind) -> Option<&'static str> {
    match kind {
        ViewerKind::Mermaid => Some(MERMAID_FORMAT),
        _ => None,
    }
}

/// The `format` of an `Open` frame that carries Mermaid source for the Excalidraw tenant.
pub const MERMAID_FORMAT: &str = "mermaid";

/// Interface -> web. Serialised by [`to_value`] and queued with `web_export::send`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToWeb {
    /// The document to mount, and the window's palette as the component's own theme. `format`
    /// names a source to convert ([`web_format`]); absent, the document is the tenant's own.
    Open {
        document: String,
        palette: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        format: Option<&'static str>,
    },
    /// The document changed underneath the panel; remount it. A read-only session gets one each
    /// time the buffer moves away from what it was last sent.
    Reload { document: String },
    /// The window's palette changed.
    Palette { palette: String },
    /// The user pressed save; the chrome answers with `Changed`.
    SaveRequested,
}

/// Web -> interface. Decoded with [`decode_from_web`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromWeb {
    /// The chrome mounted and is ready for an `Open`.
    Ready,
    /// The document's current text. This is the only way content comes back.
    Changed { document: String },
    /// The component reports unsaved edits; the panel marks its tab dirty.
    Dirty,
    /// The user asked to save from inside the panel — `⌘S` never reaches GPUI while the webview
    /// has the keyboard, and the chrome's own Save button is beside the drawing rather than in
    /// the window's chrome. The document travels with it so the write is of what is on screen,
    /// not of whatever the 600 ms debounce last sent.
    Save { document: String },
    /// One of the three chords Kubiq keeps while the webview has the keyboard besides save: `w`
    /// (close the tab) or `k` (the navigator). Every other chord belongs to the editor. A
    /// closed vocabulary of intents, not a command surface: anything else is ignored.
    Shortcut { key: String },
    /// An SVG of what is on screen, for the Preview position of a format the interface has no
    /// renderer for. A document like every other frame: the interface asked for nothing and the
    /// page volunteers nothing else. Excalidraw never sends it — it is drawn natively.
    Preview { svg: String },
    /// The chrome failed. The panel shows it; the buffer is untouched.
    Error { message: String },
    /// A variant this build does not know. Never constructed by a caller — `decode_from_web`
    /// turns it into a dropped frame.
    #[serde(other)]
    Unknown,
}

/// The window's theme, as CSS variables for the chrome and the page.
///
/// The names are the ones of MCP Apps, so a page written for that host reads the same here. The
/// values come from the theme's tokens, so this file states no colour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CanvasPalette {
    /// `dark` or `light`.
    pub mode: &'static str,
    pub vars: BTreeMap<&'static str, String>,
}

impl CanvasPalette {
    /// The palette of `Theme::current()`, or of any other theme.
    pub fn of(theme: &Theme) -> Self {
        let p = &theme.palette;
        let vars = [
            ("--color-background-primary", p.surface.pane_bg),
            ("--color-background-secondary", p.surface.raised),
            ("--color-background-tertiary", p.surface.selected),
            ("--color-background-inverse", p.text.primary),
            ("--color-background-info", p.status.info_soft),
            ("--color-background-danger", p.status.danger_soft),
            ("--color-background-success", p.status.success_soft),
            ("--color-background-warning", p.status.warning_soft),
            ("--color-text-primary", p.text.primary),
            ("--color-text-secondary", p.text.muted),
            ("--color-text-tertiary", p.text.faint),
            ("--color-text-inverse", p.surface.pane_bg),
            ("--color-text-info", p.status.info),
            ("--color-text-danger", p.status.danger),
            ("--color-text-success", p.status.success),
            ("--color-text-warning", p.status.warning),
            ("--color-border-primary", p.border.default),
            ("--color-border-secondary", p.border.default),
            ("--color-border-info", p.status.info),
            ("--color-border-danger", p.status.danger),
            ("--color-border-success", p.status.success),
            ("--color-border-warning", p.status.warning),
            ("--color-ring-primary", p.border.focus),
            // The names that MCP Apps does not have.
            ("--kubiq-accent", p.accent.primary),
            ("--kubiq-accent-soft", p.accent.soft),
            ("--kubiq-on-accent", p.text.on_accent),
            ("--kubiq-series-1", p.status.db_chart_1),
            ("--kubiq-series-2", p.status.db_chart_2),
            ("--kubiq-series-3", p.status.db_chart_3),
            ("--kubiq-series-4", p.status.db_chart_4),
            ("--kubiq-series-5", p.status.danger),
        ];
        Self {
            mode: if theme.is_dark() { "dark" } else { "light" },
            vars: vars
                .into_iter()
                .map(|(name, colour)| (name, css(colour)))
                .collect(),
        }
    }
}

/// Interface -> the chrome of a chart. Serialised by [`chart_to_value`]. The chrome answers with the
/// `Ready`, `Error` and `Shortcut` of [`FromWeb`] and sends no document.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToChart {
    /// The figure to draw: its `data`, `layout` and `frames`, and nothing that runs. `notice` is a
    /// sentence over the chart. Sent again, it replaces the figure.
    Open {
        figure: serde_json::Value,
        palette: CanvasPalette,
        notice: Option<String>,
    },
    /// The window's theme changed.
    Palette { palette: CanvasPalette },
}

/// Interface -> canvas chrome. Serialised by [`canvas_to_value`] and queued with `web_export::send`.
///
/// The chrome holds the document. It gives the page only the files, the data and the palette.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToCanvas {
    /// The answer to [`FromCanvas::Ready`]. The interface sends it again after each `Ready`.
    Open {
        doc: CanvasDoc,
        comments: Vec<CanvasComment>,
        palette: CanvasPalette,
    },
    /// A new revision, or an older one that the user went back to. The stage starts again.
    Doc { doc: CanvasDoc },
    /// New values. The page stays, and `kubiq.onData` gets them.
    Data {
        revision: u64,
        data: serde_json::Value,
    },
    /// All comments of the canvas. They replace the ones before.
    Comments { comments: Vec<CanvasComment> },
    /// The window's theme changed.
    Palette { palette: CanvasPalette },
    /// The user pressed the comment button. The chrome picks one element, then leaves the mode.
    CommentMode { on: bool },
    /// Answer with [`FromCanvas::Looked`] and the same number.
    Look { look: u64 },
    /// Answer with [`FromCanvas::Snapshot`], or with an `Error` for a page that has no picture.
    Snapshot,
    /// Start the stage again with the document that the chrome has.
    Reload,
}

/// Canvas chrome -> interface. Decoded with [`decode_from_canvas`].
///
/// **The page can forge the content of each frame that starts in the stage**: `Event`, `Looked`,
/// `Snapshot`, `Error` and the anchor of a `Comment`. The chrome limits their size and their rate.
/// `Comment`, `Reply` and `Resolve` themselves start only from controls of the chrome.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromCanvas {
    /// The chrome is ready for an `Open`.
    Ready,
    /// The page called `kubiq.emit`. It is data, never an approval.
    Event {
        revision: u64,
        name: String,
        #[serde(default)]
        value: serde_json::Value,
    },
    /// The user pinned a new comment.
    Comment {
        anchor: Anchor,
        text: String,
    },
    /// The user answered in the thread of a comment.
    Reply {
        number: u64,
        text: String,
    },
    Resolve {
        number: u64,
        resolved: bool,
    },
    /// The comment mode started or ended in the chrome, so that the toolbar button agrees.
    CommentMode {
        on: bool,
    },
    Looked {
        look: u64,
        looked: Looked,
    },
    Snapshot {
        snapshot: Snapshot,
    },
    /// The page or the chrome failed. The panel shows the text. `page` is true when the script of
    /// the page wrote the text or a part of it, and false when the chrome did.
    Error {
        message: String,
        #[serde(default)]
        page: bool,
    },
    /// The page did not answer for five seconds. The chrome shows a notice with *Reload* if it can.
    /// Where the web view runs the page and the chrome on one thread, the chrome hangs too, and no
    /// frame reaches it. The panel then has to drop the web view and make a new one.
    Hung,
    /// The page answers again after a [`Self::Hung`].
    Awake,
    /// `w` (close the tab) or `k` (the navigator), as in [`FromWeb::Shortcut`].
    Shortcut {
        key: String,
    },
    /// A variant this build does not know. [`decode_from_canvas`] drops it.
    #[serde(other)]
    Unknown,
}

/// Serialise an outbound frame for `web_export::send`.
pub fn to_value(frame: &ToWeb) -> serde_json::Value {
    serde_json::to_value(frame).unwrap_or(serde_json::Value::Null)
}

/// The same for the chart tenant.
pub fn chart_to_value(frame: &ToChart) -> serde_json::Value {
    serde_json::to_value(frame).unwrap_or(serde_json::Value::Null)
}

/// The same for the canvas tenant.
pub fn canvas_to_value(frame: &ToCanvas) -> serde_json::Value {
    serde_json::to_value(frame).unwrap_or(serde_json::Value::Null)
}

/// Decode one inbound frame. A frame that does not parse, or that names a variant this build
/// does not know, is logged and dropped — the panel keeps working.
pub fn decode_from_web(frame: &serde_json::Value) -> Option<FromWeb> {
    match serde_json::from_value::<FromWeb>(frame.clone()) {
        Ok(FromWeb::Unknown) => {
            tracing::debug!("web bridge: dropping unknown frame variant: {frame}");
            None
        }
        Ok(known) => Some(known),
        Err(err) => {
            tracing::debug!("web bridge: dropping unparseable frame ({err}): {frame}");
            None
        }
    }
}

/// Decode one frame of the canvas chrome, under the rule of [`decode_from_web`]. The log does not
/// repeat the frame, because the page wrote a part of it.
pub fn decode_from_canvas(frame: &serde_json::Value) -> Option<FromCanvas> {
    match serde_json::from_value::<FromCanvas>(frame.clone()) {
        Ok(FromCanvas::Unknown) => {
            tracing::debug!("canvas bridge: dropping an unknown frame variant");
            None
        }
        Ok(known) => Some(known),
        Err(err) => {
            tracing::debug!("canvas bridge: dropping an unparseable frame: {err}");
            None
        }
    }
}
