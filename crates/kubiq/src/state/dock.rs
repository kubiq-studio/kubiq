//! What a panel is, and where it is allowed to sit.
//!
//! The window's arrangement is a tree the user rearranges — the dock — and the movable unit in it
//! is a **panel**. A [`PanelKind`] is what identifies one: a terminal names its pane, a file names
//! its tab, and everything else is one of a kind. Nothing here draws, and nothing here knows what a
//! group or a split is: the tree is the component library's, and this is the policy over it.
//!
//! **Placement is a property of the kind, not a special case.** An explorer squeezed into the
//! bottom region is a sixty-pixel-tall tree and a chat squeezed into a centre column stops being a
//! conversation, so each kind answers one function — [`PanelKind::class`] — and the dock consults
//! it in one place. Widening the policy later is a row in the table rather than a branch somewhere.
//!
//! The same holds for **whether a panel is drawn**. [`PanelKind::is_drawn`] is asked against one
//! [`Visibility`] — everything the window knows about itself that a panel could care about — so a
//! new rule is a field on that struct rather than another argument threaded through the dock.

use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

use kubiq_proto::ids::{PaneId, TaskId};

use crate::state::RailMode;

/// One chat tab's identity, minted the way [`kubiq_proto::work::AgentId::generate`] mints
/// one — the counter is local rather than the contract's because a chat tab is UI arrangement,
/// never a fact the host is told. Carried in the dock's payload exactly as a pane's id is, so a
/// panel round-trips through a saved layout, but never meant to survive past the process: a leaf
/// naming one this window never minted names nothing, the way a saved terminal leaf does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ChatId(u64);

impl ChatId {
    /// Mint the next one. There is no `default()`: an id that was not minted is a nil id that
    /// looks real.
    pub fn generate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for ChatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for ChatId {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse().map(Self)
    }
}

/// One of the window's regions. There is no top: the component library's dock places edge regions
/// left, right and bottom only, so "docked on top" is a split at the top of the centre.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum Region {
    Centre,
    Left,
    Right,
    Bottom,
}

/// Where a kind of panel may go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelClass {
    /// The left or right region only — what "the side panel stays on the border" turns into.
    Edge,
    /// Any region at all. A terminal was never squeezed into an edge because nothing asked for
    /// that; a chat tab is, so this now means what its name always said and both kinds share it
    /// rather than the chat inventing a class of its own.
    Free,
    /// The centre region only.
    Centre,
}

impl PanelClass {
    /// Whether a panel of this class may be dropped in `region`.
    pub fn allows(self, region: Region) -> bool {
        match self {
            PanelClass::Edge => matches!(region, Region::Left | Region::Right),
            PanelClass::Free => true,
            PanelClass::Centre => region == Region::Centre,
        }
    }
}

/// What one window's panel is drawn about, and what the window asks of it out of band.
///
/// Every question a panel answers about itself is asked against the whole of this, in one place,
/// so widening a rule is a field here rather than another argument threaded through the dock.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Visibility {
    /// The rail is on IDE, which is what the explorer and the chat are furniture for.
    pub is_ide: bool,
    /// The window is pointed at a project.
    pub has_project: bool,
    /// The current rail mode (for git panels).
    pub rail_mode: Option<crate::state::RailMode>,
    /// This panel's pane belongs to the project on screen. Meaningless for anything but a terminal.
    pub pane_on_screen: bool,
    /// This panel's file is one of the project's open tabs. Meaningless for anything but a file.
    pub file_open: bool,
    /// The project on screen has at least one file open, which is what the centre steps aside for.
    /// In a lens, only the open tabs the lens admits count.
    pub any_file_open: bool,
}

impl Visibility {
    /// The rail mode on screen: `rail_mode`, or IDE when `is_ide` says so.
    pub fn mode(self) -> Option<RailMode> {
        if self.is_ide {
            Some(RailMode::IDE)
        } else {
            self.rail_mode
        }
    }

    /// The lens on screen, or `None` in a full mode.
    pub fn lens(self) -> Option<&'static crate::ext::rail::LensSpec> {
        self.mode()?.spec()?.lens.as_ref()
    }
}

