//! The internal browser: a project's browsing history, and the commands an agent drives a
//! browser tab with.
//!
//! Two halves, both project-scoped. **History** is the host's: one list per project, most recent
//! first, capped at [`HISTORY_CAP`], persisted under the project's per-machine `local/` directory.
//! **Control** is the window's: the host never holds a web view, so an agent's `kubiq-browser` tool
//! call travels to the window as a [`BrowserCmd`] and comes back as a JSON string the tool hands
//! the model as it is.
//!
//! A tab is named by an opaque string the window hands out (`tab` below). The host never mints,
//! parses or remembers one; `None` means the window's active browser tab for the project.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How many entries one project's history keeps. The oldest visit falls off past it.
pub const HISTORY_CAP: usize = 1000;

/// How long the host waits for a window to answer one [`BrowserCmd`] before the tool call fails
/// with a timeout the model can read.
pub const BROWSER_TIMEOUT_SECS: u64 = 30;

/// One page in a project's history: the last title it was seen with, how many times it was
/// visited, and when last. One row per URL — a revisit moves the row to the top.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserHistoryEntry {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last_visited: DateTime<Utc>,
}

/// What [`BrowserCmd::GetContent`] returns: the page's rendered text, or its serialised DOM.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserContentFormat {
    #[default]
    Text,
    Html,
}

/// One thing an agent asks a browser tab to do. `tab: None` is the active browser tab of the
/// project in the window that received the command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrowserCmd {
    /// Every browser tab of the project in this window.
    ListTabs,
    /// Load `url`: in a new tab when `new_tab` or when the project has no browser tab yet, else in
    /// the active one.
    Open {
        url: String,
        new_tab: bool,
    },
    Navigate {
        tab: Option<String>,
        url: String,
    },
    Back {
        tab: Option<String>,
    },
    Forward {
        tab: Option<String>,
    },
    Reload {
        tab: Option<String>,
    },
    Stop {
        tab: Option<String>,
    },
    Close {
        tab: Option<String>,
    },
    GetContent {
        tab: Option<String>,
        format: BrowserContentFormat,
    },
    /// Run `script` in the page and return its value, JSON-serialised.
    Eval {
        tab: Option<String>,
        script: String,
    },
    /// The tab's url, title and whether it is still loading.
    Info {
        tab: Option<String>,
    },
    /// The visible page as a PNG no side of which exceeds `max_dimension` pixels. The reply's JSON
    /// carries it base64-encoded under `png_base64`, beside its `width` and `height`.
    Screenshot {
        tab: Option<String>,
        max_dimension: u32,
    },
    /// Lay the page out `width` CSS pixels wide, centred in the tab; `None` fills the tab.
    SetViewport {
        tab: Option<String>,
        width: Option<u32>,
    },
}

/// What a space may use of the browser, with each command that comes from a space.
///
/// The window decides with it at the moment it acts: the tab must be one of `tabs`, and a page is
/// read or changed only when its own address is on one of `sites`. The script that acts on the page
/// makes this check itself, in the same step, so a page that moved is never touched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceReach {
    /// The name of the space, for the bar of the tab.
    pub name: String,
    /// The tabs that the space opened or the user selected, the last one at the end. They can be in
    /// any project of the window. A command that names no tab means the last one that is there.
    pub tabs: Vec<String>,
    /// The origins that the user allowed, as a browser writes them: `https://a.example:8443`.
    pub sites: Vec<String>,
}

/// In the answer to a command of a space: nothing happened, because the page is on this site and the
/// site is not in [`SpaceReach::sites`]. `tab` stands beside it.
pub const NEEDS_SITE: &str = "needs_site";
/// In the answer to a command of a space: nothing happened, because no tab of [`SpaceReach::tabs`]
/// is there.
pub const NEEDS_TAB: &str = "needs_tab";

/// The tabs that one space can have open at the same time.
pub const SPACE_TABS_MAX: usize = 8;

/// `browser_screenshot`'s default bound on the image's longer side: what a vision model takes
/// without scaling it down itself.
pub const SCREENSHOT_MAX_DIMENSION: u32 = 1568;

/// The narrowest and widest page [`BrowserCmd::SetViewport`] lays out, in CSS pixels.
pub const VIEWPORT_MIN: u32 = 200;
pub const VIEWPORT_MAX: u32 = 4096;

impl BrowserCmd {
    /// The tab that the command names. `None` too for the two commands that take none.
    pub fn tab(&self) -> Option<&str> {
        match self {
            BrowserCmd::ListTabs | BrowserCmd::Open { .. } => None,
            BrowserCmd::Navigate { tab, .. }
            | BrowserCmd::Back { tab }
            | BrowserCmd::Forward { tab }
            | BrowserCmd::Reload { tab }
            | BrowserCmd::Stop { tab }
            | BrowserCmd::Close { tab }
            | BrowserCmd::GetContent { tab, .. }
            | BrowserCmd::Eval { tab, .. }
            | BrowserCmd::Info { tab }
            | BrowserCmd::Screenshot { tab, .. }
            | BrowserCmd::SetViewport { tab, .. } => tab.as_deref(),
        }
    }

    /// The command's name, for a log line.
    pub fn name(&self) -> &'static str {
        match self {
            BrowserCmd::ListTabs => "list_tabs",
            BrowserCmd::Open { .. } => "open",
            BrowserCmd::Navigate { .. } => "navigate",
            BrowserCmd::Back { .. } => "back",
            BrowserCmd::Forward { .. } => "forward",
            BrowserCmd::Reload { .. } => "reload",
            BrowserCmd::Stop { .. } => "stop",
            BrowserCmd::Close { .. } => "close",
            BrowserCmd::GetContent { .. } => "get_content",
            BrowserCmd::Eval { .. } => "eval",
            BrowserCmd::Info { .. } => "info",
            BrowserCmd::Screenshot { .. } => "screenshot",
            BrowserCmd::SetViewport { .. } => "set_viewport",
        }
    }
}
