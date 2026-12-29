//! Application settings the interface owns: the schema, the overlay's nav, and how a blob is read.
//!
//! The host stores the Ui layer as an opaque string it never parses, so **the interface owns this
//! schema and versions it**. A blob that fails to parse, or that carries a schema this build does
//! not know, is discarded and the window opens on defaults.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use kubiq_proto::acp::AcpCapabilitiesRecord;
use kubiq_proto::assist::{
    AiModelList, AiProviderInfo, AiProviderKind, AssistLimits, AssistReason, ModelRole,
};
use kubiq_proto::connectors::{AuthKind, CertInfo, ConnectError, OauthApp, ProviderId};
use kubiq_proto::conversation::RateLimitRecord;
use kubiq_proto::feedback::{FeedbackSettings, FeedbackTestResult};
use kubiq_proto::ids::{
    AiProviderId, ConnectId, ConnectionId, McpSignInId, OauthAppId, PaneId, ProjectId,
    SshProfileId, SuggestId, ToolId,
};
use kubiq_proto::mcp::{McpAuthStatus, McpSignInStage};
use kubiq_proto::messages::{AccountInfo, AgentDefinition, CliDir, LoginStatus, Secret};
use kubiq_proto::quota::{QuotaGauge, QuotaReading, QuotaSnapshot};
use kubiq_proto::settings::{HostSettings, SshAuth, SshProfile};
use kubiq_proto::spaces::{Listed, WorkReply};
use serde::{Deserialize, Serialize};

use crate::app::ssh_connect::{DroneState, HostCheck};
use crate::ext::settings::SettingsSectionSpec;
use crate::ext::{SlotId, ids};
use crate::state::editor::ViewLayout;
use crate::state::layout::Algo;

/// A running login's own output has offered this many links without one being clicked or
/// copied yet. Capped so a misbehaving host cannot grow this state without bound — the host
/// already dedupes, this is the belt to its braces.
pub const MAX_LOGIN_LINKS: usize = 8;

/// The shape this build writes and understands. Bump it and older blobs are discarded.
pub const SCHEMA: u32 = 1;

/// Which section of the application settings overlay the nav is on.
///
/// A `Copy` newtype over a [`SlotId`] rather than a closed enum (`D180`): the label, the icon, the
/// body and the on-arrival refresh that used to be matched here are fields on
/// [`SettingsSectionSpec`], the overlay's nav is
/// [`ext::settings::app_sections()`](crate::ext::settings::app_sections), and a second edition's
/// section is one more registration rather than a variant nothing outside the base can add.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SettingsSection(pub SlotId);

/// The kind of a result a settings page reports: a `ui::kit::status_line` under a row, or a
/// `ui::kit::banner` under the section bar. Each kind has one colour from the status group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Pending,
    Ok,
    Warning,
    Error,
}

/// The [`SettingsState::field_notices`] key of the Isolation section's named-home field.
pub const FIELD_AGENT_HOME: &str = "isolation-agent-home";
/// The [`SettingsState::field_notices`] key of the Isolation section's grant path field.
pub const FIELD_GRANT_PATH: &str = "isolation-grant-path";

/// The [`SettingsState::field_notices`] key of the Search section's excluded paths.
pub const FIELD_SEARCH_EXCLUDES: &str = "search-excludes";
/// The [`SettingsState::field_notices`] key of the Search section's fallback tools.
pub const FIELD_SEARCH_FALLBACKS: &str = "search-fallbacks";
/// The [`SettingsState::field_notices`] key of the Databases section's PostgreSQL tool folders.
pub const FIELD_PG_TOOL_DIRS: &str = "pg-tool-dirs";

/// The PostgreSQL tool folders as the field shows them: `16=/usr/lib/postgresql/16/bin;
/// 17=/opt/pg17/bin`.
pub fn pg_tool_dirs_text(dirs: &std::collections::BTreeMap<String, String>) -> String {
    dirs.iter()
        .map(|(major, dir)| format!("{major}={dir}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The field's text read back: `<major>=<folder>` pairs, semicolon-separated. A pair whose
/// version is not a number, or whose folder is empty, is an error that names it.
pub fn parse_pg_tool_dirs(
    text: &str,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut dirs = std::collections::BTreeMap::new();
    for pair in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (major, dir) = pair
            .split_once('=')
            .map(|(m, d)| (m.trim(), d.trim()))
            .filter(|(m, d)| m.parse::<u32>().is_ok() && !d.is_empty())
            .ok_or_else(|| {
                format!("'{pair}' is not <version>=<folder>, as 16=/usr/lib/postgresql/16/bin")
            })?;
        dirs.insert(major.to_string(), dir.to_string());
    }
    Ok(dirs)
}
/// The [`SettingsState::field_notices`] key of the Editor section's mission term.
pub const FIELD_MISSION_TERM: &str = "editor-mission-term";
/// The [`SettingsState::field_notices`] key of the Feedback section's URL override.
pub const FIELD_FEEDBACK_URL: &str = "feedback-url";
/// The [`SettingsState::field_notices`] key (and secret key) of the Feedback key override.
pub const FIELD_FEEDBACK_KEY: &str = "feedback-key";
/// The [`SettingsState::field_notices`] key of the project dialog's mission term.
pub const FIELD_PROJECT_MISSION_TERM: &str = "project-mission-term";
/// The [`SettingsState::field_notices`] key of the project dialog's Remote form.
pub const FIELD_PROJECT_REMOTE: &str = "project-remote";

/// How long an `Ok` notice ("Saved") stays on screen.
pub const OK_NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(2);

/// One result to show at a scope: a section's banner, or a row's blur-commit status.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Notice {
    pub kind: Status,
    pub text: String,
    pub at: std::time::Instant,
}

impl Notice {
    pub fn new(kind: Status, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            at: std::time::Instant::now(),
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self::new(Status::Error, text)
    }

    /// False once an `Ok` notice is older than [`OK_NOTICE_FOR`]. Every other kind stays until it
    /// is replaced or dismissed. The caller schedules the redraw that clears it.
    pub fn shown(&self) -> bool {
        self.kind != Status::Ok || self.at.elapsed() < OK_NOTICE_FOR
    }
}

impl Default for SettingsSection {
    /// Appearance, which is the first row the nav draws.
    fn default() -> Self {
        SettingsSection(ids::APPEARANCE)
    }
}

impl SettingsSection {
    pub fn label(self) -> &'static str {
        crate::ext::settings::label(self.0)
    }

    /// This section's spec, if it is registered. `None` for a section a second edition removed
    /// while the nav stood on it.
    pub fn spec(self) -> Option<&'static SettingsSectionSpec> {
        crate::ext::settings::spec(self.0)
    }
}

/// The Remote section's three tabs, in strip order. Each tab draws the blocks registered for it
/// (`ext::remote`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RemoteTab {
    /// Every connection this machine dials, of every type.
    #[default]
    Remotes,
    /// This instance serving others: the drone modes.
    HostMode,
    /// Section-wide settings: the drone list URL.
    Settings,
}

impl RemoteTab {
    pub const ALL: &'static [Self] = &[Self::Remotes, Self::HostMode, Self::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Self::Remotes => "Remotes",
            Self::HostMode => "Host mode",
            Self::Settings => "Settings",
        }
    }

    /// The `ext::remote` group a block for this tab is registered in.
    pub fn group(self) -> SlotId {
        match self {
            Self::Remotes => ids::REMOTE_REMOTES,
            Self::HostMode => ids::REMOTE_HOST_MODE,
            Self::Settings => ids::REMOTE_SETTINGS,
        }
    }
}

/// The Harnesses section's two tabs, in strip order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HarnessTab {
    /// The harness entries, default and named: one list.
    #[default]
    Configured,
    /// The ACP agent registry.
    Registry,
}

impl HarnessTab {
    pub const ALL: &'static [Self] = &[Self::Configured, Self::Registry];

    pub fn label(self) -> &'static str {
        match self {
            Self::Configured => "Configured",
            Self::Registry => "Registry",
        }
    }
}

/// The Connectors section's three tabs, in strip order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConnectorTab {
    /// The identities at external services.
    #[default]
    Connections,
    /// The pinned server certificates.
    Certificates,
    /// The OAuth applications Kubiq signs in through.
    AppRegistrations,
}

impl ConnectorTab {
    pub const ALL: &'static [Self] = &[
        Self::Connections,
        Self::Certificates,
        Self::AppRegistrations,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Connections => "Connections",
            Self::Certificates => "Certificates",
            Self::AppRegistrations => "App registrations",
        }
    }
}

/// The drill-in editor's own chrome (`ui::kit::detail_page`): what the form held when it opened,
/// and which inline question is up. One for the overlay — only one editor is open at a time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DetailState {
    /// The editor's field values when it opened; Back compares against them.
    pub snapshot: Vec<String>,
    /// Back was pressed with changes: the "Discard unsaved changes?" banner is up.
    pub confirm_back: bool,
    /// The footer's Delete was pressed: its inline confirm is up.
    pub confirm_delete: bool,
}

/// One of an SSH profile's switches on the Remote section's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshFeature {
    /// `SshProfile::terminal_enabled`.
    Terminal,
    /// `SshFeatures::drone`.
    Drone,
    /// `SshFeatures::persistent`.
    Persistent,
}

/// What the host last said about the `kubiq` command on the shell's `PATH`.
///
/// Every field is the host's answer and none of it is decided here: the interface draws what it
/// was told and sends one of three actions back. `None` on the state means nothing has answered
/// yet, which reads differently from "no shortcut installed".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliShortcut {
    pub installed: Option<String>,
    pub stale: bool,
    pub target: Option<String>,
    pub candidates: Vec<CliDir>,
    pub error: Option<String>,
}

/// What the host last said about the *Open in Kubiq* entries in the file manager's context menu.
///
/// On [`CliShortcut`]'s footing: every field is the host's answer, the interface draws what it was
/// told and sends one of three actions back, and `None` on the state means nothing has answered
/// yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellIntegration {
    pub supported: bool,
    pub installed: bool,
    pub stale: bool,
    pub command: Option<String>,
    pub error: Option<String>,
}

/// What the host last said about assistance: whether it can run, and what is running.
///
/// Every field is the host's answer, `detail` included — the interface renders a reason and a
/// sentence it was given rather than composing either, so no platform or vendor is ever named
/// here. `None` on the state means nothing has answered yet, which reads differently from a
/// negative answer: the same rule `accounts` and `cli` above follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssistInfo {
    pub available: bool,
    pub reason: Option<AssistReason>,
    pub detail: Option<String>,
    pub limits: Option<AssistLimits>,
}

impl AssistInfo {
    /// Whether the user may still pick a backend. A negative answer that is only the setting
    /// being off is the one the user can undo from this panel; anything else is the machine's
    /// answer, and offering a switch would offer a backend that is not there.
    pub fn switchable(&self) -> bool {
        self.available || self.reason == Some(AssistReason::DisabledBySetting)
    }
}

/// How a newly opened markdown file is drawn. Split is a per-tab choice, not a default.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkdownOpen {
    #[default]
    Preview,
    Source,
}