/// What one panel is. `Logs`, `Explorer` and `Centre` are one panel per window; a terminal is one
/// per pane, and carries the id every message about it is keyed by; a file is one per open tab,
/// and carries the tab's key; a chat is one per open tab the same way, and carries a
/// [`ChatId`] the host never sees.
///
/// **A file's key is the tab's, not the path's.** A file and its diff are two tabs looking at the
/// same file, so `state/editor.rs`'s `tab_key` is what identifies a panel and a bare path is not.
/// A chat tab's id is the same idea one step further: nothing about it is derived from what it is
/// looking at, because it may be looking at nothing at all.
///
/// `Centre` is the one panel whose body follows the rail mode: the columns in Agents mode, the
/// graph in Teams mode, the board in Tasks mode, and the empty page otherwise. In IDE mode
/// it is the page that says no file is open — as soon as one is, the file panels are the centre and
/// it steps aside.
///
/// Git panels: refs explorer, changes panel, history panel, diff panel. These are movable panels
/// that replace the monolithic git screen, allowing IDE-like arrangement.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum PanelKind {
    Terminal(PaneId),
    Logs,
    Explorer,
    /// One chat tab, named by its id. Many may exist at once, each attached to a conversation of
    /// its own (or to none) — see `state::chat::ChatTab`, which is where that attachment lives.
    /// The id is what tells two tabs apart; the name below is the same for all of them.
    Chat(ChatId),
    Centre,
    /// One open item: a project file or a knowledge-base document, named by its tab key
    /// (`state::item`). One tab kind for both, drawn on the facet the window has it on
    /// (`ext::facet`).
    ///
    /// The tab key says which store holds the buffer: a `kb:` key is one of `KbState::docs`, any
    /// other is one of `EditorPaneState::open`. The two keep their own rail mode's rule in
    /// [`Self::is_drawn`] until the lens filters replace both.
    Item(crate::state::item::ItemKey),
    /// Project content search.
    Search,
    /// The occurrences of one name across the project, from the nav family (`FindReferences`).
    References,
    /// The definitions in the file on screen. Answered from the buffer, so unlike `Search` it
    /// wants no project — only a file.
    Outline,
    /// The project's tests: suites, files and tests with their last status (`ui::tests`). One per
    /// window, drawn for the project on screen.
    Tests,
    /// The selected test's result: message, expected and actual, stack, output (`ui::tests`).
    TestResults,
    /// The project's discovery: the draft's summary beside the agent's chat (`ui::discovery`). A
    /// centre tab, one per window, drawn for the project on screen.
    Discovery,
    /// Git refs explorer: branches, remotes, tags, stashes, submodules.
    GitRefs,
    /// Git changes panel: modified/untracked/conflicted files and commit message box.
    GitChanges,
    /// Git commit history panel: commit graph with search and filters.
    GitHistory,
    /// Git diff viewer panel: shows diff for selected file/commit.
    GitDiff,
    /// The board's one task: the report for whatever is selected, or the form for one being
    /// written. Tasks mode's side panel — the columns are the centre, and this is what they select.
    ///
    /// **One panel for both**, because they are one slot: a draft answers `open_task` as nothing,
    /// so the form and the report can never be on screen together. `BoardState::popup` pops the
    /// same body out of this panel into a modal; it is a choice of shape, not a second panel.
    Task,
    /// The agents screen's list: every session, every conversation in it, and what each is doing.
    /// Agents mode's side panel — the columns are the centre, and this is what fills them.
    AgentsExplorer,
    /// The Kubiq agent, in the side panel of the Dashboard (`D342`).
    KubiqAgent,
    /// One mission's side panel — the fast overview of §6.1, named by the anchor task the
    /// mission *is* (there is no `MissionId`, `kubiq_proto::mission` M1). Several may be open at
    /// once, and like a chat tab it is `Free`: a mission is read beside whatever the reader is
    /// doing, in any region and in any rail mode.
    Mission(TaskId),
    /// One mission's **full view**, as a document in the centre region — §6.2's second shape,
    /// named by the same anchor task the side panel is. A document rather than a free panel for
    /// the reason the proposal gives: it stays while the user works, can be split beside a file,
    /// and is restored with the arrangement.
    ///
    /// The same [`TaskId`] may be open as both shapes at once; they read one
    /// `state::mission::MissionView`, so the two are the same view twice rather than two views.
    MissionView(TaskId),
    /// One SQL editor tab, named by its session — `dbsql:<session id>`. A bottom-dock tab, several
    /// at once.
    DbSql(String),
    /// One connection's admin tab (advanced mode, `inbox-unified-explorer` §7.1), named by its key
    /// — `state/db/admin.rs`'s `db_admin_key`, `dbadmin:<conn>`. A centre tab, one per connection.
    /// Its subtabs are the admin pages the engine serves: Activity, Roles (Logins and users),
    /// Tablespaces, Settings. The active page is `DbAdminTab::page`, not part of the key.
    DbAdmin(String),
    /// One plan analyzer tab (`state/db/analyzer.rs`), named by its key — `dbplan:<session>`.
    /// A centre tab, several at once. Never saved into a layout, like [`Self::Browser`].
    DbPlan(String),
    /// One object tab (`inbox-unified-explorer` §7.1, `state/db/item.rs`): a table, a view, a
    /// database, a schema, a sequence or a function, with the subtabs Data, Structure and DDL that
    /// the object serves. A centre tab, several at once, one per object. Its key is the key of the
    /// state it draws: `db:<conn>:<database>:<schema>:<name>` for a relation (`db_table_key`),
    /// `dbobject:<conn>:<object>` for any other object of an advanced PostgreSQL connection
    /// (`db_object_key`). The active subtab is the state's own view, not part of the key. A
    /// `dbobject:` tab gets no state back after a restart and stays hidden, like [`Self::DbPlan`].
    DbItem(String),
    /// One document tab of a document store (MongoDB, Cosmos DB; `state/db/docs.rs`), named by its
    /// key — `dbdoc:<conn>:<database>:<collection>`. A centre tab, several at once, one per
    /// collection. A restored one rebuilds from the key and runs its first page again, like
    /// [`Self::DbItem`].
    DbDocs(String),
    /// The window's database jobs (PostgreSQL advanced mode): a list and the log of the one
    /// selected. One per window. A bottom panel beside the SQL tabs, read while the work goes on.
    /// Never rebuilt from a saved layout: the jobs live in memory only.
    DbJobs,
    /// One listing tab of an object store (`state/store`), named by the key it opened with —
    /// `store:<conn>:<root>:<prefix>`. A centre tab, several at once. A restored one rebuilds from
    /// the key and lists again, like [`Self::DbItem`].
    StoreListing(String),
    /// The preview of one object of an object store (`state/store`'s `StorePreview`), named by the
    /// key it opened with — `storeobj:<conn>:<root>:<key>`. One per window, reused: a new selection
    /// in a listing changes the object it shows, not its key. A bottom panel. A restored one
    /// rebuilds from the key and reads its object again.
    StorePreview(String),
    /// One tab over a file of an API source — a request or an environment (`state/api`) — named by
    /// the key it opened with, `api:<source>:<path>`. A centre tab, several at once. A restored one
    /// rebuilds from the key and reads its file again.
    ApiRequest(String),
    /// One internal-browser tab, named by its key — `state/browser`'s `browser:<n>`. A centre tab,
    /// several at once, in every rail mode. The key rides a saved layout, which gives the tab its
    /// place back on a mode or project switch. A layout never opens a page: after a restart the
    /// leaf is dropped.
    Browser(String),
    /// One named task board (`T-360`), named by its slug. The default board is [`Self::Centre`] in
    /// Tasks mode, so this is only ever a *named* one. A centre tab beside it, never closable: a
    /// board is hidden or deleted from the project's settings, not from the strip.
    Board(String),
    /// A tab of the project providers in Tasks mode, named by [`crate::state::items::WorkTab::key`]:
    /// the work items, the pull requests, or one opened pull request. Only the last closes.
    Work(String),
    /// Kubiq's own documentation. **Not mode-owned**: the reader opens it to understand the screen
    /// they are looking at, so it has to survive the rail-mode change that takes them there.
    Help,
    /// One panel an edition draws (`ext::panel`, `D265`), named by its key: the spec's id, or the
    /// id and `/` and the edition's own suffix. It opens by a gesture only, and is drawn only in the
    /// project and the rail mode it was opened in. The key rides a saved layout, which gives the
    /// panel its place back after a switch. A restart brings none back.
    Extension(String),
}