impl MarkdownOpen {
    pub fn all() -> [MarkdownOpen; 2] {
        [MarkdownOpen::Preview, MarkdownOpen::Source]
    }

    pub fn label(self) -> &'static str {
        match self {
            MarkdownOpen::Preview => "Preview",
            MarkdownOpen::Source => "Source",
        }
    }

    pub fn layout(self) -> ViewLayout {
        match self {
            MarkdownOpen::Preview => ViewLayout::Preview,
            MarkdownOpen::Source => ViewLayout::Source,
        }
    }
}

/// What a tab's × does to the thing the tab was looking at.
///
/// A terminal tab and a chat tab are both *views* onto something the host keeps running, so the ×
/// has two honest readings and the user picks which one they meant once, here, instead of being
/// asked every time. The same two words name the two rows of the tab's context menu, which is
/// where either ending is always available whatever this says.
///
/// Interface-owned: which gesture ends a harness is a question about this window's habits, not
/// about the host — the host is told to kill a pane or it is not.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabClose {
    /// The panel leaves and nothing else changes: the harness keeps running, the conversation
    /// keeps running, and the tab is reattachable from the new-pane menu's Detached group or by
    /// pointing a chat tab at the conversation again.
    #[default]
    Hide,
    /// The real end. A terminal's harness is killed and its screen dropped; a chat tab's
    /// conversation is deleted. Both ask first — nothing irreversible happens on the click.
    Close,
}

impl TabClose {
    pub fn all() -> [TabClose; 2] {
        [TabClose::Hide, TabClose::Close]
    }

    pub fn label(self) -> &'static str {
        match self {
            TabClose::Hide => "Hide",
            TabClose::Close => "Close",
        }
    }
}

/// How settled a feature is — what the Experimental section's two switches answer for.
///
/// A feature names its tier where it is registered (a settings section's
/// [`crate::ext::settings::SettingsSectionSpec::tier`], a rail mode's `Availability::When`
/// predicate, a menu block's rows) and asks [`UiSettings::offers`]. **Off hides the way in, not
/// what is running**: a host already connected, a drone already serving, keep going — only the
/// sections, rail modes and menu rows that lead to them leave the window.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Always offered.
    #[default]
    Stable,
    /// Offered while `Enable experimental settings` is on.
    Experimental,
    /// Offered while `Enable dev settings` is on — the application's own test furniture.
    Dev,
}

/// The default for the two × settings that end what they close: a plain shell pane and an agent
/// pane both go, because a terminal put away by accident is a terminal the user cannot find.
fn default_tab_close() -> TabClose {
    TabClose::Close
}

/// What the interface remembers about how it behaves, as opposed to where it was left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiSettings {
    pub schema: u32,
    /// Where the internal browser's address field sends words that are not an address.
    /// `default` like every field added after the first release: no schema bump.
    #[serde(default)]
    pub search_engine: crate::state::browser::SearchEngine,
    /// The size the user gave the settings dialogs, before the UI scale. `None` is the design size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_size: Option<(f32, f32)>,
    /// Whether the common browser profile is kept on disk. Off, tabs on it are ephemeral.
    #[serde(default = "default_true")]
    pub browser_persist: bool,
    /// Single click and Enter open a temporary preview tab. Off, they open permanently.
    #[serde(default = "default_true")]
    pub explorer_preview: bool,
    /// Dotfiles in the explorer's tree, list and background prefetch. Off by default: a project's
    /// dot-folders are not what the tree is for, and the switch is one click away in the header.
    /// Hidden is read from the name here — the wire carries no flag for it.
    #[serde(default)]
    pub explorer_hidden: bool,
    /// Whether the explorer shows each section: `Auto` (the mode that owns it decides), `Show`
    /// or `Hide`. A section with no entry is `Auto`. Empty by default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub explorer_sections:
        BTreeMap<crate::state::node::RootKind, crate::state::explorer::sections::SectionShow>,
    /// The window-capture control in the titlebar, and its keystroke. Off removes both;
    /// the editor stays reachable by opening a PNG and by pasting one.
    #[serde(default = "default_true")]
    pub capture_enabled: bool,
    /// The open projects, as coloured badges at the bottom of the activity rail.
    #[serde(default = "default_true")]
    pub rail_projects: bool,
    /// The `Availability::Always` rail modes the user has switched off, for every project and
    /// window. App-wide: a common mode is the application's, so a project's own
    /// `ViewPrefs::hidden_modes` is never read for one. Empty by default.
    #[serde(
        default,
        deserialize_with = "crate::state::prefs::hidden_without_retired"
    )]
    pub hidden_modes: Vec<crate::state::workbench::RailMode>,
    /// The layout a new markdown tab opens in.
    #[serde(default)]
    pub markdown_open: MarkdownOpen,
    /// What the × does on a terminal tab running a plain shell. `Close` by default: a shell is
    /// cheap to start again, and a pane hidden by accident is a pane the user has to go looking
    /// for in the new-pane menu.
    #[serde(default = "default_tab_close")]
    pub terminal_close: TabClose,
    /// What the × does on a terminal tab running an agent harness. `Close` by default, for the
    /// reason above — and the close asks first, so nothing a harness was doing is lost silently.
    #[serde(default = "default_tab_close")]
    pub agent_terminal_close: TabClose,
    /// What the × does on an agent chat tab. `Hide` by default, and this is the one that differs:
    /// the conversation behind a chat tab is the host's, it outlives every view of it, and
    /// deleting a transcript is not what a click on a × should be able to mean.
    #[serde(default)]
    pub agent_chat_close: TabClose,
    /// Modal editing in the code editor and every multi-line box. Off is the default, and off
    /// means the interceptor in `app/vim.rs` returns before it looks at anything.
    #[serde(default)]
    pub vim_mode: bool,
    /// A second ring beside a conversation footer's total-token readout, comparing the cached
    /// tokens to that total. Off by default: it is a reading only a user watching cache
    /// behaviour wants, and the one ring is what the footer says today.
    #[serde(default)]
    pub show_cache_ring: bool,
    /// Which connection the clone modal opened on last, as its id in text. A string rather than a
    /// `ConnectionId` because this blob is written by the interface and read back by a build that
    /// may no longer hold that connection — an id nothing matches is simply not preselected.
    #[serde(default)]
    pub last_connection: Option<String>,
    /// The arrangement a fresh Teams graph opens in — every project this window takes on, from
    /// here on. `Algo::Islands` by default, the same arrangement the toolbar itself opens on. A
    /// session already on screen keeps whatever it was set to: this seeds the field once, when a
    /// project is entered ([`crate::app::AppState::sync_projects`]), not on every relayout — so
    /// changing the default in settings does not silently pull the rug from under a canvas the
    /// user has already repicked an arrangement for.
    #[serde(default)]
    pub teams_algo: Algo,
    /// The markdown minimap — the plan editor's thread strip and, since T-118, the standard
    /// viewer's heading strip, one flag for both. On by default — the strip is thin enough that
    /// hiding it is the exception, not the starting point. Named `plan_minimap` before T-118,
    /// when only the plan modal drew one.
    #[serde(default = "default_true")]
    pub md_minimap: bool,
    /// Which side of the pane the markdown minimap docks to (T-118, proposal §12). Left by
    /// default — see `theme::MdMinimapSide`.
    #[serde(default)]
    pub md_minimap_side: crate::theme::MdMinimapSide,
    /// The Markdown preview's text-column width preset (proposal §4.1, T-118). Window-global, not
    /// per file type — see `AppState::set_md_width`.
    #[serde(default)]
    pub md_width: crate::theme::MdWidth,
    /// The Markdown preview's density mode (proposal §7, T-118). Window-global, beside `md_width`.
    #[serde(default)]
    pub md_density: crate::theme::MdDensity,
    /// The reading-options popover's "make default, system-wide" button (T-188): the character
    /// size and text-colour shade a newly opened document's own `MdReading` starts from. Unlike
    /// `MdReading` itself — in memory, per document, never written down — these two are exactly
    /// what that button writes into this already-persisted layer.
    #[serde(default = "default_md_char_scale")]
    pub md_char_scale_default: f32,
    #[serde(default)]
    pub md_text_shade_default: crate::state::editor::TextShade,
    /// The row- and paragraph-spacing multipliers the same button writes down.
    #[serde(default = "default_md_char_scale")]
    pub md_line_spacing_default: f32,
    #[serde(default = "default_md_char_scale")]
    pub md_paragraph_spacing_default: f32,
    /// Which ACP harnesses that have a native sibling are offered for selection, by harness id.
    ///
    /// Empty by default, and empty is what a settings file written before this existed reads as,
    /// so **off** is both the default and the answer for every older blob. The native wire is the
    /// better one (`D95`: no adapter process, no npm dependency, and three facts no ACP adapter
    /// states), so the second id for the same tool is opt-in rather than a second row every start
    /// menu has to explain.
    ///
    /// A set rather than one flag per harness because which pairs exist is the library's answer,
    /// not this layer's — see [`crate::state::WorkbenchState::acp_sibling_gated`]. An id in here
    /// naming a harness this build no longer lists simply matches nothing.
    #[serde(default)]
    pub acp_enabled: BTreeSet<String>,
    /// The harness entries no agent dialog offers, as `(harness id, entry name)`. An empty name is
    /// the default entry. Every surface that offers a harness reads it through one filter,
    /// [`crate::state::WorkbenchState::offered_entries`].
    #[serde(default)]
    pub hidden_harnesses: BTreeSet<(String, String)>,
    /// The theme each web editor wears, pinned per kind; `Auto` follows the window.
    #[serde(default)]
    pub excalidraw_theme: crate::state::web_panel::WebTheme,
    #[serde(default)]
    pub drawio_theme: crate::state::web_panel::WebTheme,
    /// The diagram viewer's preferences (quality override, palette, motion, chart theme).
    #[serde(default)]
    pub archify: crate::state::archify::ArchifySettings,
    /// The cell documents' preferences: notebooks and runbooks (`state::cells`).
    #[serde(default)]
    pub cells: crate::state::cells::CellsSettings,
    /// Whether the Tools dialog reads the clipboard when it opens and offers the section the text
    /// on it looks like (`state/devtools.rs`). On by default; the dialog's own Smart section is
    /// where it is switched off.
    #[serde(default = "default_true")]
    pub devtools_clipboard: bool,
    /// `Enable experimental settings` — what [`Tier::Experimental`] features ask. Off by default,
    /// and off is what a blob written before the switch existed reads as.
    #[serde(default)]
    pub experimental: bool,
    /// `Enable dev settings` — what [`Tier::Dev`] features ask. Off by default, like the one above.
    #[serde(default)]
    pub dev_settings: bool,
}

impl UiSettings {
    /// Whether a feature of this tier is offered — its sections, rail modes and menu rows drawn.
    pub fn offers(&self, tier: Tier) -> bool {
        match tier {
            Tier::Stable => true,
            Tier::Experimental => self.experimental,
            Tier::Dev => self.dev_settings,
        }
    }
}

fn default_md_char_scale() -> f32 {
    1.0
}

pub(crate) fn default_true() -> bool {
    true
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            search_engine: crate::state::browser::SearchEngine::default(),
            settings_size: None,
            browser_persist: true,
            explorer_preview: true,
            explorer_hidden: false,
            explorer_sections: BTreeMap::new(),
            capture_enabled: true,
            rail_projects: true,
            hidden_modes: Vec::new(),
            markdown_open: MarkdownOpen::Preview,
            terminal_close: TabClose::Close,
            agent_terminal_close: TabClose::Close,
            agent_chat_close: TabClose::Hide,
            vim_mode: false,
            show_cache_ring: false,
            last_connection: None,
            teams_algo: Algo::default(),
            md_minimap: true,
            md_minimap_side: crate::theme::MdMinimapSide::default(),
            md_width: crate::theme::MdWidth::default(),
            md_density: crate::theme::MdDensity::default(),
            md_char_scale_default: 1.0,
            md_text_shade_default: crate::state::editor::TextShade::default(),
            md_line_spacing_default: 1.0,
            md_paragraph_spacing_default: 1.0,
            acp_enabled: BTreeSet::new(),
            hidden_harnesses: BTreeSet::new(),
            excalidraw_theme: Default::default(),
            drawio_theme: Default::default(),
            archify: Default::default(),
            cells: Default::default(),
            devtools_clipboard: true,
            experimental: false,
            dev_settings: false,
        }
    }
}

/// Where a login has got to. A modal shows exactly one of these at a time, and the user can
/// leave any of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginStep {
    /// The form of one harness entry ([`HarnessForm`]): which harness, its name, and the command
    /// that starts it. Nothing has been started, so leaving costs nothing.
    Choosing {
        /// The harness id picked, or none while the user has not chosen.
        agent_type: Option<String>,
    },
    /// `BeginHarnessLogin` is on its way to the host and nothing has answered yet — a first
    /// login past the picker, or a re-authentication that skips the picker entirely. Without
    /// this step the picker (or nothing at all) sat on screen until `HarnessLoginStarted`
    /// arrived, which read as the button having done nothing.
    Starting { agent_type: String },
    /// The harness's own login is running in this pane. Leaving abandons it, which is what
    /// the abort button does and is always safe — an unfinished sign-in leaves the account's
    /// home without a login, and nothing else.
    Running { pane: PaneId },
    /// A device-code sign-in (`BeginDeviceLogin`) is waiting on the person: open this page and
    /// type this code. No pane — the host waits on the harness, and the outcome moves this to
    /// `Done` the way a pane's exit does. Leaving only stops drawing it.
    DeviceCode {
        agent_type: String,
        verification_url: String,
        user_code: String,
    },
    /// It ended. `signed_in` is whether the account's home came out of it signed in; `message`
    /// says which harness, or why not.
    Done { signed_in: bool, message: String },
}

/// What the Harnesses page knows about the ACP registry: only ever what the host last answered.
#[derive(Clone, Debug, Default)]
pub struct AcpRegistryView {
    /// A check is running; the button is dimmed.
    pub checking: bool,
    /// The last check's rows. `None` until a check answers.
    pub agents: Option<Vec<kubiq_proto::messages::AcpRegistryAgent>>,
    /// Why the list is a cached copy, or why there is none.
    pub note: Option<String>,
    /// Agents whose adapter install is running.
    pub installing: HashSet<String>,
    /// The last install's outcome per agent: whether it worked, and its output's tail.
    pub installed: HashMap<String, (bool, String)>,
    /// The rows with nothing usable here (not found, downloadable, via a runner) are listed, not
    /// only counted.
    pub show_more: bool,
}

/// What the harness entry form is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarnessForm {
    /// Add an entry. `named` says which kind: one with a name and a configuration of its own, or
    /// the harness's one default entry.
    Add { named: bool },
    /// Edit the entry [`LoginState::account`] names. The harness is fixed.
    Edit,
}

/// The harness entry page: the form that adds or edits one entry, and the sign-in it starts, with
/// how far that has got.
#[derive(Clone, Debug)]
pub struct LoginState {
    /// The entry's name. Empty is the harness's default entry (`D300`). On an added entry it is
    /// read from the field when the sign-in starts, and kept so the outcome can name it.
    pub account: String,
    pub step: LoginStep,
    /// URLs the running login's own output has printed, oldest first and capped at
    /// [`MAX_LOGIN_LINKS`]. Offered as buttons below the terminal, because a terminal is a
    /// poor place to click text — the bytes themselves are untouched.
    pub links: Vec<String>,
    /// What the form on the first step is for.
    pub form: HarnessForm,
    /// What `CheckAgentCommand` last answered: whether it ran, and the line to print under the
    /// field. Cleared whenever the harness changes, because the answer was about the old one.
    pub command_check: Option<(bool, String)>,
}

/// Where a connect flow has got to. One at a time, and the user can leave any of them —
/// leaving sends `CancelConnect`, and a flow that stored no token left nothing behind.
///
/// Mirrors [`ConnectStage`](kubiq_proto::connectors::ConnectStage), plus the form that the wire
/// never sees and the result. A stage that asks for a token has no step: the form holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectStep {
    /// The provider cards, then the form of the picked one. Nothing has been sent, so leaving
    /// costs nothing.
    Choosing {
        /// The provider picked, or none while the cards are up.
        provider: Option<ProviderId>,
        /// The way in that the user picked. `None` is the first one that works.
        auth: Option<AuthKind>,
    },
    /// `BeginConnect` is on its way and nothing has answered yet. Without this step the picker
    /// sat on screen until the first stage arrived, which read as the button having done nothing.
    Starting,
    /// [`ConnectStage::Opening`](kubiq_proto::connectors::ConnectStage::Opening).
    Opening,
    /// The user types `user_code` at `verification_url`. `expires_in` is seconds.
    DeviceCode {
        user_code: String,
        verification_url: String,
        expires_in: u64,
    },
    /// The browser has been sent to `url`, and the loopback listener is bound on `port`.
    AwaitingCallback { port: u16, url: String },
    /// Trading a code, or a pasted token, for an identity.
    Exchanging,
    /// Stopped on a certificate; the confirmation modal is up, or on its way.
    AwaitingCertificate,
    /// The token is stored and the connection exists. The page shows what the account can reach.
    Connected { connection: ConnectionId },
}

/// Which application a connect flow is to authenticate as.
///
/// Asked only for a way in that opens a browser. A registration on an own server knows its address,
/// so picking one answers that row too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectApp {
    /// The application this build ships. Offered only where the host says there is one.
    Bundled,
    /// One of the user's own registrations.
    Registration(OauthAppId),
    /// Neither: the application id is typed on the form.
    Instance,
}

/// The connect page: which flow is running, and what it is for.
#[derive(Clone, Debug)]
pub struct ConnectState {
    /// Minted here, and the only thing that lets a late stage be told from the flow on screen —
    /// anything naming another id is discarded rather than drawn.
    pub connect_id: ConnectId,
    pub provider: ProviderId,
    /// *Own server*, for a provider that has a cloud and servers.
    pub own_server: bool,
    /// Which application a browser flow authenticates as.
    pub app: ConnectApp,
    /// Whether the application picker's list is down.
    pub app_open: bool,
    /// The Entra connection picked for [`AuthKind::Entra`], which signs the new connection in.
    pub via: Option<ConnectionId>,
    /// Whether the Entra connection picker's list is down.
    pub via_open: bool,
    /// The way in that the running flow uses.
    pub auth: Option<AuthKind>,
    /// The token of this flow went out. A flow that asks again did not take it.
    pub token_sent: bool,
    /// The connection that *Reconnect* was pressed on. The flow renews it.
    pub replaces: Option<ConnectionId>,
    /// The name the page last suggested. A name that is not this one is the user's.
    pub auto_name: String,
    /// The typed token belongs to another place, and leaves with the next frame.
    pub forget_token: bool,
    /// The same for the address and the client id.
    pub forget_address: bool,
    /// The server that the address named when the token was typed.
    pub token_for: Option<String>,
    /// What is wrong, by row.
    pub faults: crate::state::connect::ConnectFaults,
    /// An edition's flow (`ext::connector`), picked in place of an [`AuthKind`].
    pub ext: Option<crate::ext::SlotId>,
    /// The form that sent the user here for a sign-in, to go back to with it.
    pub returns: Option<ConnectReturn>,
    /// The page opened again for [`Self::returns`]: with the next frame the fields hold this
    /// address and nothing else.
    pub start_at: Option<String>,
    pub step: ConnectStep,
}

/// A form that waits for a sign-in made elsewhere: its provider, and the address typed there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectReturn {
    pub provider: ProviderId,
    pub address: String,
}

impl ConnectState {
    /// The page on its first step.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            connect_id: ConnectId::generate(),
            provider: ProviderId::Github,
            own_server: false,
            app: ConnectApp::Instance,
            app_open: false,
            via: None,
            via_open: false,
            auth: None,
            token_sent: false,
            replaces: None,
            auto_name: String::new(),
            forget_token: false,
            forget_address: false,
            token_for: None,
            faults: Default::default(),
            ext: None,
            returns: None,
            start_at: None,
            step: ConnectStep::Choosing {
                provider: None,
                auth: None,
            },
        }
    }

    /// Back to the form after a flow, with every value it had.
    pub fn back_to_form(&mut self) {
        self.step = ConnectStep::Choosing {
            provider: Some(self.provider),
            auth: self.auth,
        };
    }
}

/// The application-registration form, while it is up.
///
/// The four fields it draws are the connect modal's own inputs — the two modals occlude the
/// settings page that raises them, so neither can be on screen while the other is, and a fifth
/// buffer for the same four questions is a buffer that goes stale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppForm {
    /// The registration being rewritten, or `None` for one being created. The host mints the id,
    /// so a form the user abandoned leaves nothing behind.
    pub id: Option<OauthAppId>,
    pub provider: ProviderId,
    /// Whether the provider picker's list is down.
    pub open: bool,
}

/// A client secret typed into the form for a registration that did not exist yet.
///
/// The id is the host's to mint, so there is nothing to file a secret under until the written
/// record comes back. This is what the interface holds in the meantime, matched against the next
/// settings broadcast by the two fields the user just typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSecret {
    pub name: String,
    pub client_id: String,
    pub secret: Secret,
}

/// The last **Check** of the app-registration page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCheck {
    /// What the answer is matched against.
    pub check: kubiq_proto::ids::ConnectId,
    /// A hash of the values that were checked. The answer is drawn only while the form holds the
    /// same ones. A hash, because one of the values is a secret.
    pub of: u64,
    /// `None` is a check that runs now.
    pub rows: Option<Vec<kubiq_proto::providers::Reach>>,
}

/// A drag of a settings dialog's corner: where the pointer went down, and the size it was then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogDrag {
    pub from: (f32, f32),
    pub size: (f32, f32),
}

impl PendingSecret {
    /// The registration this secret was meant for, in a list the host has since sent back.
    pub fn matches(&self, app: &OauthApp) -> bool {
        app.name == self.name && app.client_id == self.client_id
    }
}