impl PanelKind {
    /// The name every terminal panel answers. Named as a constant because a saved leaf has to be
    /// recognised as a terminal *before* there is a pane id to build the kind with — see
    /// `ui::dock::leaf`.
    pub const TERMINAL: &'static str = "kubiq.terminal";

    /// The name every chat panel answers, for the same reason [`Self::TERMINAL`] is a constant: a
    /// saved leaf is recognised as a chat tab before there is an id to build one with.
    pub const CHAT: &'static str = "kubiq.chat";

    /// The name every mission panel answers, for the reason [`Self::CHAT`] is a constant: its
    /// anchor task travels in the payload, so a saved leaf is recognised before there is a
    /// [`TaskId`] to build one with.
    pub const MISSION: &'static str = "kubiq.mission";

    /// The name every mission **full view** document answers, for [`Self::MISSION`]'s reason: its
    /// anchor task travels in the same payload.
    pub const MISSION_VIEW: &'static str = "kubiq.mission.view";

    /// The name every object tab answers. A constant for [`Self::CHAT`]'s reason: the tab key
    /// travels in the payload, so a saved leaf is recognised before there is a key to build with.
    pub const DB_ITEM: &'static str = "kubiq.db.item";
    /// The name every storage listing tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const STORE_LISTING: &'static str = "kubiq.store.listing";
    pub const STORE_PREVIEW: &'static str = "kubiq.store.preview";
    /// The name every API request tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const API_REQUEST: &'static str = "kubiq.api.request";
    /// What a saved layout from before the object tab named a table tab and an object panel. Each
    /// restores as the object tab of its key (`ui::dock::leaf`): a table on Data, an object on
    /// Structure.
    pub const LEGACY_DB_TABLE: &'static str = "kubiq.db.table";
    pub const LEGACY_DB_OBJECT: &'static str = "kubiq.db.object";

    /// The name every SQL tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const DB_SQL: &'static str = "kubiq.db.sql";