/// One MCP sign-in that is running (`D248`), drawn as a small panel on the MCP servers page.
///
/// The `flow` id is what every stage is matched against, the connector flow's discipline: a stage
/// of a flow the user has closed changes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpSignInFlow {
    pub flow: McpSignInId,
    pub server: String,
    /// The layer the server was looked up in.
    pub scope: Option<ProjectId>,
    pub stage: McpSignInStage,
    /// Set when the host waits for the browser.
    pub url: Option<String>,
    /// Set when the flow ended with `Failed`. The panel stays until the user closes it.
    pub error: Option<String>,
}

/// A certificate a running flow stopped on, held until the user answers.
///
/// The `connect_id` is carried so the answer goes back to the flow that asked, and the `sha256`
/// sent back is the one out of `cert` — never one recomputed here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertPrompt {
    pub connect_id: ConnectId,
    pub origin: String,
    pub cert: CertInfo,
}

/// The API-provider form, while one is up.
///
/// It carries only what is chosen rather than what is typed: the name, the base URL, the key and
/// the two model ids are read out of their fields at save time, the way [`AppForm`] reads its
/// four. A picked model is typed too, in the end — the picker writes the id into the field it sits
/// beside — so there is nothing here to keep in step with it. **No key is ever held here**: the
/// field is the only place one exists, and it is cleared when the form closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiProviderForm {
    /// The provider being rewritten, or `None` for one being added. The host mints the id, so an
    /// abandoned form leaves nothing behind — and a form with no id has no models to offer, which
    /// is why an add asks no model question at all.
    pub id: Option<AiProviderId>,
    pub kind: AiProviderKind,
    /// Which of the two model pickers has its list down, if either. Held here because a picker
    /// over a modal draws its own layer and the modal is redrawn from state on every frame — the
    /// same reason [`AppForm::open`] is a field.
    pub open: Option<ModelRole>,
}

/// How an SSH profile authenticates, as a closed choice with nothing hanging off it.
///
/// [`SshAuth`] carries the key's path and the host-derived `has_*` flag; a form must not, because
/// the path is a box the user types in and the flag is the host's answer. So the form holds only
/// which of the four was picked, and [`crate::app::AppState::save_ssh_form`] rebuilds the wire
/// variant from that plus the boxes beside it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SshMethod {
    #[default]
    Agent,
    KeyFile,
    Password,
    ConfigAlias,
}

impl SshMethod {
    pub const ALL: [SshMethod; 4] = [
        SshMethod::Agent,
        SshMethod::KeyFile,
        SshMethod::Password,
        SshMethod::ConfigAlias,
    ];

    /// What the pill says. Named for what the user has to supply, not for the protocol's word.
    pub fn label(self) -> &'static str {
        match self {
            SshMethod::Agent => "Agent",
            SshMethod::KeyFile => "Key file",
            SshMethod::Password => "Password",
            SshMethod::ConfigAlias => "ssh config alias",
        }
    }

    /// A stable slug for an element id. Never shown.
    pub fn code(self) -> &'static str {
        match self {
            SshMethod::Agent => "agent",
            SshMethod::KeyFile => "key-file",
            SshMethod::Password => "password",
            SshMethod::ConfigAlias => "config-alias",
        }
    }

    /// Whether this method can have a passphrase or a password filed against it at all — the
    /// same question [`SshAuth::takes_secret`] answers on the wire variant.
    pub fn takes_secret(self) -> bool {
        matches!(self, SshMethod::KeyFile | SshMethod::Password)
    }

    /// What the secret box is called, where there is one.
    pub fn secret_label(self) -> &'static str {
        match self {
            SshMethod::KeyFile => "Passphrase",
            _ => "Password",
        }
    }

    /// Which method a stored record uses.
    pub fn of(auth: &SshAuth) -> Self {
        match auth {
            SshAuth::Agent => SshMethod::Agent,
            SshAuth::KeyFile { .. } => SshMethod::KeyFile,
            SshAuth::Password { .. } => SshMethod::Password,
            SshAuth::ConfigAlias => SshMethod::ConfigAlias,
        }
    }
}

/// The SSH-profile form, while one is up.
///
/// It carries only what is *chosen* — which record is being rewritten and which of the four
/// methods is lit — the same discipline [`AiProviderForm`] keeps. The name, the address, the
/// port, the user, the key path and the secret are read out of their boxes at save time, and
/// **no secret is ever held here**: the field is the only place one exists, and it is emptied
/// when the form closes and again when it saves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SshProfileForm {
    /// The profile being rewritten, or `None` for one being added. Unlike a provider's, the id
    /// for an add is minted here rather than by the host — see [`SshProfileId`] — but not until
    /// the form is saved, so an abandoned form still leaves nothing behind.
    pub id: Option<SshProfileId>,
    pub method: SshMethod,
    /// The "Enable terminal" box; the initial command is drawn only while it is ticked.
    pub terminal: bool,
}

/// The provider test, while its modal is up: which provider is being checked, and what the host
/// has said so far.
///
/// The answer arrives as chunks, so the modal shows a first token instead of a spinner — which is
/// the whole point of the subject. `suggest_id` is what tells a chunk for the run on screen from
/// one for a run the user has already restarted, and nothing naming another id is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiTest {
    pub provider_id: AiProviderId,
    /// The provider's name, kept so the title reads right even if the list is redrawn under it.
    pub name: String,
    /// Whether the provider configured a smart model at all. Kept so the Smart pill can be
    /// offered dead rather than dropped — a row that vanishes reads as gone, not as unset.
    pub has_smart: bool,
    pub role: ModelRole,
    /// The request in flight, or `None` before the first run and after one ends.
    pub suggest_id: Option<SuggestId>,
    /// What has arrived so far: every chunk concatenated, replaced by the final text when the
    /// whole answer lands. Cleared when a run starts, because a rerun is a new answer.
    pub answer: String,
    /// Whether the answer is complete. What turns the "waiting" note off for a backend that
    /// streamed nothing and simply answered.
    pub done: bool,
    /// Why the check failed, in the host's words. Chunks already drawn are discarded with it —
    /// a partial answer to a failed request is not an answer.
    pub error: Option<String>,
}

/// The feedback section's connection test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedbackTest {
    /// Asked, not answered.
    Running,
    /// What the host found.
    Done(FeedbackTestResult),
}

/// The list of spaces, as the two Spaces sections show it.
#[derive(Clone, Debug, Default)]
pub struct SpacesPage {
    /// The last answer. `None` until it came.
    pub listed: Option<Result<Vec<Listed>, String>>,
    /// The project whose own spaces are on the list.
    pub project: Option<ProjectId>,
    pub loading: bool,
    /// The path of the space whose manifest is in view.
    pub expanded: Option<String>,
}

impl SpacesPage {
    /// Take the answer for `project`. One for another project came too late.
    pub fn take(&mut self, project: Option<ProjectId>, result: Result<WorkReply, String>) {
        if self.project != project {
            return;
        }
        self.loading = false;
        self.listed = Some(match result {
            Ok(WorkReply::List { spaces }) => Ok(spaces),
            Ok(_) => Err("The host gave an answer of another kind.".into()),
            Err(why) => Err(why),
        });
    }
}

/// The settings overlay, and the values it is showing.
#[derive(Clone, Debug, Default)]
pub struct SettingsState {
    pub open: bool,
    /// The list that the Spaces sections show.
    pub spaces: SpacesPage,
    pub nav: SettingsSection,
    /// What the overlay's search box holds — the nav lists only the sections it matches
    /// ([`crate::ext::settings::SettingsSectionSpec::matches`]). Kept across opens, because the
    /// box still shows it.
    pub filter: String,
    /// The same, for the project dialog's search box.
    pub project_filter: String,
    pub ui: UiSettings,
    /// The Host layer's own record. Owned and parsed by the host — this is only ever what the
    /// host last said it held, or the default while nothing has answered yet.
    pub host: HostSettings,
    /// The accounts the host holds. References only — an id and the harnesses it covers — and
    /// only ever what the host last said, like `host` above.
    pub accounts: Vec<AccountInfo>,
    /// The saved setups the host holds — a harness plus the identity, model and mode to start it
    /// with. References only, like `accounts`, and only ever what the host last said.
    ///
    /// **The global ones only.** A definition written inside a project is visible only there, so it
    /// is held separately in [`Self::project_definitions`] rather than filtered out of this list at
    /// every read: this field is what the app-wide settings screen lists and what every surface
    /// with no project in hand offers, and both are right without knowing scoping exists.
    pub definitions: Vec<AgentDefinition>,
    /// The project-scoped setups, every project's in one list, each carrying its own
    /// [`AgentDefinition::project`]. Read through [`Self::definitions_in`], never directly — a surface
    /// that means "the definitions on offer here" wants the global ones too.
    pub project_definitions: Vec<AgentDefinition>,
    /// What each project says about inheriting the globals, keyed by project: the two fields of
    /// its record, `definitions_use_global` and `definitions_allowed`.
    ///
    /// **A mirror of the catalogue, not a second truth.** The record is the host's; this is the
    /// projection [`Self::definitions_in`] needs, kept here because that question is answered
    /// from `SettingsState` alone and the catalogue lives in a gpui global no plain method can
    /// read. Written only where a `ProjectList`, `ProjectAdded` or `ProjectChanged` arrives.
    ///
    /// A project with no entry — one this window has not heard about yet — is on the globals,
    /// which is the record's own default.
    pub definition_scopes: HashMap<ProjectId, DefinitionScope>,
    /// The definition form, while one is up. The same form the New agent modal is drawn from — a
    /// definition is a saved answer to the same questions — with the name read out of its field at
    /// save time, the way the login modal reads its own.
    pub definition_form: Option<crate::state::new_agent::NewAgentForm>,
    /// The definition that the page of the Kubiq agent draws (`D345`), out of the host's list. The
    /// next frame opens the form on it, because the fields of the form need the window.
    pub kubiq_found: Option<kubiq_proto::messages::AgentDefinition>,
    /// That page saved its form or reset it: the next list replaces what the form holds, and the
    /// page then shows this sentence.
    pub kubiq_written: Option<&'static str>,
    /// The skills and MCP servers catalog: the application's layer, each project's, and the
    /// modals its pages raise. Each layer is only ever what the host last said it held.
    pub catalog: crate::state::catalog::CatalogState,
    /// The login modal, while one is up.
    pub login: Option<LoginState>,
    /// The providers this build ships an application for, as the host last said. Empty until it
    /// answers, which reads correctly: a flow offers a "Default" only where there is one.
    pub bundled: Vec<ProviderId>,
    /// The application-registration form, while one is up.
    pub app_form: Option<AppForm>,
    pub app_check: Option<AppCheck>,
    /// The corner drag that resizes a settings dialog, while one runs.
    pub dialog_drag: Option<DialogDrag>,
    /// A secret waiting for the registration it belongs to to come back with an id.
    pub pending_secret: Option<PendingSecret>,
    /// The connect modal, while a flow is running. There is no list of connections beside it:
    /// those ride `host.connections`, which the host owns.
    pub connect: Option<ConnectState>,
    /// The latest sign-in state the host reported for each remote MCP server, by the catalog
    /// layer that defines it and its id: a project may define a server with an application
    /// server's id.
    pub mcp_auth: HashMap<(Option<ProjectId>, String), McpAuthStatus>,
    /// The MCP sign-in that is running, if any.
    pub mcp_signin: Option<McpSignInFlow>,
    /// The certificate a flow is waiting on. It interrupts a running flow instead of being raised
    /// from the list.
    pub cert: Option<CertPrompt>,
    /// What `CheckHarnessLogin` last answered for a harness on an account, keyed
    /// `(agent_type, account)`. An absent entry means never checked, not `Missing` — those
    /// read differently. Pruned whenever `Accounts` arrives, so a renamed or deleted pair
    /// cannot linger here.
    pub statuses: HashMap<(String, String), LoginStatus>,
    /// What the host last said about one connection's token, keyed by id.
    ///
    /// A map rather than a field on the record, because the records themselves ride
    /// `host.connections` — which the host owns — and a status is an answer *about* a record
    /// rather than part of it. Absent means never asked, which reads differently from `Missing`.
    /// Whether an instance has a pinned certificate is not here at all: it is
    /// `host.trusted_certs` matched by origin, and deriving it keeps one truth.
    pub connection_status: HashMap<ConnectionId, LoginStatus>,
    /// What the last check of each connection could reach. `None` is a check that runs now, and
    /// an absent row was never checked by this window.
    pub reach: HashMap<ConnectionId, Option<Vec<kubiq_proto::providers::Reach>>>,
    /// The `kubiq` command's shortcut, as the host last reported it. Absent until it answers.
    pub cli: Option<CliShortcut>,
    /// The file manager's *Open in Kubiq* entries, as the host last reported them. Absent until it
    /// answers.
    pub shell: Option<ShellIntegration>,
    /// What the host last said about assistance. Absent until it answers — see [`AssistInfo`].
    pub assist: Option<AssistInfo>,
    /// The configured API providers, as the host last said, each with whether a key is filed
    /// under it. Its own list rather than `host.ai_providers`, because that field is host-mutated
    /// — the interface changes providers through the four provider messages and never through
    /// `SetSettings` — and because `has_key` is an answer *about* a record rather than part of
    /// one, the same split `connection_status` makes.
    pub ai_providers: Vec<AiProviderInfo>,
    /// The model list each provider last answered with, keyed by provider. Absent means never
    /// listed, which the form says out loud rather than drawing an empty picker.
    pub ai_models: HashMap<AiProviderId, AiModelList>,
    /// The add-or-edit provider form, while one is up.
    pub ai_form: Option<AiProviderForm>,
    /// The provider test, while its modal is up.
    pub ai_test: Option<AiTest>,
    /// The add-or-edit SSH profile form, while one is up. The records themselves ride
    /// `host.ssh_profiles`, which this half owns and writes back whole.
    pub ssh_form: Option<SshProfileForm>,
    /// What the last `--list` said for each ssh-carrier saved host, keyed by
    /// [`kubiq_proto::settings::SavedRemoteHost::id`]. Absent means never asked, which the section
    /// says out loud rather than drawing an empty row list — the same rule [`Self::ai_models`]
    /// follows.
    pub drones: HashMap<String, Vec<DroneState>>,
    /// Saved host ids with a refresh or a stop in flight. A row's own buttons are dimmed while its
    /// id is here, so a second click while one is running cannot race it.
    pub drones_busy: HashSet<String>,
    /// Why the last refresh or stop for a saved host failed, in `ssh`'s or the drone's own words.
    /// Cleared the next time that host's refresh starts.
    pub drones_error: HashMap<String, String>,
    /// SSH profile ids with a Check in flight, keyed by [`SshProfile::id`] rather than by
    /// [`kubiq_proto::settings::SavedRemoteHost::id`] the way [`Self::drones_busy`] is: a Check
    /// asks a *profile*, in the connect modal's picker as much as in a saved host's own section,
    /// and a profile is what both places share. A row's Check button is dimmed while its id is
    /// here, on [`Self::drones_busy`]'s own footing.
    pub ssh_check_busy: HashSet<SshProfileId>,
    /// The last Check for each profile: `Ok` is what [`crate::app::ssh_connect::check_host`]
    /// answered, `Err` is its `ConnectFailure` already rendered to a sentence — the same split
    /// [`Self::drones_error`] would be if it kept its `Ok` case instead of dropping it. Absent
    /// means never checked in this window.
    pub ssh_checks: HashMap<SshProfileId, Result<HostCheck, String>>,
    /// Whether the Hosts section's dropdown list is down.
    pub host_picker_open: bool,
    /// Which tab the Remote section shows.
    pub remote_tab: RemoteTab,
    /// The open drill-in editor's chrome.
    pub detail: DetailState,
    /// The list row whose inline delete question is up (`ui::kit::row_delete_confirm`), by a key
    /// the row chooses. One at a time: asking on another row drops the first.
    pub row_confirm: Option<String>,
    /// Addresses a reconnect started from the Hosts section most recently failed to reach —
    /// see [`crate::app::hosts::host_menu_rows`]'s `failed` parameter. An address leaves this set
    /// the moment it attaches, so the dropdown never shows a stale failure for a host that is now
    /// up.
    pub failed_hosts: HashSet<String>,
    /// Reconnects still running for saved remote hosts, keyed by the keychain key
    /// (`host_secrets::key_for`). The socket dropped and the loop below owns the retries —
    /// manual `Reconnect` bumps the generation and dials at once, `Disconnect`/`Forget` removes
    /// the entry and every scheduled retry aborts on the missing key.
    pub reconnects: HashMap<String, ReconnectState>,
    /// What the host last refused — a rename, a delete, a sign-out — keyed by the section whose
    /// banner says it. A section reads and dismisses only its own key. All are cleared the next
    /// time the user acts: opens a dialog or starts a login. A refusal is an [`Status::Error`]
    /// notice; `ui::kit::banner` draws any kind.
    pub errors: HashMap<SettingsSection, Notice>,
    /// The ACP registry check on the Harnesses page.
    pub acp_registry: AcpRegistryView,
    /// The tool row being added or edited, in either tools panel. The four textboxes live on
    /// `AppState` — one set, shared by both panels, which never stand open together — and this
    /// carries the rest of the form: which list it writes, which row, and the two choices.
    pub tool_editor: Option<ToolEditor>,
    /// How much of each plan is left, keyed `(harness, account)` — the same key order
    /// [`Self::statuses`] uses, because both answer a question about one login rather than about
    /// an account or a harness alone. Absent means nothing has answered yet, which reads
    /// differently from a snapshot carrying no gauges: that one is a provider that was asked and
    /// named no limit.
    pub quotas: HashMap<(String, String), QuotaSnapshot>,
    /// Why the last read for `(harness, account)` could not be answered, in the host's words.
    /// Its own map rather than a field on the snapshot, so a failed refresh leaves the last good
    /// reading on screen beside the sentence saying the refresh failed.
    pub quota_errors: HashMap<(String, String), String>,
    /// Why the host could not read a harness, keyed by harness id: its command does not run, or its
    /// model list failed. A fact of the harness, so its entries share one.
    pub harness_errors: HashMap<String, String>,
    /// The harnesses the host is reading for [`Self::harness_errors`], so none is asked twice.
    pub harness_probing: HashSet<String>,
    /// What each ACP harness said it can do, keyed by harness id alone: an agent states this once,
    /// in its `initialize` answer, and every conversation behind the same harness hears the same
    /// thing — so unlike [`Self::quotas`] it is not a fact about a login.
    pub acp_capabilities: HashMap<String, AcpCapabilitiesRecord>,
    /// Which harnesses have been asked **on this visit**. An absent record and an unasked harness
    /// look the same in the map above and mean different things: the first is the host's honest
    /// "no handshake has happened", the second is a question nobody has put yet. Holding the asks
    /// separately is what keeps a surface from re-sending on every render.
    ///
    /// Cleared when a surface that shows the list is opened, deliberately: the answer genuinely
    /// changes — a conversation started since the page was last looked at is exactly what turns a
    /// "none has yet" into a record — and a set that persisted for the life of the process would
    /// leave that page stale until a restart. Once per visit, never once per frame.
    pub acp_asked: HashSet<String>,
    /// The `(harness, account)` pairs a quota read has been sent for and not yet answered, so a
    /// screen that polls (Control) or a start that repeats (four agents on one login) sends one
    /// `QueryQuota` for the pair, not one each. Removed when the answer or the error arrives.
    pub quota_asked: HashSet<(String, String)>,
    /// The feedback destination as the host last said it resolves: the effective URL, whether a
    /// key is set and its prefix — never the key. Absent until the Feedback section asks.
    pub feedback: Option<FeedbackSettings>,
    /// The Feedback section's connection test, from the click until the next change.
    pub feedback_test: Option<FeedbackTest>,
    /// A Save is in flight, for this field ([`FIELD_FEEDBACK_URL`] or [`FIELD_FEEDBACK_KEY`]).
    /// The host's answer without an error credits "Saved" to that field, and closes the key's
    /// edit only when the key was the one saved.
    pub feedback_save_pending: Option<&'static str>,
    /// Which tab the Harnesses section shows.
    pub harness_tab: HarnessTab,
    /// Which tab the Connectors section shows.
    pub connector_tab: ConnectorTab,
    /// The `(harness, entry)` pairs a Refresh was pressed for and has not answered yet.
    pub harness_refreshing: HashSet<(String, String)>,
    /// Whether the Assistance section's Suggestions picker has its list down.
    pub assist_picker_open: bool,
    /// The last result of one field's blur commit or add, keyed by the field: "Saved", or why the
    /// value was refused. Drawn as a `status_line` under that field.
    pub field_notices: HashMap<&'static str, Notice>,
    /// The secret whose masked edit field is open (`ui::kit::secret_row`), by its
    /// `FIELD_*` key. One at a time: a nav switch or Escape closes it.
    pub secret_edit: Option<&'static str>,
}

/// Which tools list a tool editor writes: the machine-wide rows, or one project's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ToolEditScope {
    /// The machine-wide rows in the Host settings layer.
    #[default]
    System,
    /// One project's own rows in its record.
    Project(ProjectId),
}

/// The tool row being added or edited. `id` is `None` for a row not yet saved; the textboxes
/// themselves live on `AppState` beside the other settings fields.
#[derive(Clone, Debug, Default)]
pub struct ToolEditor {
    pub scope: ToolEditScope,
    pub id: Option<ToolId>,
    /// The platforms picked, as [`kubiq_proto::tools::TOOL_PLATFORMS`] spells them. Empty runs
    /// everywhere.
    pub platforms: Vec<String>,
    pub wait_on_exit: bool,
    /// Keep the pane open only on a non-zero exit. Meaningless — and disabled in the editor —
    /// while `wait_on_exit` is set.
    pub wait_on_error: bool,
    /// Whether this tool is restricted to one run at a time. The host is what enforces it —
    /// see [`kubiq_proto::tools::ToolDef::single_instance`].
    pub single_instance: bool,
    /// Where this tool starts instead of the project's folder — an absolute path chosen through
    /// Kubiq's own folder picker (`crate::app::browse_tool_starting_folder`), never typed. `None`
    /// is unset: see [`kubiq_proto::tools::ToolDef::starting_folder`].
    pub starting_folder: Option<String>,
}