    /// The name every admin tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const DB_ADMIN: &'static str = "kubiq.db.admin";
    /// What a saved layout from before the admin tab named the Roles, Activity, Tablespaces and
    /// Settings panels. Each restores as its connection's admin tab, on that page
    /// (`ui::dock::leaf`).
    pub const LEGACY_DB_ROLES: &'static str = "kubiq.db.roles";
    pub const LEGACY_DB_ACTIVITY: &'static str = "kubiq.db.activity";
    pub const LEGACY_DB_TABLESPACES: &'static str = "kubiq.db.tablespaces";
    pub const LEGACY_DB_SETTINGS: &'static str = "kubiq.db.settings";
    /// The name every plan analyzer tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const DB_PLAN: &'static str = "kubiq.db.plan";
    /// The name every document tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const DB_DOCS: &'static str = "kubiq.db.docs";

    /// The name every named-board tab answers, on [`Self::DB_ITEM`]'s terms: the slug travels in
    /// the payload.
    pub const BOARD: &'static str = "kubiq.board";

    /// The name every project provider tab answers, on [`Self::DB_ITEM`]'s terms.
    pub const WORK: &'static str = "kubiq.work";

    /// The name every extension panel answers, on [`Self::DB_ITEM`]'s terms: the key travels in
    /// the payload.
    pub const EXTENSION: &'static str = "kubiq.ext";

    /// The name every browser tab answers, on [`Self::DB_ITEM`]'s terms: the key travels in the
    /// payload, and means something in this process only.
    pub const BROWSER: &'static str = "kubiq.browser";

    /// The name every item tab answers, on [`Self::DB_ITEM`]'s terms: the tab key travels in the
    /// payload. The active facet does not.
    pub const ITEM: &'static str = "kubiq.item";

    /// What a saved layout from before the item tab named a file tab and a document tab. Both
    /// restore as an item (`ui::dock::leaf`).
    pub const LEGACY_FILE: &'static str = "kubiq.file";
    pub const LEGACY_DOC: &'static str = "kubiq.kb.doc";

    /// An item tab on its tab key.
    pub fn item(tab: impl Into<String>) -> Self {
        PanelKind::Item(crate::state::item::ItemKey::new(tab))
    }

    /// Where this kind may sit. One function, consulted in one place.
    pub fn class(&self) -> PanelClass {
        match self {
            PanelKind::Terminal(_)
            | PanelKind::Logs
            | PanelKind::Search
            | PanelKind::References
            | PanelKind::Outline
            | PanelKind::Tests
            | PanelKind::TestResults
            | PanelKind::Chat(_)
            | PanelKind::Mission(_)
            | PanelKind::GitRefs
            | PanelKind::GitChanges
            | PanelKind::GitHistory
            | PanelKind::GitDiff
            | PanelKind::DbJobs
            | PanelKind::StorePreview(_)
            | PanelKind::Help => PanelClass::Free,
            PanelKind::Explorer
            | PanelKind::Task
            | PanelKind::AgentsExplorer
            | PanelKind::KubiqAgent => PanelClass::Edge,
            PanelKind::Centre
            | PanelKind::Item(_)
            | PanelKind::DbSql(_)
            | PanelKind::DbAdmin(_)
            | PanelKind::DbPlan(_)
            | PanelKind::DbItem(_)
            | PanelKind::DbDocs(_)
            | PanelKind::StoreListing(_)
            | PanelKind::ApiRequest(_)
            | PanelKind::Browser(_)
            | PanelKind::Board(_)
            | PanelKind::Work(_)
            | PanelKind::Discovery
            | PanelKind::MissionView(_) => PanelClass::Centre,
            // An edition's panel: a centre tab when its spec says the centre, else free.
            PanelKind::Extension(key) => match crate::ext::panel::home(key) {
                Region::Centre => PanelClass::Centre,
                _ => PanelClass::Free,
            },
        }
    }

    /// Where a panel of this kind opens, and where one dropped somewhere its class forbids is put
    /// back. Every kind's home satisfies its own class.
    pub fn home(&self) -> Region {
        match self {
            PanelKind::Terminal(_)
            | PanelKind::Logs
            | PanelKind::Search
            | PanelKind::References
            | PanelKind::TestResults
            | PanelKind::DbJobs
            | PanelKind::StorePreview(_) => Region::Bottom,
            PanelKind::Explorer
            | PanelKind::Outline
            | PanelKind::Tests
            | PanelKind::AgentsExplorer => Region::Left,
            PanelKind::Chat(_)
            | PanelKind::KubiqAgent
            | PanelKind::Task
            | PanelKind::Mission(_)
            | PanelKind::Help => Region::Right,
            PanelKind::Centre
            | PanelKind::Item(_)
            | PanelKind::DbSql(_)
            | PanelKind::DbAdmin(_)
            | PanelKind::DbPlan(_)
            | PanelKind::DbItem(_)
            | PanelKind::DbDocs(_)
            | PanelKind::StoreListing(_)
            | PanelKind::ApiRequest(_)
            | PanelKind::Browser(_)
            | PanelKind::Board(_)
            | PanelKind::Work(_)
            | PanelKind::Discovery
            | PanelKind::MissionView(_) => Region::Centre,
            PanelKind::Extension(key) => crate::ext::panel::home(key),
            // Git panels default to left/right edges for IDE-like layout
            PanelKind::GitRefs => Region::Left,
            PanelKind::GitChanges => Region::Right,
            PanelKind::GitHistory => Region::Centre,
            PanelKind::GitDiff => Region::Centre,
        }
    }

    /// [`Self::home`], asked about one rail mode. **The mode is part of the placement policy**, not
    /// a branch at the site that opens a panel: Tasks has the task in its right region, so a chat
    /// there goes where it always goes, and Teams draws its graph in the centre with the inspector
    /// beside it — the chat is the conversation with the agents, and that stays on the right in
    /// every mode, Teams included.
    ///
    /// Everything else answers the same in every mode, which is why this delegates rather than
    /// repeating the table.
    pub fn home_in(&self, mode: RailMode) -> Region {
        match self {
            PanelKind::Chat(_) => Self::chat_home(mode),
            _ => self.home(),
        }
    }

    /// [`Self::home_in`] for a chat tab, asked without one in hand — what a window filling an
    /// emptied side region needs to know *before* it has minted the tab to put there. A chat is the
    /// agents' side of the conversation, and it holds its region — the right dock — whatever the
    /// mode.
    pub fn chat_home(_mode: RailMode) -> Region {
        Region::Right
    }

    /// The permanent name a saved layout is rebuilt from. **It never changes**: it is the key the
    /// rebuild looks a panel up by, and a renamed panel is a panel a saved layout has lost.
    ///
    /// Every file panel answers the same name. What tells one from another is its **payload**, not
    /// its name — a name is a `&'static str` and a tab key is not, and a saved layout's panels are
    /// looked up by name and rebuilt from what they carried.
    pub fn name(&self) -> &'static str {
        match self {
            PanelKind::Terminal(_) => Self::TERMINAL,
            PanelKind::Logs => "kubiq.logs",
            PanelKind::Explorer => "kubiq.explorer",
            PanelKind::Chat(_) => Self::CHAT,
            PanelKind::Mission(_) => Self::MISSION,
            PanelKind::MissionView(_) => Self::MISSION_VIEW,
            PanelKind::Centre => "kubiq.centre",
            PanelKind::Item(_) => Self::ITEM,
            PanelKind::Search => "kubiq.search",
            PanelKind::References => "kubiq.references",
            PanelKind::Outline => "kubiq.outline",
            PanelKind::Tests => "kubiq.tests",
            PanelKind::TestResults => "kubiq.tests.results",
            PanelKind::Discovery => "kubiq.discovery",
            PanelKind::GitRefs => "kubiq.git.refs",
            PanelKind::GitChanges => "kubiq.git.changes",
            PanelKind::GitHistory => "kubiq.git.history",
            PanelKind::GitDiff => "kubiq.git.diff",
            PanelKind::DbItem(_) => Self::DB_ITEM,
            PanelKind::DbSql(_) => Self::DB_SQL,
            PanelKind::DbAdmin(_) => Self::DB_ADMIN,
            PanelKind::DbPlan(_) => Self::DB_PLAN,
            PanelKind::DbDocs(_) => Self::DB_DOCS,
            PanelKind::DbJobs => "kubiq.db.jobs",
            PanelKind::StoreListing(_) => Self::STORE_LISTING,
            PanelKind::StorePreview(_) => Self::STORE_PREVIEW,
            PanelKind::ApiRequest(_) => Self::API_REQUEST,
            PanelKind::Browser(_) => Self::BROWSER,
            PanelKind::Board(_) => Self::BOARD,
            PanelKind::Work(_) => Self::WORK,
            PanelKind::Task => "kubiq.task",
            PanelKind::AgentsExplorer => "kubiq.agents.explorer",
            PanelKind::KubiqAgent => "kubiq.agent",
            PanelKind::Help => "kubiq.help",
            PanelKind::Extension(_) => Self::EXTENSION,
        }
    }

    /// The kind a saved layout's panel name means, or nothing for a name this build cannot rebuild
    /// from a name alone.
    ///
    /// Five kinds have no answer. A terminal is dropped on purpose — **layout persists and
    /// harnesses do not**, so a saved terminal panel goes and the tree normalises around the gap.
    /// A file is not dropped but is *not rebuilt from its name either*: it is rebuilt from the
    /// payload beside it, which is where its tab key travels. A chat tab is the same as the file:
    /// its id travels in the payload, because the name below is the same for every one of them.
    /// A mission panel and a mission full view are the chat tab's case again: the anchor task
    /// travels in the payload beside them.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "kubiq.logs" => Some(PanelKind::Logs),
            "kubiq.explorer" => Some(PanelKind::Explorer),
            "kubiq.centre" => Some(PanelKind::Centre),
            "kubiq.search" => Some(PanelKind::Search),
            "kubiq.references" => Some(PanelKind::References),
            "kubiq.outline" => Some(PanelKind::Outline),
            "kubiq.tests" => Some(PanelKind::Tests),
            "kubiq.tests.results" => Some(PanelKind::TestResults),
            "kubiq.discovery" => Some(PanelKind::Discovery),
            "kubiq.git.refs" => Some(PanelKind::GitRefs),
            "kubiq.git.changes" => Some(PanelKind::GitChanges),
            "kubiq.git.history" => Some(PanelKind::GitHistory),
            "kubiq.git.diff" => Some(PanelKind::GitDiff),
            // The knowledge base's and the databases' own explorers before they became sections
            // of the one explorer (`inbox-unified-explorer` §6.1).
            "kubiq.kb.explorer" | "kubiq.db.explorer" => Some(PanelKind::Explorer),
            "kubiq.task" => Some(PanelKind::Task),
            "kubiq.agents.explorer" => Some(PanelKind::AgentsExplorer),
            "kubiq.agent" => Some(PanelKind::KubiqAgent),
            "kubiq.help" => Some(PanelKind::Help),
            _ => None,
        }
    }

    /// The pane this panel is the terminal of, if it is one. Every focus and resize rule keys off
    /// this being `Some`.
    pub fn pane(&self) -> Option<PaneId> {
        match self {
            PanelKind::Terminal(pane_id) => Some(*pane_id),
            _ => None,
        }
    }

    /// The tab this panel is the file of, if it is one. What `state/editor.rs` calls a tab key: a
    /// path for the file itself, and a prefixed path for something the host made from it.
    ///
    /// A tab that reads from another workspace (`ItemKey::workspace`) is not one of the shown
    /// root's open files, so it answers `None` here: the panel sync and the file activation leave
    /// it alone.
    pub fn tab_key(&self) -> Option<&str> {
        match self {
            PanelKind::Item(item)
                if !item.is_doc() && !item.is_store_query() && !item.is_foreign() =>
            {
                Some(item.tab.as_str())
            }
            _ => None,
        }
    }

    /// The document this panel is the knowledge-base tab of, if it is one.
    ///
    /// Deliberately *not* folded into [`Self::tab_key`]: that one answers "which of the project's
    /// open files is this", and every caller of it — the panel sync, the file activation, the
    /// bookmark count — would go looking for a document among them and find nothing.
    pub fn kb_key(&self) -> Option<&str> {
        match self {
            PanelKind::Item(item) if item.is_doc() => Some(item.tab.as_str()),
            _ => None,
        }
    }

    /// The item tab this panel is, if it is one — a file's or a document's.
    pub fn item_key(&self) -> Option<&crate::state::item::ItemKey> {
        match self {
            PanelKind::Item(item) => Some(item),
            _ => None,
        }
    }

    /// The database tab this panel is, if it is one — a table's key or a SQL tab's. Kept out of
    /// [`Self::tab_key`] and [`Self::kb_key`] for their reason: each of those is a lookup into a
    /// list a database tab is not in.
    pub fn db_key(&self) -> Option<&str> {
        match self {
            PanelKind::DbItem(key)
            | PanelKind::DbSql(key)
            | PanelKind::DbAdmin(key)
            | PanelKind::DbPlan(key)
            | PanelKind::DbDocs(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The storage listing tab or the storage preview this panel is, if it is one — its key. Kept
    /// out of [`Self::db_key`] for that one's reason: it is a lookup into a list this tab is not in.
    pub fn store_key(&self) -> Option<&str> {
        match self {
            PanelKind::StoreListing(key) | PanelKind::StorePreview(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The API request tab this panel is, if it is one — its key.
    pub fn api_key(&self) -> Option<&str> {
        match self {
            PanelKind::ApiRequest(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The internal-browser tab this panel is, if it is one — its key.
    pub fn browser_key(&self) -> Option<&str> {
        match self {
            PanelKind::Browser(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The extension panel this panel is, if it is one — its key.
    pub fn ext_key(&self) -> Option<&str> {
        match self {
            PanelKind::Extension(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The named board this panel is, if it is one — its slug.
    pub fn board_key(&self) -> Option<&str> {
        match self {
            PanelKind::Board(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The project provider tab this panel is, if it is one: its key.
    pub fn work_key(&self) -> Option<&str> {
        match self {
            PanelKind::Work(key) => Some(key.as_str()),
            _ => None,
        }
    }

    /// The mission this panel is about, if it is one — the anchor task's id, for either shape.
    ///
    /// Both shapes answer because both write the same payload into a saved layout; which of the
    /// two a saved leaf rebuilds as is [`Self::name`]'s answer, not this one's.
    pub fn mission_id(&self) -> Option<TaskId> {
        match self {
            PanelKind::Mission(id) | PanelKind::MissionView(id) => Some(*id),
            _ => None,
        }
    }

    /// The tab this panel is the chat instance of, if it is one.
    pub fn chat_id(&self) -> Option<ChatId> {
        match self {
            PanelKind::Chat(id) => Some(*id),
            _ => None,
        }
    }

    /// Whether a panel of this kind has anything to show, given what the window is doing.
    ///
    /// A panel with nothing to show is **hidden, not removed**: it keeps its place in the
    /// arrangement and its tab slot, and comes back where it was left. The explorer and the chat
    /// are IDE furniture and leave with the mode; the chat also wants a project, because a
    /// conversation about nothing is a fiction. A terminal belongs to a project, so a pane of one
    /// this window is not pointed at keeps running, keeps its scrollback, and stays off screen.
    ///
    /// The last two rules are one rule from two sides: **in IDE mode the open files are the
    /// centre**. A file panel is drawn while its tab is open, and the centre panel — which in that
    /// mode is only ever the page saying no file is open — steps aside for as long as one is. It is
    /// the same hidden-not-removed machinery, so the centre comes back where it was left when the
    /// last tab closes rather than being rebuilt somewhere else.
    pub fn is_drawn(&self, at: Visibility) -> bool {
        match self {
            PanelKind::Explorer => self.lens_admits(at),
            // **A conversation is furniture on every screen about a project**, not a list of
            // three: the agents are how work gets done in all of them, and the right region is
            // where they stay. Agents is the exception and the reason is the screen itself — the
            // columns *are* the conversation there, and a chat panel beside them is the same
            // thing twice. Control and the sink are not about a project at all. It still wants a
            // project everywhere it is drawn — a conversation about nothing is a fiction.
            PanelKind::Chat(_) => {
                at.has_project
                    && !matches!(
                        at.rail_mode,
                        Some(
                            RailMode::AGENTS
                                | RailMode::AGENTS_ALL
                                | RailMode::CONTROL
                                | RailMode::SINK
                        )
                    )
            }
            PanelKind::Terminal(_) => at.pane_on_screen,
            PanelKind::Logs => true,
            // In Git the history and the diff are the centre, so this panel — the mode page —
            // steps aside while a project is on screen. Without a project the git panels have
            // nothing to show, and this is the empty page that says so.
            PanelKind::Centre => {
                if matches!(at.rail_mode, Some(RailMode::GIT)) && at.has_project {
                    false
                } else if at.lens().is_some() {
                    // In a lens the open tabs it admits are the centre; `any_file_open` is
                    // answered from those alone (`AppState::settle_visibility`).
                    !at.any_file_open
                } else {
                    true
                }
            }
            // An item is drawn while its tab is open, in a lens that admits it. A document also
            // wants a project: its source is the project's.
            PanelKind::Item(item) => {
                (at.has_project || !item.is_doc()) && at.file_open && self.lens_admits(at)
            }
            PanelKind::Search | PanelKind::References => at.has_project && self.lens_admits(at),
            // No project clause: a file dropped in from outside every project still has an
            // outline, because the buffer is the whole input.
            PanelKind::Outline => at.any_file_open && self.lens_admits(at),
            // A project's tests and its discovery: opened by a gesture, drawn in every mode while
            // a project is on screen, the way a mission is.
            PanelKind::Tests | PanelKind::TestResults | PanelKind::Discovery => at.has_project,
            // Git panels are drawn in Git rail mode with a project
            PanelKind::GitRefs
            | PanelKind::GitChanges
            | PanelKind::GitHistory
            | PanelKind::GitDiff => at.has_project && matches!(at.rail_mode, Some(RailMode::GIT)),
            // The jobs are furniture rather than a tab: no `file_open` clause.
            PanelKind::DbJobs => at.has_project && self.lens_admits(at),
            PanelKind::DbItem(_)
            | PanelKind::DbSql(_)
            | PanelKind::DbAdmin(_)
            | PanelKind::DbPlan(_)
            | PanelKind::DbDocs(_)
            | PanelKind::StoreListing(_)
            | PanelKind::StorePreview(_)
            | PanelKind::ApiRequest(_) => at.has_project && at.file_open && self.lens_admits(at),
            // A browser tab is drawn in every mode, while the project still holds it
            // (`file_open` carries that, as for a database tab).
            PanelKind::Browser(_) => at.has_project && at.file_open,
            // And again for the two screens that gained a side panel of their own: the board's
            // task and the agents list are their mode's furniture, and a project is what either
            // is about.
            PanelKind::Task => at.has_project && matches!(at.rail_mode, Some(RailMode::TASKS)),
            // A named board is Tasks' centre while it is enabled; `file_open` carries that, as it
            // does for a database tab.
            PanelKind::Board(_) | PanelKind::Work(_) => {
                at.has_project && matches!(at.rail_mode, Some(RailMode::TASKS)) && at.file_open
            }
            PanelKind::AgentsExplorer => {
                at.has_project
                    && at
                        .rail_mode
                        .is_some_and(|mode| mode.is_columns() || mode.spans_window())
            }
            // The one conversation of the Dashboard. It is about no project of the user, so it needs
            // none (`D342`).
            PanelKind::KubiqAgent => matches!(at.rail_mode, Some(RailMode::CONTROL)),
            // No clause at all: help is about the application, so it is drawn wherever the reader
            // opened it — including in a window with no project, which is one of the places a
            // reader most needs it.
            // No clause either: a mission is read in every mode, the way a chat tab is, and it
            // belongs to a project — a window pointed elsewhere has nothing to draw it from, and
            // `ui::mission::panel` says so rather than the panel disappearing.
            PanelKind::Mission(_) => at.has_project,
            // The full view is a document rather than furniture, so it is drawn wherever it was
            // opened, in any mode — the same "no clause at all" the side panel has, one region
            // along. It wants a project for the panel's reason: the record is the project's.
            PanelKind::MissionView(_) => at.has_project,
            PanelKind::Help => true,
            // A panel an edition draws: only in the project and the mode it was opened in
            // (`file_open` carries that, from `AppState::ext_open_here`). The panel of a space can be
            // open with no project.
            PanelKind::Extension(_) => at.file_open,
        }
    }

    /// Whether the lens on screen governs this kind: the explorers, the item and database tabs, and
    /// the IDE's side panels. A full mode draws none of them.
    pub fn is_lens_governed(&self) -> bool {
        matches!(
            self,
            PanelKind::Explorer
                | PanelKind::DbJobs
                | PanelKind::Item(_)
                | PanelKind::Search
                | PanelKind::References
                | PanelKind::Outline
                | PanelKind::StoreListing(_)
                | PanelKind::StorePreview(_)
                | PanelKind::ApiRequest(_)
        ) || self.db_key().is_some()
    }

    /// Whether the lens on screen draws this panel. `false` in a full mode.
    fn lens_admits(&self, at: Visibility) -> bool {
        at.lens().is_some_and(|lens| (lens.admits)(self))
    }

    /// Whether this panel belongs to Git mode rather than to the window.
    pub fn is_git(&self) -> bool {
        matches!(
            self,
            PanelKind::GitRefs | PanelKind::GitChanges | PanelKind::GitHistory | PanelKind::GitDiff
        )
    }

    /// Whether this panel belongs to a rail mode rather than to the window.
    ///
    /// Git's four, the IDE's file explorer, the knowledge base's explorer, the board's task and
    /// the agents list travel with their own mode's saved
    /// arrangement. Putting one back into another mode's tree would open that mode's edges for a
    /// panel it hides — so leftover restore skips them, and a first visit to the mode asks for
    /// them again. A second mode with side panels of its own is a name in this list, not a second
    /// branch in the restore.
    ///
    /// **The IDE's explorer is one of them**, even though [`Self::is_drawn`] already hides it
    /// outside IDE: it is that mode's left-hand furniture (`AppState::queue_mode_furniture`), so a
    /// leftover restore was leaking it into Git's, the knowledge base's and the agents' left
    /// regions and then into their blobs.
    pub fn is_mode_owned(&self) -> bool {
        self.is_git()
            || matches!(
                self,
                PanelKind::Explorer
                    | PanelKind::DbSql(_)
                    | PanelKind::DbAdmin(_)
                    | PanelKind::DbPlan(_)
                    | PanelKind::DbItem(_)
                    | PanelKind::DbDocs(_)
                    | PanelKind::StoreListing(_)
                    | PanelKind::StorePreview(_)
                    | PanelKind::ApiRequest(_)
                    | PanelKind::Board(_)
                    | PanelKind::Work(_)
                    | PanelKind::Task
                    | PanelKind::AgentsExplorer
                    | PanelKind::KubiqAgent
            )
    }

    /// Whether the panel's tab offers a close. A terminal's close kills its harness, a file's
    /// closes its tab, and a chat tab's closes the view — the conversation it was attached to, if
    /// any, keeps running, because the tab was never anything but a perspective on it. Every other
    /// panel is the window's own furniture and is hidden rather than closed.
    pub fn closable(&self) -> bool {
        if let PanelKind::Work(key) = self {
            return key.starts_with("pull:");
        }
        matches!(
            self,
            PanelKind::Terminal(_)
                | PanelKind::Item(_)
                | PanelKind::DbSql(_)
                | PanelKind::DbAdmin(_)
                | PanelKind::DbPlan(_)
                | PanelKind::DbItem(_)
                | PanelKind::DbDocs(_)
                | PanelKind::DbJobs
                | PanelKind::StoreListing(_)
                | PanelKind::StorePreview(_)
                | PanelKind::ApiRequest(_)
                | PanelKind::Browser(_)
                | PanelKind::Logs
                | PanelKind::Search
                | PanelKind::References
                | PanelKind::Outline
                | PanelKind::Tests
                | PanelKind::TestResults
                | PanelKind::Discovery
                | PanelKind::Chat(_)
                | PanelKind::Mission(_)
                | PanelKind::MissionView(_)
                | PanelKind::GitRefs
                | PanelKind::GitChanges
                | PanelKind::GitHistory
                | PanelKind::GitDiff
                | PanelKind::Help
                | PanelKind::KubiqAgent
                | PanelKind::Extension(_)
        )
    }
}