/// One saved host the interface is trying to get back to without being asked again.
///
/// Kept beside `failed_hosts` rather than on the `Bus`: the connection is gone, so there is no
/// `HostId` to key it by — only the saved entry it dials from. `generation` invalidates timers
/// a manual retry or a stop left behind: a scheduled wake for an older generation does nothing.
#[derive(Clone, Debug)]
pub struct ReconnectState {
    /// Attempts since the drop, starting at 0. The delay before the next one backs off from it.
    pub attempt: u32,
    /// What the last try said. Shown in the manager panel; empty before the first try.
    pub error: String,
    /// Bumped by every manual retry and every stop, so a timer scheduled earlier aborts instead
    /// of dialling twice.
    pub generation: u64,
    /// The saved host's key pin when the loop began. A timer-driven attempt that finds another
    /// one on the entry stops instead of dialling (`D228`).
    pub pin: Option<String>,
}

/// What one project says about inheriting the global agent definitions, off its record.
///
/// [`Self::default`] is the record's own default — every global on offer — so a project this
/// window has not heard about behaves exactly as it did before the setting existed.
#[derive(Clone, Debug)]
pub struct DefinitionScope {
    /// Every global is inherited. While this is `true`, `allowed` says nothing.
    pub use_global: bool,
    /// The ids of the globals inherited while `use_global` is `false`.
    pub allowed: Vec<String>,
    /// What the project does with its harness agent files (`D233`) — off by default.
    pub harness_agents: kubiq_proto::projects::HarnessAgents,
}

impl Default for DefinitionScope {
    fn default() -> Self {
        Self {
            use_global: true,
            allowed: Vec::new(),
            harness_agents: Default::default(),
        }
    }
}

impl SettingsState {
    /// Whether `account` names an entry of `agent_type` the host reported, signed in or not. The
    /// default entry (an empty name) always is one.
    pub fn is_entry(&self, agent_type: &str, account: &str) -> bool {
        account.is_empty()
            || self.accounts.iter().any(|info| {
                info.id == account
                    && (info.harnesses.iter().any(|id| id == agent_type)
                        || info.logged_in.iter().any(|id| id == agent_type))
            })
    }

    /// Whether the host lists the named entry `(agent_type, account)` as signed in.
    pub fn is_logged_in(&self, agent_type: &str, account: &str) -> bool {
        self.accounts
            .iter()
            .any(|info| info.id == account && info.logged_in.iter().any(|id| id == agent_type))
    }

    /// The accounts that can run `agent_type`, for a picker that must not offer an entry which
    /// would start the harness logged out.
    pub fn accounts_for(&self, agent_type: &str) -> Vec<&AccountInfo> {
        self.accounts
            .iter()
            .filter(|account| account.logged_in.iter().any(|id| id == agent_type))
            .collect()
    }

    /// What `project` says about inheriting the globals, which is the record's default for a
    /// project this window has not heard about yet.
    pub fn definition_scope(&self, project: ProjectId) -> DefinitionScope {
        self.definition_scopes
            .get(&project)
            .cloned()
            .unwrap_or_default()
    }

    /// The definitions on offer inside `project`: that project's own first, then every global one
    /// it inherits and does not shadow by name.
    ///
    /// `None` — a surface with no project in hand — is the global list alone, which is what the
    /// app-wide settings screen draws and what every start outside a project sees. This is the
    /// interface's copy of the rule the host resolves a run by, so a name means the same thing
    /// in the picker as it does at launch.
    ///
    /// **Which globals are inherited is the project's answer**, not a constant: a project whose
    /// record has `definitions_use_global` off inherits only the ids on its
    /// `definitions_allowed`. The project's own definitions are in scope either way — narrowing
    /// the inheritance never takes away a setup the project wrote itself.
    pub fn definitions_in(&self, project: Option<ProjectId>) -> Vec<AgentDefinition> {
        let Some(project) = project else {
            return self.definitions.clone();
        };
        let scope = self.definition_scope(project);
        let scoped: Vec<AgentDefinition> = self
            .project_definitions
            .iter()
            .filter(|it| it.project == Some(project))
            .cloned()
            .collect();
        let mut offered = scoped.clone();
        offered.extend(
            self.definitions
                .iter()
                .filter(|global| {
                    scope.use_global || scope.allowed.iter().any(|id| id == &global.id)
                })
                .filter(|global| !scoped.iter().any(|it| it.id == global.id))
                .cloned(),
        );
        offered
    }

    /// The definitions a run may actually start from inside `project`: [`Self::definitions_in`]
    /// without the ones the user switched off.
    ///
    /// A disabled definition is still listed and still editable on the settings screens — it is
    /// simply not offered anywhere a run begins ([`AgentDefinition::disabled`]), which is why the
    /// filter lives here rather than in `definitions_in`: the two questions have different
    /// answers, and a screen that lists setups must keep showing the switched-off one.
    ///
    /// A harness agent ([`AgentDefinition::local`]) is offered while its project lists them
    /// (`D233`) — read from the mirrored flag, so a tick turned off hides them before the host's
    /// next list arrives. The host composes it like a stored project definition and checks it the
    /// same way (`D230`).
    pub fn startable_definitions_in(&self, project: Option<ProjectId>) -> Vec<AgentDefinition> {
        let lists_local =
            project.is_some_and(|project| self.definition_scope(project).harness_agents.show);
        self.definitions_in(project)
            .into_iter()
            .filter(|it| !it.disabled && (it.local.is_none() || lists_local))
            .collect()
    }

    /// A name the copy of `id` can be filed under, in `scope`: `<id> copy`, then `<id> copy 2`.
    ///
    /// The host refuses a clone onto a name already taken — a clone never overwrites a saved
    /// setup — so the interface picks a free one rather than sending a name it can already see
    /// will be rejected. Read against the scope the copy lands in, because the two scopes are
    /// separate namespaces.
    pub fn free_definition_name(&self, id: &str, scope: Option<ProjectId>) -> String {
        let taken: Vec<&str> = match scope {
            None => self.definitions.iter().map(|it| it.id.as_str()).collect(),
            Some(project) => self
                .project_definitions
                .iter()
                .filter(|it| it.project == Some(project))
                .map(|it| it.id.as_str())
                .collect(),
        };
        let first = format!("{id} copy");
        if !taken.iter().any(|it| *it == first) {
            return first;
        }
        (2..)
            .map(|n| format!("{id} copy {n}"))
            .find(|name| !taken.iter().any(|it| it == name))
            .unwrap_or(first)
    }

    /// One configured provider by id, for a form, a test or a removal that holds only the id.
    /// Absent for a provider another window has since removed, which is what keeps a stale
    /// dialog from drawing a record that no longer exists.
    pub fn ai_provider(&self, id: AiProviderId) -> Option<&AiProviderInfo> {
        self.ai_providers.iter().find(|info| info.provider.id == id)
    }

    /// One SSH profile by id, for a form or a removal that holds only the id. Absent for a
    /// profile another window has since removed — the same guard [`Self::ai_provider`] gives.
    pub fn ssh_profile(&self, id: SshProfileId) -> Option<&SshProfile> {
        self.host.ssh_profiles.iter().find(|p| p.id == id)
    }
}

/// How long a drone has been running, at the granularity a row is read at rather than formatted
/// to the second: seconds under a minute, minutes under an hour, hours and minutes under a day,
/// days and hours beyond that. `now` is a parameter rather than [`std::time::SystemTime::now`]
/// read inside, so the row this feeds is a pure function of its inputs and provable without a
/// clock.
pub fn drone_uptime(started_at: u64, now: u64) -> String {
    let elapsed = now.saturating_sub(started_at);
    if elapsed < 60 {
        format!("{elapsed}s")
    } else if elapsed < 3600 {
        format!("{}m", elapsed / 60)
    } else if elapsed < 86_400 {
        format!("{}h {}m", elapsed / 3600, (elapsed % 3600) / 60)
    } else {
        format!("{}d {}h", elapsed / 86_400, (elapsed % 86_400) / 3600)
    }
}

/// Whether a listed drone's version differs from this build's own.
///
/// Version skew is expected, not exceptional — a managed drone outlives the Kubiq that deployed
/// it — and this is the one fact the Drones row needs to say so and name the remedy: stop,
/// redeploy, reattach. A drone is never hot-swapped under live panes.
pub fn drone_version_skew(remote_version: &str) -> bool {
    remote_version != env!("CARGO_PKG_VERSION")
}

/// What the interface knows about one login's plan, keyed the way the host answers.
impl SettingsState {
    /// What `section` last had refused, where anything.
    pub fn error(&self, section: SettingsSection) -> Option<&str> {
        self.errors.get(&section).map(|notice| notice.text.as_str())
    }

    /// The notice `section`'s banner draws, where one is up.
    pub fn notice(&self, section: SettingsSection) -> Option<&Notice> {
        self.errors.get(&section)
    }

    /// The snapshot last heard for `agent_type` on `account`, or `None` where nothing has
    /// answered. A caller draws nothing on `None` rather than a zero — a ring for a window
    /// nobody named is a wrong ring.
    pub fn quota(&self, agent_type: &str, account: &str) -> Option<&QuotaSnapshot> {
        self.quotas
            .get(&(agent_type.to_string(), account.to_string()))
    }

    /// Why the last read failed, where it did. Drawn as its sentence: the host writes it to be
    /// read, so nothing here rewords it.
    pub fn quota_error(&self, agent_type: &str, account: &str) -> Option<&str> {
        self.quota_errors
            .get(&(agent_type.to_string(), account.to_string()))
            .map(String::as_str)
    }

    /// What `agent_type` said it can do, where an ACP handshake on it has been seen. `None` is
    /// drawn as the sentence saying so — it is never an error.
    pub fn acp_capabilities(&self, agent_type: &str) -> Option<&AcpCapabilitiesRecord> {
        self.acp_capabilities.get(agent_type)
    }

    /// Whether the window has already put the question for `agent_type`. Asked lazily and once:
    /// the answer is a map lookup on the host, but a send per render is a send per frame.
    pub fn acp_asked(&self, agent_type: &str) -> bool {
        self.acp_asked.contains(agent_type)
    }
}

/// The one quota fact that arrives without the host being asked, shaped as a snapshot.
///
/// Claude's bridge pushes [`RateLimitRecord`] per conversation while a turn runs, which is the
/// only reading a window has before the host has cached anything. Mapping it here means the
/// footer draws one kind of thing — a snapshot — rather than branching on where the reading came
/// from. Deliberately tiny: the account-level snapshot is the real source, and this is what the
/// first turn shows until one arrives.
///
/// `None` where the record named no percentage at all, so the caller draws nothing.
pub fn snapshot_from_rate_limit(
    account: &str,
    agent_type: &str,
    record: &RateLimitRecord,
    as_of: i64,
) -> Option<QuotaSnapshot> {
    let gauges: Vec<QuotaGauge> = [
        (
            "5 hours",
            5 * 3_600,
            record.five_hour_pct,
            record.five_hour_resets_at,
        ),
        (
            "Week",
            7 * 86_400,
            record.seven_day_pct,
            record.seven_day_resets_at,
        ),
    ]
    .into_iter()
    .filter_map(|(label, secs, pct, resets_at)| {
        pct.map(|used_pct| QuotaGauge {
            label: label.to_string(),
            reading: QuotaReading::Window { used_pct },
            resets_at,
            window_secs: Some(secs),
            detail: None,
        })
    })
    .collect();

    (!gauges.is_empty()).then(|| QuotaSnapshot {
        account: account.to_string(),
        harness: agent_type.to_string(),
        plan: None,
        email: None,
        gauges,
        as_of,
    })
}

/// Whole days, hours or minutes between two timestamps, worded singular or plural: `3 days`,
/// `1 hour`, `12 minutes`. Kept to whole units — a fractional one nobody reads precisely.
///
/// Shared rather than private now that there is a second caller: [`describe_status`] words a
/// token's expiry with it and the provider form words a model list's age with it, and two callers
/// wording a duration two ways would be two vocabularies for one fact.
pub fn magnitude(diff_ms: i64) -> String {
    let diff_ms = diff_ms.abs();
    let minutes = diff_ms / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;

    if days >= 1 {
        format!("{days} day{}", if days == 1 { "" } else { "s" })
    } else if hours >= 1 {
        format!("{hours} hour{}", if hours == 1 { "" } else { "s" })
    } else if minutes >= 1 {
        format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
    } else {
        "a moment".to_string()
    }
}

/// How a [`LoginStatus`] reads on a harness entry's page, at `now_ms`: a status line, so a
/// sentence with a capital and a full stop.
pub fn describe_status(status: &LoginStatus, now_ms: i64) -> String {
    match status {
        LoginStatus::Valid { expires_at_ms } => {
            format!(
                "Valid \u{b7} expires in {}.",
                magnitude(expires_at_ms - now_ms)
            )
        }
        LoginStatus::Expired { expires_at_ms } => {
            format!("Expired {} ago.", magnitude(now_ms - expires_at_ms))
        }
        LoginStatus::Unknown => "Signed in \u{b7} no expiry recorded.".to_string(),
        LoginStatus::Missing => "Not signed in.".to_string(),
        LoginStatus::Unread => {
            "No sign-in found in its files. It may be in the system keychain.".to_string()
        }
    }
}

/// How much of the plan is left, as one sentence, at `now_ms`.
///
/// Beside [`describe_status`] for the reason that one is here: the footer's ring and the accounts
/// section are two surfaces for one fact, and two wordings of it would be two vocabularies. It
/// names the account because a window belongs to an identity rather than to the conversation
/// hovering over it, and it says how old the reading is rather than implying it is current.
///
/// `as_of` of zero means the reading came in on a turn rather than from a timed read — the push
/// carries no timestamp of its own, so it says where it came from instead of guessing an age.
///
/// Every window the provider stated is named, in the order it named them, because the ring draws
/// them all: a mark with two bands whose tooltip explains one leaves the other unreadable.
pub fn quota_tip(snapshot: &QuotaSnapshot, now_ms: i64) -> String {
    let who = if snapshot.account.is_empty() {
        "default account"
    } else {
        &snapshot.account
    };
    let mut tip = format!("{} \u{b7} {who}", snapshot.harness);

    let windows = snapshot.windows();
    if windows.is_empty() {
        tip.push_str(" \u{2014} no limit stated");
    }
    for (index, gauge) in windows.iter().enumerate() {
        tip.push_str(match index {
            0 => " \u{2014} ",
            _ => "; ",
        });
        tip.push_str(&format!("{}: {} used", gauge.label, gauge.reading.say()));
        if let Some(resets_at) = gauge.resets_at {
            let diff = resets_at * 1000 - now_ms;
            if diff >= 0 {
                tip.push_str(&format!(" \u{b7} resets in {}", magnitude(diff)));
            } else {
                tip.push_str(&format!(" \u{b7} reset {} ago", magnitude(diff)));
            }
        }
        if let Some(detail) = &gauge.detail {
            tip.push_str(&format!(" \u{b7} {detail}"));
        }
    }

    // A plan the provider never named is not drawn as a guess — no placeholder, no dash, nothing
    // where the sentence would otherwise have said what it does not know.
    if let Some(plan) = &snapshot.plan {
        tip.push_str(&format!(" \u{b7} plan {plan}"));
    }
    if snapshot.as_of > 0 {
        tip.push_str(&format!(
            " \u{b7} read {} ago",
            magnitude(now_ms - snapshot.as_of * 1000)
        ));
    }
    tip
}

/// Where a window stands against an even burn: the credit used against the share of the window
/// that has gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    /// Credit used, percent.
    pub used: f32,
    /// Share of the window elapsed, percent. Where the pace tick sits.
    pub elapsed: f32,
    /// Seconds to the reset.
    pub remaining_secs: i64,
    /// Seconds until the credit runs out at the average burn so far — only when that is before
    /// the reset, so only when over-consuming.
    pub runs_out_in_secs: Option<i64>,
}

impl Pace {
    /// Percent of credit still to spend over the rest of the window to end at exactly 100.
    pub fn left(&self) -> f32 {
        (100.0 - self.used).max(0.0)
    }

    /// Points the used share is ahead of the elapsed share; negative is behind.
    pub fn ahead(&self) -> f32 {
        self.used - self.elapsed
    }
}

/// The pace of one window at `now_ms`. `None` when the reset or the length is not known, or the
/// window has already reset (the reading is stale and says nothing about the next one).
pub fn pace(
    used_pct: u8,
    resets_at: Option<i64>,
    window_secs: Option<i64>,
    now_ms: i64,
) -> Option<Pace> {
    let window = window_secs.filter(|secs| *secs > 0)? as f64;
    let remaining = (resets_at? * 1000 - now_ms) as f64 / 1000.0;
    if remaining <= 0.0 {
        return None;
    }
    let elapsed_secs = (window - remaining).clamp(0.0, window);
    let elapsed = (elapsed_secs / window * 100.0) as f32;
    let used = f32::from(used_pct.min(100));

    // Average burn so far is used / elapsed time; credit hits 100 after (100 - used) more of it.
    let runs_out_in_secs = (used > elapsed && used > 0.0 && used < 100.0 && elapsed_secs > 0.0)
        .then(|| (100.0 - f64::from(used)) / (f64::from(used) / elapsed_secs))
        .filter(|secs| *secs < remaining)
        .map(|secs| secs.round() as i64);

    Some(Pace {
        used,
        elapsed,
        remaining_secs: remaining.round() as i64,
        runs_out_in_secs,
    })
}

/// A span of seconds as the pace sentences say it: `45 min`, `2 h 10 min`, `3 days`.
pub fn span(secs: i64) -> String {
    let minutes = (secs.max(0) + 30) / 60;
    if minutes < 60 {
        format!("{} min", minutes.max(1))
    } else if minutes < 48 * 60 {
        match minutes % 60 {
            0 => format!("{} h", minutes / 60),
            rest => format!("{} h {rest} min", minutes / 60),
        }
    } else {
        format!("{} days", minutes / (24 * 60))
    }
}

/// The pace of every window the ring draws, for a snapshot at `now_ms`, in the ring's order.
pub fn window_paces(snapshot: &QuotaSnapshot, now_ms: i64) -> Vec<Option<Pace>> {
    snapshot
        .windows()
        .into_iter()
        .take(2)
        .map(|gauge| {
            pace(
                gauge.reading.used_pct()?,
                gauge.resets_at,
                gauge.window_secs.map(|secs| secs as i64),
                now_ms,
            )
        })
        .collect()
}

/// [`quota_tip`] plus one pace line per window that has one: used, elapsed, what is left to spend
/// and whether the burn is ahead of or behind an even one — and, when it is ahead, when the
/// credit would run out at the rate so far, if that comes before the reset.
pub fn quota_ring_tip(snapshot: &QuotaSnapshot, now_ms: i64) -> String {
    let mut tip = quota_tip(snapshot, now_ms);
    for (gauge, pace) in snapshot
        .windows()
        .into_iter()
        .take(2)
        .zip(window_paces(snapshot, now_ms))
    {
        let Some(pace) = pace else { continue };
        let ahead = pace.ahead();
        let stance = if ahead.abs() < 0.5 {
            "on pace".to_string()
        } else if ahead > 0.0 {
            format!("{:.0} points ahead of pace", ahead)
        } else {
            format!("{:.0} points behind pace", -ahead)
        };
        tip.push_str(&format!(
            "\n{}: {:.0}% used, {:.0}% of the window elapsed \u{b7} {:.0}% left to spend by the \
             reset \u{b7} {stance}",
            gauge.label,
            pace.used,
            pace.elapsed,
            pace.left()
        ));
        if let Some(secs) = pace.runs_out_in_secs {
            tip.push_str(&format!(
                "\nAt this rate the credits run out in {}",
                span(secs)
            ));
        }
    }
    tip
}

/// How a [`ConnectError`] reads in the connect modal.
///
/// Here rather than in the drawing code so the wording is one testable place, the same reason
/// [`describe_status`] is. Every sentence says what happened, and names what the user can do
/// about it where there is anything.
pub fn connect_error_note(error: &ConnectError) -> String {
    match error {
        ConnectError::Denied => "The sign-in was declined in the browser.".to_string(),
        ConnectError::Expired => {
            "The code ran out before it was used. Starting again issues a new one.".to_string()
        }
        ConnectError::PortBusy => {
            "Port 47821 is in use, and it is the only port a browser flow can come back on — \
             close whatever holds it, or use a token instead."
                .to_string()
        }
        ConnectError::StateMismatch => {
            "The answer did not match what was sent. Nothing was exchanged and nothing stored; \
             start again."
                .to_string()
        }
        ConnectError::NoSecureStore => {
            "Connectors need a secure credential store, and this machine has none available — \
             Kubiq never writes a token to a plaintext file."
                .to_string()
        }
        ConnectError::BadInstance => {
            "That address is not a URL, or is not this product. Give the base URL of the \
             install, scheme included."
                .to_string()
        }
        ConnectError::NoApplication => {
            "No application is registered for this provider, so there is no browser flow to \
             open. Configure one below, or use a token."
                .to_string()
        }
        ConnectError::Tls(detail) => format!("The connection itself failed: {detail}"),
        ConnectError::Http(detail) => format!("The provider answered: {detail}"),
        ConnectError::NotRenewed(why) => why.clone(),
    }
}

/// Read a blob back, or nothing at all.
///
/// The schema is probed before anything else is trusted, so a blob from a newer build is discarded
/// whole rather than half-applied.
pub fn decode(blob: &str) -> Option<UiSettings> {
    #[derive(Deserialize)]
    struct JustTheSchema {
        schema: u32,
    }

    match serde_json::from_str::<JustTheSchema>(blob) {
        Ok(JustTheSchema { schema }) if schema == SCHEMA => {}
        Ok(JustTheSchema { schema }) => {
            tracing::debug!("discarding ui settings written for schema {schema}");
            return None;
        }
        Err(error) => {
            tracing::debug!("discarding unreadable ui settings: {error}");
            return None;
        }
    }

    serde_json::from_str(blob)
        .inspect_err(|error| tracing::debug!("discarding ui settings: {error}"))
        .ok()
}

/// Write one out. Infallible in practice; an unserialisable value becomes an empty blob, which
/// decodes to nothing and opens on defaults.
pub fn encode(value: &UiSettings) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pg_tool_folders_read_and_print_back() {
        let dirs =
            parse_pg_tool_dirs(" 16 = /usr/lib/postgresql/16/bin ;17=C:\\PG\\17\\bin;; ").unwrap();
        assert_eq!(
            dirs.get("16").map(String::as_str),
            Some("/usr/lib/postgresql/16/bin")
        );
        assert_eq!(dirs.get("17").map(String::as_str), Some("C:\\PG\\17\\bin"));
        assert_eq!(
            pg_tool_dirs_text(&dirs),
            "16=/usr/lib/postgresql/16/bin; 17=C:\\PG\\17\\bin"
        );
        assert!(parse_pg_tool_dirs("").unwrap().is_empty());
        assert!(parse_pg_tool_dirs("sixteen=/x").is_err());
        assert!(parse_pg_tool_dirs("16=").is_err());
        assert!(parse_pg_tool_dirs("/usr/bin").is_err());
    }

    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 24 * HOUR;
    const MINUTE: i64 = 60_000;

    /// A 5h window, `elapsed_h` hours in, at `now` = 0 ms with the reset in the future.
    fn five_hour(used: u8, elapsed_h: f64) -> Option<Pace> {
        let resets_at = ((5.0 - elapsed_h) * 3600.0) as i64;
        pace(used, Some(resets_at), Some(18_000), 0)
    }

    #[test]
    fn on_pace_the_tick_sits_on_the_arc_edge() {
        let pace = five_hour(40, 2.0).expect("known window");
        assert!((pace.elapsed - 40.0).abs() < 0.01);
        assert!(pace.ahead().abs() < 0.01);
        assert_eq!(pace.left(), 60.0);
        assert_eq!(pace.runs_out_in_secs, None);
    }

    #[test]
    fn under_pace_has_room_and_no_projection() {
        let pace = five_hour(10, 2.5).expect("known window");
        assert!(pace.ahead() < 0.0);
        assert_eq!(pace.runs_out_in_secs, None);
    }

    #[test]
    fn over_pace_projects_the_run_out_before_the_reset() {
        // 1h in (20% elapsed) with 50% used: 50% per hour, so 1h more to 100.
        let pace = five_hour(50, 1.0).expect("known window");
        assert!((pace.ahead() - 30.0).abs() < 0.01);
        assert_eq!(pace.runs_out_in_secs, Some(3_600));
        assert!(pace.runs_out_in_secs.unwrap() < pace.remaining_secs);
    }

    #[test]
    fn missing_or_stale_data_is_no_pace() {
        assert!(pace(40, None, Some(18_000), 0).is_none());
        assert!(pace(40, Some(100), None, 0).is_none());
        assert!(pace(40, Some(100), Some(18_000), 200_000).is_none());
    }

    #[test]
    fn spans_read_sensibly() {
        assert_eq!(span(17 * 60), "17 min");
        assert_eq!(span(2 * 3600 + 600), "2 h 10 min");
        assert_eq!(span(3 * 86_400), "3 days");
    }

    #[test]
    fn the_ring_tip_carries_the_pace_and_the_projection() {
        let snapshot = QuotaSnapshot {
            account: "work".to_string(),
            harness: "claude-code".to_string(),
            plan: None,
            email: None,
            gauges: vec![QuotaGauge {
                label: "5 hours".to_string(),
                reading: QuotaReading::Window { used_pct: 50 },
                resets_at: Some(4 * 3_600),
                window_secs: Some(5 * 3_600),
                detail: None,
            }],
            as_of: 0,
        };
        let tip = quota_ring_tip(&snapshot, 3_600_000 - 3_600_000);
        assert!(tip.contains("5 hours: 50% used, 20% of the window elapsed"));
        assert!(tip.contains("50% left to spend"));
        assert!(tip.contains("30 points ahead of pace"));
        assert!(tip.contains("At this rate the credits run out in 1 h"));
    }

    #[test]
    fn magnitude_days_plural_and_singular() {
        assert_eq!(magnitude(3 * DAY), "3 days");
        assert_eq!(magnitude(DAY), "1 day");
    }

    #[test]
    fn magnitude_hours_plural_and_singular() {
        assert_eq!(magnitude(4 * HOUR), "4 hours");
        assert_eq!(magnitude(HOUR), "1 hour");
    }

    #[test]
    fn magnitude_minutes_plural_and_singular() {
        assert_eq!(magnitude(12 * MINUTE), "12 minutes");
        assert_eq!(magnitude(MINUTE), "1 minute");
    }

    #[test]
    fn magnitude_ignores_sign() {
        assert_eq!(magnitude(-2 * DAY), "2 days");
    }

    #[test]
    fn magnitude_under_a_minute() {
        assert_eq!(magnitude(0), "a moment");
    }

    #[test]
    fn describe_status_valid_future() {
        assert_eq!(
            describe_status(
                &LoginStatus::Valid {
                    expires_at_ms: 3 * DAY
                },
                0
            ),
            "Valid \u{b7} expires in 3 days."
        );
    }

    #[test]
    fn describe_status_expired_past() {
        assert_eq!(
            describe_status(
                &LoginStatus::Expired {
                    expires_at_ms: -2 * DAY
                },
                0
            ),
            "Expired 2 days ago."
        );
    }

    #[test]
    fn describe_status_unknown_and_missing() {
        assert_eq!(
            describe_status(&LoginStatus::Unknown, 0),
            "Signed in \u{b7} no expiry recorded."
        );
        assert_eq!(describe_status(&LoginStatus::Missing, 0), "Not signed in.");
        assert_eq!(
            describe_status(&LoginStatus::Unread, 0),
            "No sign-in found in its files. It may be in the system keychain."
        );
    }

    fn record(five: Option<u8>, seven: Option<u8>) -> RateLimitRecord {
        RateLimitRecord {
            five_hour_pct: five,
            five_hour_resets_at: Some(2 * 3_600),
            seven_day_pct: seven,
            seven_day_resets_at: None,
            status: "allowed".to_string(),
            overage_status: None,
            overage_reason: None,
        }
    }

    /// The one reading a window holds before the host has cached anything: both windows Claude
    /// pushes become gauges, labelled the way the provider spells them.
    #[test]
    fn a_pushed_rate_limit_becomes_the_windows_it_named() {
        let snapshot =
            snapshot_from_rate_limit("work", "claude-code", &record(Some(7), Some(88)), 0)
                .expect("a record naming two windows is a snapshot");
        assert_eq!(snapshot.account, "work");
        assert_eq!(snapshot.harness, "claude-code");
        assert_eq!(
            snapshot
                .gauges
                .iter()
                .map(|gauge| gauge.label.as_str())
                .collect::<Vec<_>>(),
            vec!["5 hours", "Week"]
        );
        assert_eq!(snapshot.gauges[0].resets_at, Some(2 * 3_600));
        assert_eq!(snapshot.gauges[1].resets_at, None);
        assert_eq!(snapshot.worst_pct(), Some(88));
        assert_eq!(snapshot.plan, None, "a push never states the plan");
    }

    /// Only the windows the record actually named. A percentage nobody stated is not a zero.
    #[test]
    fn a_pushed_rate_limit_carries_only_the_windows_it_stated() {
        let snapshot = snapshot_from_rate_limit("work", "claude-code", &record(None, Some(41)), 0)
            .expect("one window is still a snapshot");
        assert_eq!(snapshot.gauges.len(), 1);
        assert_eq!(snapshot.gauges[0].label, "Week");
    }

    /// A record with no percentage at all is no snapshot, so the footer draws no ring — the same
    /// rule the context ring follows.
    #[test]
    fn a_rate_limit_naming_no_window_is_no_snapshot() {
        assert!(snapshot_from_rate_limit("work", "claude-code", &record(None, None), 0).is_none());
    }

    /// Nothing has answered for a login nobody asked about, and the surface draws nothing rather
    /// than a zero.
    #[test]
    fn a_login_nothing_answered_for_has_no_snapshot() {
        let settings = SettingsState::default();
        assert!(settings.quota("claude-code", "work").is_none());
        assert!(settings.quota_error("claude-code", "work").is_none());
    }

    #[test]
    fn a_tip_names_the_account_the_window_the_reset_the_plan_and_the_age() {
        let snapshot = QuotaSnapshot {
            account: "work".to_string(),
            harness: "claude-code".to_string(),
            plan: Some("max".to_string()),
            email: None,
            gauges: vec![QuotaGauge {
                label: "Week".to_string(),
                reading: QuotaReading::Window { used_pct: 88 },
                resets_at: Some(3 * 3_600),
                window_secs: None,
                detail: None,
            }],
            as_of: 3_600,
        };
        assert_eq!(
            quota_tip(&snapshot, 2 * HOUR),
            "claude-code \u{b7} work \u{2014} Week: 88% used \u{b7} resets in 1 hour \u{b7} \
             plan max \u{b7} read 1 hour ago"
        );
    }

    /// Both bands of the ring are in the sentence, in the order they are drawn — the short window
    /// outside, the week inside. A band the tip does not name is a band nobody can read.
    #[test]
    fn a_tip_names_every_window_the_ring_draws() {
        let snapshot =
            snapshot_from_rate_limit("work", "claude-code", &record(Some(7), Some(88)), 0)
                .expect("two windows");
        assert_eq!(
            quota_tip(&snapshot, HOUR),
            "claude-code \u{b7} work \u{2014} 5 hours: 7% used \u{b7} resets in 1 hour; \
             Week: 88% used"
        );
    }

    /// A pushed reading has no timestamp of its own, so it says where it came from rather than
    /// claiming an age; a provider that named no limit says that instead of a percentage.
    #[test]
    fn a_tip_states_what_was_not_said() {
        let snapshot = QuotaSnapshot {
            account: "work".to_string(),
            harness: "codex".to_string(),
            plan: None,
            email: None,
            gauges: Vec::new(),
            as_of: 0,
        };
        assert_eq!(
            quota_tip(&snapshot, 0),
            "codex \u{b7} work \u{2014} no limit stated"
        );
    }

    /// A plan the provider never named draws nothing for it at all — no placeholder, no dash,
    /// where a plan it did name would have read `plan max`.
    #[test]
    fn a_tip_with_no_plan_says_nothing_about_one() {
        let snapshot = QuotaSnapshot {
            account: "work".to_string(),
            harness: "claude-code".to_string(),
            plan: None,
            email: None,
            gauges: Vec::new(),
            as_of: 0,
        };
        assert_eq!(
            quota_tip(&snapshot, 0),
            "claude-code \u{b7} work \u{2014} no limit stated"
        );
    }
}
