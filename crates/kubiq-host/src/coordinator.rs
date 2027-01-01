//! The coordinator: it starts harnesses, supervises them, and answers the bus.
//!
//! It runs on a thread of its own and shares nothing with the window but the channel pair in
//! [`kubiq_proto::bus`]. It renders nothing and has no opinion about layout or colour — everything here
//! is a pane ID, a pseudo-terminal and a process.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use kubiq_proto::ask::AskClosed;
use kubiq_proto::assist::{AssistProvider, SuggestSubject};
use kubiq_proto::bus::{ClientId, FromClient, HostEnd, MovingAddress, To};
use kubiq_proto::catalog::SkillAdd;
use kubiq_proto::conversation::{
    ConfigCategory, ConfigChoice, ConfigOption, ConfigValue, ConvUpdate, StopReason,
};
use kubiq_proto::files::{FileError, FileVersion};
use kubiq_proto::ids::{
    AskId, BrowserReqId, KbSourceId, NavId, PaneId, ProjectId, SearchId, SessionId, SshProfileId,
    SuggestId, ToolId,
};
use kubiq_proto::messages::{
    AgentPicks, CatalogueModel, LoginStatus, Message, RunSetup, Secret, TaskField, WorkspaceInfo,
};
use kubiq_proto::notifications::{Family, NotificationRequest};
use kubiq_proto::projects::{IndexLevel, ProjectHealth, Scope, TrustKind};
use kubiq_proto::settings::{DroneModeKind, SettingsLayer, SshProfile};
use kubiq_proto::stats::{HostStats, UsageRow};
use kubiq_proto::tools::{ListedTool, ToolDef, ToolOrigin, ToolRun};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};

mod crew;
mod cross;

use crate::agent::{Agents, ConverseOptions, PendingLogin};
use crate::assist::{self, Assist, providers::Providers};
use crate::catalog::Catalog;
use crate::cli_shortcut;
use crate::config::ConfigRoot;
use crate::connectors::{Answer, Connectors};
use crate::conversation::{ConvFlags, Conversation, UsageMeter};
use crate::conversation_record::{self, ConversationRecord};
use crate::files::{self, Files};
use crate::git::{self, Git};
use crate::health;
use crate::help::Help;
use crate::host_meta::{self, HostMeta};
use crate::kb::{self, Kb};
use crate::notifications;
use crate::projects::Projects;
use crate::pty::{self, Pty};
use crate::reply::Reply;
use crate::repos::Repos;
use crate::search::{self, Search};
use crate::settings::Settings;
use crate::shell_integration;
use crate::shells;
use crate::store::harness::{CachedModel, FileHarnessCache};
use crate::store::usage::Usage;
use crate::watch;
use crate::web_assets::WebAssets;
use crate::work::Work;

/// The geometry a pane starts at, before the emulator has measured its own bounds and said what it
/// really is. The harness is told the truth a frame later, by [`Message::TerminalResize`].
/// How far back a stats reading carries usage rows: 62 days. The page draws at most 30 days and
/// compares them with the 30 before. The two extra days cover the zone offset of a local day.
const HISTORY_WINDOW_SECS: i64 = 62 * 24 * 3600;
const INITIAL_COLS: u16 = 80;
const INITIAL_ROWS: u16 = 24;

/// How long the run loop's wait may be while a conversation or a clone is live, so work that
/// finishes on another thread is collected promptly rather than only on the next unrelated
/// message. See the wait computation in `run` for why this is needed at all.
const CONVERSATION_POLL: Duration = Duration::from_millis(500);
/// The first wait after a doc prompt the conversation refused, doubled per refusal up to
/// [`DOC_RETRY_MAX`] (`D207`).
const DOC_RETRY_FIRST: Duration = Duration::from_secs(2);
const DOC_RETRY_MAX: Duration = Duration::from_secs(60);

/// How long one suggestion may take before it is answered with a failure instead. Generation
/// cannot be interrupted, so this bounds the wait rather than the work.
const SUGGEST_DEADLINE: Duration = Duration::from_secs(60);

/// How often a project's `tasks.toml` is re-read so an edit that happened outside this process
/// reaches a window that already has the board open.
const TASK_SYNC_EVERY: Duration = Duration::from_secs(2);

/// How often the conversations are looked at for one to unload because it is idle.
const IDLE_CHECK_EVERY: Duration = Duration::from_secs(15);

/// How old a project's discovered runner targets may be before an ask for its tools starts another
/// scan. The ask is still answered at once from what is held; this only paces the re-reads.
const RUNNER_FRESH: Duration = Duration::from_secs(3);

/// One knowledge-base source resolved for a mutation: the record, where it lives, and — for a
/// protected wiki — the key its documents are sealed with.
type KbResolved = (
    kubiq_proto::kb::KbSource,
    PathBuf,
    Option<Arc<kb::vault::Key>>,
);

/// One MCP sign-in message, as [`Coordinator::mcp_sign_in`] takes it.
enum McpSignInAsk {
    Begin {
        flow: kubiq_proto::ids::McpSignInId,
        server: String,
        scope: Option<ProjectId>,
    },
    Paste {
        flow: kubiq_proto::ids::McpSignInId,
        redirect_url: Secret,
    },
    Cancel {
        flow: kubiq_proto::ids::McpSignInId,
    },
    SignOut {
        server: String,
        scope: Option<ProjectId>,
    },
}

/// One nav request still running or queued.
struct ActiveNav {
    /// The window that asked. Only it can cancel the request.
    client: ClientId,
    /// A `ProjectSymbols` request, which the same window's next one supersedes.
    symbols: bool,
    cancel: Arc<AtomicBool>,
}

/// What one finished runner scan hands back to the coordinator's thread.
struct Scanned {
    project_id: ProjectId,
    tools: Vec<(String, ToolDef)>,
}

/// One asker waiting for the workspace bound to a binding while it is being made (D252).
enum BoundWaiter {
    /// A mission launch, sent with the workspace as its root.
    Launch(Box<crate::mission::Provision>),
    /// An agent's `create_workspace` call, answered with the record.
    Tool(flume::Sender<Result<kubiq_proto::workspace::WorkspaceRecord, String>>),
}

/// A project's discovered runner targets and when they were read.
struct Discovered {
    tools: Vec<(String, ToolDef)>,
    at: Instant,
}

/// Gather what a subject needs and compose its prompt. Off the coordinator's thread, so the
/// repository read here is allowed to be slow.
fn gather(
    subject: &SuggestSubject,
    root: Option<&std::path::Path>,
    held: Option<String>,
    assist: &dyn Assist,
) -> Result<assist::Request, String> {
    match subject {
        SuggestSubject::CommitMessage { .. } => {
            let root = root.ok_or_else(|| "that project is not in the catalogue".to_string())?;
            // No managed set: a commit message names what the project's *own* repository is about
            // to commit, and a repository below it commits on its own.
            let observation = git::observe(root, 0, true, &[])
                .map_err(|error| format!("read the repository: {error:?}"))?;
            let entries = observation
                .tree
                .map(|tree| tree.entries)
                .filter(|entries| !entries.is_empty())
                .ok_or_else(|| "there is nothing changed here to name".to_string())?;
            Ok(assist::subject::commit_message(&entries, &assist.limits()))
        }
        // Nothing to gather: a check is about whether the provider answers at all, so its whole
        // material is the prompt the host owns.
        SuggestSubject::ProviderCheck { role, .. } => Ok(assist::subject::provider_check(*role)),
        // The one subject whose material is not on disk here: a task's description is in the work
        // store, which lives on the coordinator's own thread, so `suggest_job` read it there and
        // this only has to compose it.
        SuggestSubject::TaskTitle { .. } => {
            let description = held.unwrap_or_default();
            if description.trim().is_empty() {
                return Err("that task has no description to name it from".to_string());
            }
            Ok(assist::subject::task_title(&description, &assist.limits()))
        }
    }
}

/// Start the coordinator on its own thread. One per process, started before the first window: the
/// catalogue it will own is process-wide, and two of them would disagree about what exists.
///
/// It ends when the hub and every client have gone.
/// `providers` is the task-source registry this build ships, **handed in rather than built here**
/// (`D189`): it arrives seeded with the base's own providers and with whatever a second edition
/// registered before the first window, which is the whole of how a Studio provider reaches
/// `ListRemoteContainers`. The base binary hands in `Registry::with_defaults()`, unchanged.
/// `runners` is the same for the runner sources a project's tools are discovered from.
/// `drones` is the drone-mode service (`D232`), built by the binary with a clone of the hub and the
/// edition's endpoint kinds; it starts every enabled mode as this thread does. Its hub clone keeps
/// this inbox open for the life of the process, as the windows' and `--serve`'s already do.
#[allow(clippy::too_many_arguments)]
pub fn start(
    host: HostEnd,
    root: ConfigRoot,
    projects: Projects,
    work: Work,
    settings: Settings,
    providers: crate::tasksrc::Registry,
    runners: crate::runners::Registry,
    pending: Vec<Reply>,
    drones: crate::drone_modes::DroneModes,
) {
    start_with(
        host,
        root,
        projects,
        work,
        settings,
        providers,
        runners,
        pending,
        drones,
        crate::runbook::Registry::new(),
        crate::ext::Registry::new(),
        crate::mcp::ext::Registry::new(),
        kubiq_test::adapter::Registry::with_defaults(),
        crate::discovery::Registry::with_defaults(),
        crate::data::Registry::with_defaults(),
        crate::figures::Registry::with_defaults(),
        false,
    )
}

/// [`start`], with the runbook providers an edition registered (templating and history,
/// `crate::runbook`), its extension handlers (`crate::ext`, `D265`) and its MCP servers
/// (`crate::mcp::ext`, `D268`), its test adapters (`crate::tests`), and its layout engines for agent
/// figures (`crate::figures`). The base binary hands in three empty registries, the base adapters
/// and the base engine. `html_figures` says that the interface of this process has an HTML engine,
/// which the host cannot see: agents are offered the `html` figure format only then.
#[allow(clippy::too_many_arguments)]
pub fn start_with(
    host: HostEnd,
    root: ConfigRoot,
    projects: Projects,
    work: Work,
    settings: Settings,
    providers: crate::tasksrc::Registry,
    runners: crate::runners::Registry,
    pending: Vec<Reply>,
    drones: crate::drone_modes::DroneModes,
    runbooks: crate::runbook::Registry,
    exts: crate::ext::Registry,
    mcp_servers: crate::mcp::ext::Registry,
    test_adapters: kubiq_test::adapter::Registry,
    discovery_sections: crate::discovery::Registry,
    data_drivers: crate::data::Registry,
    layout_engines: crate::figures::Registry,
    html_figures: bool,
) {
    // Before any handshake: a library that builds its rustls config from the process default
    // (agent-manager's `ureq`, `mysql`, `tiberius`) gets `aws-lc-rs` and its post-quantum
    // key exchange, as every site that names the provider does.
    crate::connectors::tls::install_default();
    thread::Builder::new()
        .name("kubiq-coordinator".to_string())
        .spawn(move || {
            let mut coordinator = Coordinator::new(
                host,
                root,
                projects,
                work,
                settings,
                providers,
                runners,
                pending,
                drones,
                runbooks,
                mcp_servers,
                test_adapters,
                discovery_sections,
                data_drivers,
                layout_engines,
                html_figures,
            );
            coordinator.exts = exts;
            coordinator.sync_drone_modes();
            coordinator.run()
        })
        .expect("the coordinator thread");
}

/// The channel pair the settling threads report confirmed database writes through.
type SettledWrites = (
    flume::Sender<(AgentId, String)>,
    flume::Receiver<(AgentId, String)>,
);

/// One pane an extension handler asked for (`Coordinator::ext_panes`).
struct ExtPane {
    ext: String,
    tag: String,
    exit: Arc<std::sync::OnceLock<i32>>,
}

struct Coordinator {
    host: HostEnd,
    /// What this process serves to remote clients besides its windows (`D232`), kept matching
    /// `HostSettings::drone_modes` by [`Self::sync_drone_modes`].
    drones: crate::drone_modes::DroneModes,
    /// Where everything is written down, and whether that is the usual place. Each window is told
    /// as it attaches, because the interface cannot look.
    root: ConfigRoot,
    /// The catalogue, the view state, and what is running in each project.
    projects: Projects,
    /// Each project's tasks, and the sessions and agents the two screens over the work draw.
    /// Shared with the MCP listener as [`crate::work::Handle`].
    work: crate::work::Handle,
    /// A task's plan, one markdown document per mission. Shared with the MCP listener's
    /// `kubiq-doc` server as [`crate::plan::Handle`], on [`Self::work`]'s own footing.
    plans: crate::plan::Handle,
    /// A mission's own record, one directory per mission beside its plan. Shared on
    /// [`Self::plans`]'s footing, because the stage that adds `kubiq-mission` hands the same
    /// instance to the MCP listener.
    missions: crate::mission::Handle,
    /// Application settings: the Ui layer opaque, the Host layer parsed. Shared, because a
    /// connector flow on its own thread writes the same record — [`Settings::update_host`] is what
    /// makes that safe.
    settings: Arc<Settings>,
    /// The identities Kubiq holds at external services. Answers what it can from the settings blob
    /// on this thread; everything that touches a network runs as a flow of its own, for the same
    /// reason a search and a git status do.
    connectors: Connectors,
    /// The grants of remote MCP servers (`D248`): shared with the proxy route and the agents.
    mcp_grants: Arc<crate::mcp::auth::Grants>,
    /// The MCP sign-in flows, each on a thread of its own (`D248`).
    mcp_sign_ins: crate::mcp::sign_in::SignIns,
    /// Cloning a repository into a project, and the listings that find one. Holds a sender per
    /// clone and nothing else — every call it makes is on a thread of its own, for the same reason
    /// a connector flow is.
    repos: Repos,
    /// The task-source sync worker: one thread, walking whatever projects it was last told about,
    /// pulling each bound board on that binding's own interval. Holds a clone of [`Self::work`],
    /// which is the whole of how it writes (`D120`). Dropping this handle ends the thread.
    tasksrc: crate::tasksrc::sync::Sync,
    /// The §3.6 wire family's host half (`D188`): providers, containers, lanes, the Test, the
    /// import dialog's listing, the force buttons, drift resolution and the binding file. Holds a
    /// clone of [`Self::work`] and the same sidecar gate the worker above does, and answers
    /// nothing that touches a network on this thread.
    tasksrc_service: crate::tasksrc::service::TaskSrc,
    /// The project providers of every project, and what their verbs ask of this thread, drained by
    /// [`Self::collect_provider_asks`] every turn of the run loop.
    project_providers: crate::tasksrc::projects::Projects,
    provider_asks: (
        flume::Sender<crate::tasksrc::projects::asks::Ask>,
        flume::Receiver<crate::tasksrc::projects::asks::Ask>,
    ),
    /// The vendor bundles a web panel needs, on disk in the shared workarea. Holds a row per fetch
    /// in flight and nothing else — the download is a thread of its own, for the same reason a
    /// clone is. A thread that saves a canvas asks it too, and nobody holds the lock while it waits.
    web_assets: Arc<Mutex<WebAssets>>,
    /// Kubiq's own documentation: where the bundle this build ships was found, and the catalogue
    /// parsed out of it once. Answers every ask itself — no thread, no watcher list, unlike
    /// [`Self::web_assets`], for the reason [`crate::help`]'s module doc gives. `Arc` because the
    /// MCP listener's `kubiq-help` server holds the same instance on its own thread, on
    /// [`Self::kb`]'s own footing.
    help: Arc<Help>,
    /// The runbooks: their worker, the queue window requests are served from, the providers an
    /// edition registered. Shared with the MCP listener's `kubiq-runbook` server.
    runbooks: crate::runbook::Handle,
    /// The test worker (`crate::tests`): configurations, trees and runs. Shared with the MCP
    /// listener's `kubiq-tests` server, so an agent's run and a window's are the same runs.
    tests: crate::tests::Tests,
    /// Project discovery (`crate::discovery`): each project's draft and the sections. Shared with
    /// the MCP listener's `kubiq-discovery` server.
    discoveries: crate::discovery::Discoveries,
    /// The figures each agent drew (`crate::figures`). Shared with the MCP listener's
    /// `kubiq-figure` server and with every conversation's pump.
    figures: crate::figures::Figures,
    /// The canvases each agent opened (`crate::canvas`), on the same footing.
    canvases: crate::canvas::Canvases,
    /// The extension handlers an edition registered (`D265`). Empty in the base.
    exts: crate::ext::Registry,
    /// The notebooks: one document and at most one kernel per open `.ipynb`, shared by every
    /// window and by the `kubiq-notebook` server.
    notebooks: crate::notebook::Notebooks,
    /// The directory the host reserves for the interface, told to each window as it attaches and
    /// never composed by it. Reserved once here, because it belongs to no project and outlives
    /// every window.
    shared_workarea: String,
    /// Which agent types can run here, and the composer that turns one into a launch.
    agents: Agents,
    /// The on-disk cache of what each harness answered about its own models/reasoning levels,
    /// keyed on the harness binary's own version string. `Arc` because the discovery thread
    /// cannot borrow `&self` — the same constraint that made model discovery a free function.
    catalogue: Arc<FileHarnessCache>,
    /// Kubiq's track of the harness conversations it ran, joined into every
    /// [`Message::HarnessHistory`]. `Arc` because the naming and listing threads use it too.
    history: Arc<crate::history::HistoryTracks>,
    /// The thread that reads and writes a project's files. Nothing in the file family touches disk
    /// on this thread: a cold `read_dir` here would stall every pane's keystrokes behind it.
    files: Files,
    /// A project's knowledge-base sources, and a git one's fetch. Listing and reading still go
    /// through [`Self::files`] — nothing here touches disk either — but the source list and its
    /// state are this family's own, on no project's catalogue record.
    ///
    /// `Arc` because the MCP listener's `kubiq-kb` server holds the same service on its own thread:
    /// the `Syncing`/`Failed` overrides live in memory, so a second `Kb` would answer a state this
    /// one has never heard of.
    kb: Arc<Kb>,
    /// A project's databases: the saved connections, their sealed passwords, and the sessions that
    /// run SQL. Every driver call blocks, so none runs here — a tab's work is on that tab's own
    /// thread, and this only hands the message over with the addresses to answer to.
    db: crate::db::Db,
    /// A project's object stores (`crate::data`): the same hand-over as `db`, for the `Store*`
    /// family.
    data: crate::data::Data,
    /// A project's API collections (`crate::api`): the same hand-over, and one thread per send.
    api: crate::api::Api,
    /// The thread that reads a project's repository. A status walk is seconds on a large tree, and
    /// seconds here would stall every pane behind it.
    git: Git,
    /// The thread that walks a project's files for content search. Long-running by nature, so it
    /// has its own queue: a search behind a slow one would stall every folder expand.
    search: Search,
    /// The full-text index, one open per project that keeps one.
    index: crate::index::Index,
    /// The threads that answer the nav family: definitions, references, symbol lists.
    nav: crate::nav::Nav,
    /// Every nav request still running, so `CancelNav` can stop it. The flag is the search
    /// family's: a cancel request, and "this request is over" once the worker sets it.
    /// [`Self::reap_navs`] drops entries where it is already set, every turn of the run loop.
    active_navs: HashMap<NavId, ActiveNav>,
    /// The thread that asks a provider how much of an account's plan is left. A probe is a
    /// blocking HTTPS call to an endpoint that rate-limits, so it never happens on this thread.
    quota: crate::quota::Quota,
    /// What each account last read. In memory and never written down: unlike spend, what is left
    /// is re-derivable by asking again, so a restart re-probes — see [`crate::quota`].
    quotas: crate::quota::Quotas,
    /// The thread that posts the user's report to whatever destination this build was compiled
    /// with. A blocking HTTPS call, so it is a thread for [`crate::quota`]'s reason.
    feedback: crate::feedback::Feedback,
    /// Kubiq updating itself: a worker thread of its own, broadcasting its state to every window.
    updates: crate::updates::Updater,
    /// One live search per project. The flag means two things: a cancel request, set when a
    /// second search for the same project arrives or `CancelSearch` names this one; and "this
    /// search is over", set by the worker itself when it finishes, cancelled or not. `search_job`
    /// reaps entries where the flag is already set, the one place that mints them.
    active_searches: HashMap<ProjectId, (SearchId, Arc<AtomicBool>)>,
    /// The backend that writes a suggestion. Held rather than selected per request: a backend can
    /// mean an FFI handle and a loaded model, which is expensive enough to keep, where every other
    /// setting here is re-read from `self.settings.host()` at each use. Rebuilt when a
    /// `SetSettings` write changes the provider, which is the only thing that can change it.
    assist: Arc<dyn Assist>,
    /// The configured API providers: their records, their keys and their cached model lists. Held
    /// beside `assist` rather than inside it, because a provider exists whether or not it is the
    /// one a suggestion currently runs on — and because it is also what lends `select` a key.
    ai_providers: Providers,
    /// One flag per suggestion asked for, flipped by `CancelSuggest`. Reaped the way
    /// `active_searches` is: the worker sets the flag on its way out too, so an entry whose flag is
    /// already set is over and can be dropped when the next suggestion mints one.
    active_suggests: HashMap<SuggestId, Arc<AtomicBool>>,
    /// The bell's history and the mute rules over it. Held here rather than per window because a
    /// rule set in one window governs every window, and because the desktop must be told about an
    /// event once however many windows are open.
    notifications: notifications::Centre,
    /// One filesystem watch per window per open project. Keyed by both because a project is open
    /// in exactly one window and a window shows one project at a time — there is no
    /// `CloseProject` message, so replacing a client's entry when it opens another project is how
    /// the old watch stops.
    watchers: HashMap<(ClientId, ProjectId), watch::Watcher>,
    /// Git handle releases waiting for a project no window watches (`git::release`).
    git_releases: git::release::Releases,
    /// Anything the catalogue wanted said before a window existed to hear it — a corrupt store,
    /// most usefully. Delivered to the first window that attaches.
    pending: Vec<Reply>,
    /// Which project each pane belongs to, so a pane opening or ending changes a count the picker
    /// draws.
    pane_projects: HashMap<PaneId, ProjectId>,
    /// Each harness pane's handle (`claude 2`), minted by `unique_name` over the same namespace
    /// as the project's conversations — see `taken_names`. A shell or a tool pane has none here.
    pane_handles: HashMap<PaneId, String>,
    /// Which session each pane belongs to, so `stats()` can count live sessions. Kubiq's sense of
    /// session — a named grouping of panes — not the harness library's resumable conversation.
    pane_sessions: HashMap<PaneId, SessionId>,
    /// Which tool each pane started by [`Message::RunTool`] is running, so a tool marked
    /// `single_instance` can be refused a second pane. Only tool panes have an entry, and it
    /// goes with the pane in [`Self::pane_gone`].
    ///
    /// Here rather than in a window, because a window only sees its own panes and the rule is
    /// "one run at a time" on the machine, not one per window.
    pane_tools: HashMap<PaneId, ToolId>,
    /// The runner sources a scan asks, shared with the scan's worker thread. Handed in at boot.
    runners: Arc<crate::runners::Registry>,
    /// Each project's discovered runner targets, as the last finished scan read them. Never
    /// written to a store: a target is read again, and [`Self::find_tool`] resolves a run of one
    /// from here.
    discovered: HashMap<ProjectId, Discovered>,
    /// Projects with a scan in flight — one each, so a window asking in a loop starts one thread.
    scanning: HashSet<ProjectId>,
    /// The project each window last asked the tools of, so a scan that finishes later can say its
    /// answer again to exactly the windows still looking at that project.
    tool_askers: HashMap<ClientId, ProjectId>,
    /// Where a scan's worker leaves its answer; drained by [`Self::collect_scans`] every turn of
    /// the run loop, and woken by a voice message so it is not left until the next tick.
    scans: (flume::Sender<Scanned>, flume::Receiver<Scanned>),
    /// Where a workspace create, adopt or remove leaves its outcome; drained by
    /// [`Self::collect_workspaces`] every turn of the run loop (D249).
    workspace_done: (
        flume::Sender<git::worktree::Done>,
        flume::Receiver<git::worktree::Done>,
    ),
    /// Workspace roots with a remove queued on the git thread. A pane or a conversation that
    /// starts in one is refused, because its folder is about to go. An id is added when the job
    /// is queued and taken away in [`Self::collect_workspaces`] on either outcome.
    removing: HashSet<ProjectId>,
    /// Mission launches and agents' bound `create_workspace` calls waiting for the workspace
    /// bound to the key while it is being made (D252), so one create serves them all. Taken in
    /// [`Self::workspace_ready`] or [`Self::workspace_failed`].
    provisioning: HashMap<(ProjectId, kubiq_proto::workspace::WorkspaceBinding), Vec<BoundWaiter>>,
    /// The agents' workspace tools (D252): the MCP listener's asks, drained by
    /// [`Self::collect_workspace_asks`] every turn of the run loop.
    workspace_asks: (
        flume::Sender<crate::mcp::WorkspaceAsk>,
        flume::Receiver<crate::mcp::WorkspaceAsk>,
    ),
    /// The `kubiq-agents` tools' asks, drained by [`Self::collect_agents_asks`].
    agents_asks: (
        flume::Sender<crate::mcp::AgentsAsk>,
        flume::Receiver<crate::mcp::AgentsAsk>,
    ),
    /// The projects each window holds, from [`Message::ProjectsHeld`].
    held_projects: HashMap<ClientId, Vec<ProjectId>>,
    /// The session of each window and the saved remotes that serve its projects, from the same
    /// message. What the host needs to start an agent for the window (`D327`).
    window_facts: HashMap<ClientId, (SessionId, Vec<(ProjectId, String)>)>,
    /// The projects that the user let an agent open or create, until the window has them (`D328`).
    proposed: Vec<cross::Proposed>,
    /// The reads for the Info panel that run now, one for each agent (`D335`).
    inspections: HashMap<AgentId, std::thread::JoinHandle<()>>,
    /// What runs the calls that the user accepted for another project.
    cross: crate::mcp::CrossReach,
    /// What each conversation does now ([`crate::digest`]), from its first launch in this run
    /// until it ends. It outlives the process, so an unloaded conversation still answers.
    digests: HashMap<AgentId, crate::digest::Shared>,
    /// The agents that work with other agents: lineage, inboxes and approvals.
    crew: crate::crew::Crew,
    /// The spaces of the windows, an engine each (`D312`).
    spaces: crate::spaces::Spaces,
    /// What the spaces ask of the catalogue, drained by [`Self::collect_spaces_asks`] every turn of
    /// the run loop.
    spaces_asks: flume::Receiver<crate::spaces::SpacesAsk>,
    /// The agents' code navigation tools (`kubiq-nav`): the MCP listener's asks for a root's
    /// [`crate::nav::Scope`], drained by [`Self::collect_code_asks`] every turn of the run loop.
    code_asks: (
        flume::Sender<crate::mcp::CodeAsk>,
        flume::Receiver<crate::mcp::CodeAsk>,
    ),
    panes: HashMap<PaneId, Pty>,
    /// Which window owns which pane, recorded when the pane is spawned. This is the whole routing
    /// table: everything a pane emits goes to its owner, and nobody else may drive it.
    owners: HashMap<PaneId, ClientId>,
    /// The handle that re-addresses a pane's own reader and reaper, for every pane that belongs to
    /// a project.
    ///
    /// `owners` decides what the coordinator sends and what it accepts, both resolved per message;
    /// a pane's reader has neither, because it holds one mailbox for the life of the harness and
    /// runs on its own thread. So a project moving between windows has two halves, and this is the
    /// other one — see [`Self::adopt_project`]. A login pane has no entry: it belongs to no
    /// project and there is nothing that could move it.
    pane_addresses: HashMap<PaneId, MovingAddress>,
    /// Which pane each window says has focus. Exactly one per window — two attached windows have
    /// two focused panes, and neither is more focused than the other.
    focused: HashMap<ClientId, PaneId>,
    /// The agents being talked to, keyed by the id that multiplexes them onto the bus. One entry
    /// is one harness on one pump thread.
    conversations: HashMap<AgentId, Conversation>,
    /// Which project and window each conversation belongs to — the same routing table the panes
    /// have, for the same two reasons: a reply goes to the window that asked, and a project's
    /// count changes when one ends.
    conversation_owners: HashMap<AgentId, (ClientId, ProjectId)>,
    /// What the user said on annotated documents, waiting for the agent bound to them — at most
    /// one pending prompt per agent, delivered when the agent is live and idle (`D207`).
    doc_queue: crate::plan::queue::DocQueue,
    /// When each agent whose doc prompt was refused may be tried again, and the wait after that —
    /// doubled per refusal, so a broken input is not retried, logged and broadcast every poll.
    doc_backoff: HashMap<AgentId, (Instant, Duration)>,
    /// Ask answers that open a turn (`D175`) on a conversation whose turn in flight cannot take
    /// one (`D234`), by agent, with the window that answered — sent as one turn by the run loop
    /// once that turn ends, dropped if the conversation goes first.
    held_answers: HashMap<AgentId, (ClientId, Vec<String>)>,
    /// The outcome reports of confirmed database writes (`D262`), by agent: the settling thread
    /// sends each one here and wakes the run loop. [`Self::collect_settled_writes`] delivers it as
    /// an ask answer is delivered ([`Self::answer_as_turn`]), so a turn in flight holds it.
    settled_writes: SettledWrites,
    /// Every question an agent has put to the user and not yet had an answer to. `Arc` because
    /// the MCP listener parks its tool calls on the same table this thread answers into — the two
    /// halves of an ask never meet anywhere else (`D138`, [`crate::ask`]).
    asks: Arc<crate::ask::Asks>,
    /// Every dialog an agent registered for the end of its turn and not yet had an answer to.
    /// `Arc` for the reason [`Self::asks`] is, and between the same threads: the MCP listener arms
    /// a row, the conversation's pump raises it at the turn boundary, and this thread turns the
    /// answer into the next turn's prompt (`D175`, [`crate::armed`]).
    armed: Arc<crate::armed::Armed>,
    /// The SQL servers' reach, kept for the database writes an agent filed for the user's
    /// confirmation (`D262`): an answer decides one, and a settled batch runs the applied ones.
    sql: crate::mcp::SqlReach,
    /// The object-store servers' reach, kept for the storage changes an agent filed for the user's
    /// confirmation, on the database writes' path (`D262`).
    store_mcp: crate::mcp::store::StoreReach,
    /// Armed dialogs that are a cell document's run gate: the answer is also that document's
    /// decision (`Message::ArmCellGate`).
    cell_gates: HashMap<kubiq_proto::ids::AskId, (ProjectId, AgentId, String, String, String)>,
    /// Every `kubiq-browser` command an agent is waiting on a window for. `Arc` for [`Self::asks`]'s
    /// reason: the listener's call thread waits in it, this thread addresses and releases.
    browser_commands: Arc<crate::browser::Commands>,
    /// Every `kubiq-remote` call an agent is waiting on a window to relay to its drone — the
    /// browser commands' table and reason, keyed by `RemoteCallId` (`D226`).
    remote_calls: Arc<crate::mcp::RemoteCalls>,
    /// The per-project browsing history, on a worker thread of its own.
    browser_history: crate::browser::History,
    /// Every live HTTP publish: one static file server per published folder, runtime only.
    /// Dropping it stops them all, so a host that ends takes its ports with it.
    publishes: crate::publish::Publishes,
    /// Every live share through a Send server, runtime only. Each one runs on a thread of its
    /// own, and the owner tokens that delete them remotely are held here and nowhere else.
    shares: crate::share::Shares,
    /// The launch recipe for every agent this window has asked for, kept for the agent's whole
    /// life rather than only until its first launch. Before a first [`Message::PromptAgent`] it is
    /// what P3's loader is waiting on; after `UnloadConversation` it is what
    /// `ResumeConversation` (or the next `PromptAgent`) relaunches from. Only
    /// [`Message::EndConversation`] removes an entry — a live agent's own row stays put beside its
    /// [`Self::conversations`] one, holding the picks (`chosen_model` and friends) a relaunch must
    /// not lose.
    pending_conversations: HashMap<AgentId, PendingConversation>,
    /// The sign-ins running in a pane, keyed by it. Whether one worked is only answerable once
    /// its process has exited, so what the answer needs is parked here until then — the same
    /// shape `active_searches` uses, and forgotten the same way.
    logins: HashMap<PaneId, PendingLogin>,
    /// The panes an extension handler asked for (`crate::ext::PaneOpener`): whose they are, the
    /// handler's own tag, and the exit code once there is one. They belong to no project.
    ext_panes: HashMap<PaneId, ExtPane>,
    /// The panes extension handlers and their threads ask for, drained by
    /// [`Self::collect_ext_panes`] every turn of the run loop.
    ext_pane_asks: (
        flume::Sender<crate::ext::PaneAsk>,
        flume::Receiver<crate::ext::PaneAsk>,
    ),
    /// The device-code sign-ins under way, by harness and account, and the window that asked —
    /// the one their outcome goes to. A second ask for the same pair replaces the first's window.
    device_logins: HashMap<(String, String), ClientId>,
    /// When this coordinator started, which is what the stats screen calls uptime. Nothing else
    /// measured elapsed time before, so this is where it comes from.
    // ponytail: measured from the coordinator's thread rather than from `main`. The difference is
    // the few milliseconds spent finding the config root, which nobody reading "uptime 4m" can
    // perceive; move it to `main` and pass it in if a figure in milliseconds ever matters.
    started: Instant,
    /// When the loaded task files were last compared to disk, which is what paces
    /// [`Self::sync_tasks_due`].
    tasks_synced: Instant,
    /// When the conversations were last looked at for an idle one, which is what paces
    /// [`Self::unload_idle`].
    idle_checked: Instant,
    /// Every conversation started since this run began, including the ones that have since ended.
    /// A counter rather than a length, because what it counts is gone. A relaunch of the same
    /// agent counts again, deliberately: it is a second harness process on a second pump thread,
    /// which is what the figure beside "live" is comparing against.
    agents_this_run: usize,
    /// What the agents have spent. `None` when the database could not be opened — an unwritable
    /// config root costs the user their token history, never their session.
    usage: Option<Arc<Usage>>,
    /// Machine facts for `HostInfo` / `Stats`, refreshed by the metadata sampler thread every
    /// twenty seconds (`crate::host_meta`). Shared rather than copied because the sampler owns
    /// the write half; both readers take the lock for one clone and never hold it.
    meta: Arc<Mutex<HostMeta>>,
    /// The loopback listener behind Kubiq's own MCP servers, held for the life of the process the
    /// way the worker handles above are: dropping it stops the serving thread, so a host that
    /// goes takes its port with it rather than leaving one answering for agents that are gone.
    /// `None` when the port would not bind, which is a build with no injected servers and not a
    /// failure — the warning was said at startup.
    #[allow(
        dead_code,
        reason = "held for its Drop; the URL is read once, at construction"
    )]
    mcp: Option<crate::mcp::Serving>,
}

/// A conversation the window asked for and the harness has not yet answered — registered so the
/// UI can draw it with a loader while its harness's models are discovered, instead of starting it.
/// [`Coordinator::conversations`] is where an agent moves once the harness actually exists.
#[derive(Clone)]
struct PendingConversation {
    project_id: ProjectId,
    agent_type: String,
    account: Option<String>,
    /// The saved setup this conversation was started from, passed through to the library's
    /// `resolve` at launch. Its model and mode are *also* copied into the `chosen_*` fields
    /// below, because those outrank a definition inside `resolve`.
    definition: Option<String>,
    /// As [`ConverseOptions::bare`].
    bare: bool,
    cwd: PathBuf,
    /// Set by a `SetAgentConfig{config_id: "model", ..}` before launch. `None`, or an empty
    /// string, both mean "whatever this harness defaults to" — no `--model` flag at all.
    chosen_model: Option<String>,
    /// Set by a `SetAgentConfig{config_id: "thinking", ..}` before launch. Same `None`/empty
    /// convention as `chosen_model`: no `--effort`-equivalent flag at all.
    chosen_thinking: Option<String>,
    /// Set by a `SetAgentConfig{config_id: "mode", ..}` before launch. Same `None`/empty
    /// convention as `chosen_model`: no `--permission-mode`-equivalent flag at all.
    chosen_mode: Option<String>,
    /// The model catalogue this agent's discovery answered, refreshed by a synchronous cache
    /// re-read whenever the picked model changes (see the `SetAgentConfig` "model" arm) — a
    /// level is per model, so recomputing the thinking picker needs the whole catalogue, not
    /// just the one id that changed.
    catalogue: Vec<CachedModel>,
    /// Where the real pump's own sequence counter picks up, so a message sent before launch (the
    /// model-discovery thread's `ConfigOptions`, always seq 1) and the harness's first frame after
    /// it are one unbroken sequence.
    next_seq: u64,
    /// What the user first asked this conversation, held for the naming pass and nothing else.
    ///
    /// Set by the first [`Message::PromptAgent`] and cleared when the naming has been asked for.
    /// It lives on this row rather than beside the `Conversation` because a one-shot harness has
    /// no `Conversation` between turns, and the prompt has to outlive that gap.
    opening_prompt: Option<String>,
    /// Whether the naming pass has run for this conversation.
    ///
    /// Set whether it produced a name or not: a conversation is named once, and a provider that
    /// would not answer must not be asked again every half-second for as long as the agent lives.
    named: bool,
    /// The last title the harness named itself with that was put on the live `WorkAgent`.
    ///
    /// What lets a harness retitle itself without ever overwriting a rename or a generated
    /// title: its next title is adopted only while the agent's current one is still this (or
    /// there is none). In memory only, so after a restart the restored title holds.
    harness_title: Option<String>,
    /// The harness's own session id, as the last process to run this conversation reported it.
    ///
    /// **This is what makes a one-shot harness converse.** Such a harness answers once and exits,
    /// so the next turn is a new process — and the only thing joining the two is this id, handed
    /// back to the library as the run's resume. `None` before the first run, and for a harness
    /// that named none.
    resume: Option<String>,
    /// Whether the next launch forks [`Self::resume`] rather than continuing it — set by a fork,
    /// cleared the moment the fork's own harness names its session, so a relaunch after that
    /// continues the fork rather than forking the source again.
    fork: bool,
    /// Whether the window holds none of this conversation's transcript, so the next launch's
    /// replayed history is what draws it — set by a revive (a restart's re-attach, or a fork),
    /// cleared by the launch that succeeds. Every other relaunch is an unload and a resume in the
    /// same run, where the window still holds it all and the replay is dropped
    /// ([`crate::conversation::without_history`]).
    redraw: bool,
    /// The MCP servers this conversation asked for, from [`Message::StartConversation::mcps`],
    /// carried through to [`ConverseOptions::mcps`] on every launch and relaunch.
    mcps: Vec<String>,
    /// The skills this conversation asked for, from [`Message::StartConversation::skills`],
    /// carried through to [`ConverseOptions::skills`] the same way.
    skills: Vec<String>,
    /// The extra read-write folders this launch asked for, from
    /// [`Message::StartConversation::grants`], carried through to [`ConverseOptions::extra_rw`].
    extra_rw: Vec<String>,
    /// The sandbox policies this launch picked, from [`Message::StartConversation::policies`],
    /// carried through to [`ConverseOptions::policies`] the same way.
    policies: Vec<String>,
    /// As [`ConverseOptions::exact`]: set by [`Coordinator::update_conversation_setup`].
    exact: bool,
    /// The saved remote this conversation is bound to, from
    /// [`Message::StartConversation::remote`]: registered on its MCP row so every `kubiq-remote`
    /// call names it, and turned into the run's remote instructions on every launch (`D226`).
    remote: Option<RemoteBinding>,
    /// The system prompt this conversation asked for, from
    /// [`Message::StartConversation::system_prompt`], carried through to
    /// [`ConverseOptions::system_prompt`] on every launch. Persisted on the conversation row and
    /// the history track, so a revive or a resume places it again.
    system_prompt: Option<kubiq_proto::messages::SystemPromptPick>,
    /// What goes after the first message, once: the prompt of a definition whose harness takes no
    /// system prompt. Only an agent that the host started has one.
    opening: Option<String>,
}

/// The library's form of a system prompt pick.
fn library_prompt(
    pick: &kubiq_proto::messages::SystemPromptPick,
) -> agent_manager::spec::SystemPrompt {
    use agent_manager::spec::SystemPromptMode as Library;
    use kubiq_proto::messages::SystemPromptMode as Proto;
    agent_manager::spec::SystemPrompt {
        text: pick.text.clone(),
        mode: match pick.mode {
            Proto::Replace => Library::Replace,
            Proto::Append => Library::Append,
        },
    }
}

/// An agent's binding to a saved remote host: the id the calls carry, and the label its working
/// folder and its instructions name.
#[derive(Clone, Debug)]
struct RemoteBinding {
    id: String,
    label: String,
}

/// The paths of the read-write grants a launch carried. A grant on a start is a write grant by
/// contract; a read-only one is dropped rather than widened or honoured differently.
fn rw_paths(grants: Vec<kubiq_proto::settings::Grant>) -> Vec<String> {
    grants
        .into_iter()
        .filter(|grant| grant.write)
        .map(|grant| grant.path)
        .collect()
}

/// The policy list as the wire carries it. A repository that cannot be read lists as empty, with
/// the reason logged: the windows' lists stay as they were rather than failing a refresh.
fn policies_message(store: &agent_manager::policy::PolicyStore) -> Message {
    let policies = store.list().unwrap_or_else(|error| {
        tracing::warn!("The policies could not be listed: {error:#}");
        Vec::new()
    });
    Message::Policies {
        policies: policies.into_iter().map(crate::policy::info).collect(),
    }
}

fn policy_error(error: anyhow::Error) -> Message {
    Message::PolicyError {
        error: format!("{error:#}"),
    }
}

/// Whether a mutation's replies carry a refusal.
fn failed(replies: &[Reply]) -> bool {
    replies
        .iter()
        .any(|reply| matches!(reply.message(), Message::PlanError { .. }))
}

/// `base`, then `base 2`, `base 3` … — the first that nothing in `taken` is wearing. A counter
/// from the second occurrence onward, per project, so the first `claude` is just `claude` and a
/// closed `claude 2` is reused rather than skipped.
fn unique_name(base: &str, taken: &[String]) -> String {
    if !taken.iter().any(|name| name == base) {
        return base.to_string();
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base} {n}");
        if !taken.iter().any(|name| name == &candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Change one field of a live conversation's `WorkAgent`, refresh its MCP identity to match, and
/// tell every window with an `AgentChanged`.
///
/// A free function rather than a method because the naming thread calls it too: the title it
/// writes has to land on the live record (or the next `AgentChanged` from anywhere reverts it,
/// T-283's B1), and that thread holds no `&self`. The identity is refreshed on every call, not
/// only on a naming — it is one map write, and a field that changed is the only reason to be here.
fn publish_live_agent(
    work: &crate::work::Handle,
    registry: &crate::mcp::Registry,
    everyone: &kubiq_proto::bus::Mailbox,
    project_id: ProjectId,
    agent_id: AgentId,
    set: impl FnOnce(&mut WorkAgent),
) {
    let changed = work
        .lock()
        .live_agent_mut(project_id, agent_id)
        .map(|agent| {
            set(agent);
            Box::new(agent.clone())
        });
    if let Some(agent) = changed {
        registry.set_name(&agent_id.to_string(), agent.title_or_handle());
        everyone.send(Message::AgentChanged { project_id, agent });
    }
}

/// A refusal in the host settings layer, which is the layer the ssh profiles live in.
fn settings_error(error: String) -> Reply {
    Reply::Asker(Message::SettingsError {
        layer: SettingsLayer::Host,
        error,
    })
}

/// The host layer's whole record, to every window: settings are drawn wherever one is open, and a
/// flag that moved here moved for all of them.
fn host_settings(host: &kubiq_proto::settings::HostSettings) -> Reply {
    Reply::Everyone(Message::Settings {
        layer: SettingsLayer::Host,
        value: serde_json::to_string(host).ok(),
    })
}

/// Now, in epoch milliseconds — the unit a stored credential's own expiry is in.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The models (with reasoning levels folded in) `agent_type` will answer for `account`, resolved
/// directly against the library rather than through [`crate::agent::Agents::discover_models`] —
/// this runs on a one-off thread with no borrow of `self`, and `Agents` cannot be shared there
/// while `Message::SetSettings` still needs `&mut` access to it for `set_isolate`.
///
/// Cached on the harness binary's own `version()` string: a hit skips both probes entirely; a
/// miss joins `discover_models()` (fatal on failure — no models is nothing to offer) with
/// `discover_thinking()` (**not** fatal — models with no reasoning knob are the normal case, so a
/// failure there just means every model comes back with empty `levels`), then writes the cache.
/// `version()` failing or answering empty bypasses the cache entirely (no read, no write) —
/// an unversioned entry would survive the very upgrade it exists to be invalidated by.
fn probe_catalogue(
    agent_type: &str,
    account: &str,
    commands: &BTreeMap<String, String>,
    cache: &FileHarnessCache,
) -> anyhow::Result<Vec<CachedModel>> {
    let harness = agent_manager::harness::resolve(agent_type)
        .ok_or_else(|| anyhow::anyhow!("unknown agent type '{agent_type}'"))?;
    crate::agent::with_commands(commands, || {
        let version = harness.version().ok();
        probe_models(harness.as_ref(), account, version, cache)
    })
}

/// The same probe, plus why the harness cannot be read, as one line for the user: the command
/// that starts it does not run, or its model list failed. `commands` are the user's own, and the
/// one for this harness is then the one that has to run.
fn probe_harness(
    agent_type: &str,
    account: &str,
    commands: &BTreeMap<String, String>,
    cache: &FileHarnessCache,
) -> (Vec<CachedModel>, Option<String>) {
    let Some(harness) = agent_manager::harness::resolve(agent_type) else {
        return (Vec::new(), Some(format!("Unknown harness: {agent_type}")));
    };
    let version = crate::agent::with_commands(commands, || harness.version());
    let broken = match commands.get(agent_type) {
        Some(command) => crate::agent::command_problem(command),
        None => version.as_ref().err().map(|error| format!("{error:#}")),
    };
    // A harness that does not run is not asked for its models: that repeats the failure.
    if let Some(broken) = &broken {
        return (Vec::new(), Some(one_line(broken)));
    }
    let models = crate::agent::with_commands(commands, || {
        probe_models(harness.as_ref(), account, version.ok(), cache)
    });
    match models {
        Ok(models) => (models, None),
        Err(error) => {
            let error = format!("Model list not read: {error:#}");
            (Vec::new(), Some(one_line(&error)))
        }
    }
}

/// `text` on one line and short enough for a settings row. A harness that fails can print a page.
fn one_line(text: &str) -> String {
    const MAX: usize = 300;
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = line.char_indices().nth(MAX) {
        line.truncate(end);
        line.push('\u{2026}');
    }
    line
}

/// [`probe_catalogue`] once the version is known.
fn probe_models(
    harness: &dyn agent_manager::harness::Harness,
    account: &str,
    version: Option<String>,
    cache: &FileHarnessCache,
) -> anyhow::Result<Vec<CachedModel>> {
    let agent_type = &harness.id();
    let version = version.filter(|v| !v.is_empty());
    if let Some(version) = &version
        && let Some(hit) = cache.get(agent_type, account, version)
    {
        return Ok(hit);
    }

    let models = harness.discover_models()?;
    let thinking = harness.discover_thinking().unwrap_or_default();
    let merged: Vec<CachedModel> = models
        .into_iter()
        .map(|model| {
            let levels = thinking.get(&model.id).cloned().unwrap_or_default();
            CachedModel {
                id: model.id,
                description: model.description,
                default: model.default,
                levels: levels
                    .levels
                    .into_iter()
                    .map(|level| crate::store::harness::CachedLevel {
                        value: level.value,
                        label: level.label,
                        description: level.description,
                    })
                    .collect(),
                default_level: levels.default_level,
            }
        })
        .collect();

    if let Some(version) = &version {
        cache.put(agent_type, account, version, merged.clone());
    }
    Ok(merged)
}

/// The default model id: the one flagged `default`, else the first, else empty (no models at
/// all). Shared by [`model_config_option`] (its `current`) and the caller feeding a chosen-model
/// id to [`thinking_config_option`] before the user has picked one.
fn default_model_id(models: &[CachedModel]) -> String {
    models
        .iter()
        .find(|model| model.default)
        .or_else(|| models.first())
        .map(|model| model.id.clone())
        .unwrap_or_default()
}

/// The one `model` [`ConfigOption`] a pending agent's picker gets: a select filled from what the
/// harness discovered, or — when it could not answer — a single "Default" choice. Per
/// `_docs/inbox/completed/agent-setup.md`'s P3: "one that cannot answer must offer 'whatever it defaults to'
/// rather than an empty picker." An empty `current`/`value` is what tells `launch_pending` to pass
/// no `--model` flag at all.
///
/// `chosen` is preselected as `current` when it names one of `models` — the caller's job is to
/// resolve that to the harness default (or the newly picked model) beforehand; a `chosen` that
/// matches nothing here (never remembered, or a model the harness dropped) falls back to
/// [`default_model_id`].
fn model_config_option(models: &[CachedModel], chosen: &str) -> ConfigOption {
    if models.is_empty() {
        return ConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: Some(
                "This harness's model list could not be read; it will use its own default."
                    .to_string(),
            ),
            category: Some(ConfigCategory::Model),
            value: ConfigValue::Select {
                current: String::new(),
                choices: vec![ConfigChoice {
                    value: String::new(),
                    name: "Default".to_string(),
                    description: None,
                    group: None,
                }],
            },
        };
    }

    let current = if models.iter().any(|model| model.id == chosen) {
        chosen.to_string()
    } else {
        default_model_id(models)
    };
    ConfigOption {
        id: "model".to_string(),
        name: "Model".to_string(),
        description: None,
        category: Some(ConfigCategory::Model),
        value: ConfigValue::Select {
            current,
            choices: models
                .iter()
                .map(|model| ConfigChoice {
                    value: model.id.clone(),
                    name: model.id.clone(),
                    description: model.description.clone(),
                    group: None,
                })
                .collect(),
        },
    }
}

/// The `thinking` [`ConfigOption`] for whichever model `chosen_model` names (falling back to the
/// default model, then the first, when `chosen_model` doesn't match one) — `None` when there is no
/// matching model or it has no reasoning levels at all, an absent picker rather than an empty
/// one, because a lone "Default" choice would claim a knob the harness does not have.
///
/// `chosen_thinking` is preselected as `current` only when the resolved model actually accepts
/// it — offering a level a model does not have is exactly what this design forbids — otherwise
/// `current` falls back to the model's own default (or first) level.
fn thinking_config_option(
    models: &[CachedModel],
    chosen_model: &str,
    chosen_thinking: &str,
) -> Option<ConfigOption> {
    let model = models
        .iter()
        .find(|model| model.id == chosen_model)
        .or_else(|| models.iter().find(|model| model.default))
        .or_else(|| models.first())?;
    if model.levels.is_empty() {
        return None;
    }
    let current = if model
        .levels
        .iter()
        .any(|level| level.value == chosen_thinking)
    {
        chosen_thinking.to_string()
    } else {
        model
            .default_level
            .clone()
            .unwrap_or_else(|| model.levels[0].value.clone())
    };
    Some(ConfigOption {
        id: "thinking".to_string(),
        name: "Thinking".to_string(),
        description: None,
        category: Some(ConfigCategory::ThoughtLevel),
        value: ConfigValue::Select {
            current,
            choices: model
                .levels
                .iter()
                .map(|level| ConfigChoice {
                    value: level.value.clone(),
                    name: level.label.clone(),
                    description: level.description.clone(),
                    group: None,
                })
                .collect(),
        },
    })
}

/// The `mode` [`ConfigOption`] for `agent_type`, from its fixed, non-probed [`agent_manager::
/// harness::Harness::modes`] list — `None` when the harness offers no choice (opencode and
/// Copilot today), an absent picker rather than an empty one. `current` is always empty: no mode
/// is a harness default the way a model or a reasoning level is, so nothing is preselected —
/// leaving it unset is what tells `launch_pending` to pass no mode flag at all.
fn mode_config_option(agent_type: &str, chosen: &str) -> Option<ConfigOption> {
    let modes = agent_manager::harness::resolve(agent_type)?.modes();
    if modes.is_empty() {
        return None;
    }
    Some(ConfigOption {
        id: "mode".to_string(),
        name: "Mode".to_string(),
        description: None,
        category: Some(ConfigCategory::Mode),
        value: ConfigValue::Select {
            current: chosen.to_string(),
            choices: modes
                .into_iter()
                .map(|mode| ConfigChoice {
                    value: mode.id,
                    name: mode.label,
                    description: mode.description,
                    group: None,
                })
                .collect(),
        },
    })
}

/// What a `SetAgentConfig{"model", ..}` on a pending agent has to answer with, or `None` when it
/// has nothing to say.
///
/// **The recomputed thinking picker is the only thing this re-send can tell the window.** A level
/// is per model, so offering one the newly picked model does not accept is exactly the lie this
/// design exists to prevent — and the level is reset to the new model's own default rather than
/// carrying the previous model's over. But the model list and the mode list cannot change by
/// picking a model, and `current` is the value the window itself just sent: when the levels come
/// out identical to what `shown_model`/`shown_thinking` already put on screen, the whole message
/// is a redundant round trip that redraws the picker already there.
///
/// Silent then; the *complete* set whenever anything did change, because a partial one would leave
/// a stale picker up.
fn config_options_after_model_pick(
    agent_type: &str,
    models: &[CachedModel],
    shown_model: &str,
    shown_thinking: &str,
    picked: &str,
) -> Option<Vec<ConfigOption>> {
    let shown = thinking_config_option(models, shown_model, shown_thinking);
    let options = build_config_options(agent_type, models, picked, "", "");
    (options.iter().find(|option| option.id == "thinking") != shown.as_ref()).then_some(options)
}

/// The model id the picker is showing: the user's pick, or — before any pick — the remembered
/// one when the catalogue still has it, and the harness's default otherwise.
///
/// Shared by the discovery thread's first advertisement and the `SetAgentConfig` arm that decides
/// whether a re-advertisement would say anything new; the two must resolve it the same way or the
/// comparison is against a picker that was never on screen.
fn advertised_model(models: &[CachedModel], chosen: Option<&str>, last_used: &str) -> String {
    if let Some(chosen) = chosen {
        return chosen.to_string();
    }
    if models.iter().any(|model| model.id == last_used) {
        last_used.to_string()
    } else {
        default_model_id(models)
    }
}

/// The full set of `ConfigOption`s a pending agent's picker gets, for `chosen_model` (the
/// remembered-or-default model id on the first send, the newly picked one on a
/// `SetAgentConfig{"model", ..}` re-send) and `chosen_thinking` (the remembered level on the
/// first send, empty on a re-send — a model change resets thinking to that model's own default,
/// see the call site): always `model`, plus `mode`/`thinking` whenever the harness/model actually
/// offers one.
fn build_config_options(
    agent_type: &str,
    models: &[CachedModel],
    chosen_model: &str,
    chosen_thinking: &str,
    chosen_mode: &str,
) -> Vec<ConfigOption> {
    let mut options = vec![model_config_option(models, chosen_model)];
    options.extend(mode_config_option(agent_type, chosen_mode));
    options.extend(thinking_config_option(
        models,
        chosen_model,
        chosen_thinking,
    ));
    options
}

/// A background agent that runs ([`Coordinator::launch_background`]).
struct Launched {
    bridge: Box<dyn agent_manager::io::IoBridge>,
    /// The project folder of the conversation that asked.
    folder: PathBuf,
    usage: Option<UsageMeter>,
}

/// How an illustrator is launched ([`Coordinator::illustrator_picks`]).
#[derive(Debug, PartialEq)]
struct IllustratorPicks {
    agent_type: String,
    account: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
    /// The definition the picks come from, for its trust check.
    definition: Option<String>,
}

/// Why a figure is not ready when its conversation went first.
const CHAT_CLOSED: &str = "The conversation was closed before this was ready.";

/// What model and thinking level a launch actually passes, given what the user picked and what
/// this harness was last launched with.
///
/// **A picker nobody touched still means something.** The option the window drew carried the
/// last-launched model as its `current`, so launching with no flag would run a different model
/// from the one on screen — and only `SetAgentConfig` ever fills `chosen_model`, so a session that
/// simply accepted the proposal would otherwise send nothing at all. The remembered value is
/// resolved here instead, which is what keeps the picker and the launch telling one story.
///
/// Both are validated rather than trusted: a remembered model that has since left the catalogue
/// falls back to no flag — the harness's own default — rather than naming a model that is gone;
/// and a level belongs to a *model*, never to a harness, so one the resolved model does not accept
/// is dropped, the same rule [`thinking_config_option`] follows when it offers them.
fn launch_picks(
    chosen_model: Option<&str>,
    chosen_thinking: Option<&str>,
    catalogue: &[CachedModel],
    last_model: &str,
    last_thinking: &str,
) -> (Option<String>, Option<String>) {
    let model = chosen_model
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .or_else(|| {
            catalogue
                .iter()
                .any(|model| model.id == last_model)
                .then(|| last_model.to_string())
        });
    let thinking = chosen_thinking
        .filter(|level| !level.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let resolved = model.as_deref()?;
            catalogue
                .iter()
                .find(|entry| entry.id == resolved)?
                .levels
                .iter()
                .any(|level| level.value == last_thinking)
                .then(|| last_thinking.to_string())
        });
    (model, thinking)
}

impl Coordinator {
    #[allow(clippy::too_many_arguments)]
    fn new(
        host: HostEnd,
        root: ConfigRoot,
        mut projects: Projects,
        work: Work,
        settings: Settings,
        providers: crate::tasksrc::Registry,
        runners: crate::runners::Registry,
        pending: Vec<Reply>,
        mut drones: crate::drone_modes::DroneModes,
        runbook_providers: crate::runbook::Registry,
        mcp_servers: crate::mcp::ext::Registry,
        test_adapters: kubiq_test::adapter::Registry,
        discovery_sections: crate::discovery::Registry,
        data_drivers: crate::data::Registry,
        layout_engines: crate::figures::Registry,
        html_figures: bool,
    ) -> Self {
        drones.bind(host.mailbox(To::Everyone));
        let runners = Arc::new(runners);
        // Shared with the MCP listener so an agent can read and write the same board a window
        // does, without asking this thread a question (`D120`).
        let work = crate::work::Handle::new(work);
        // The plan store has exactly one implementation, so it is built here rather than handed
        // in — [`Kb`] and [`Help`] below are on the same footing. It holds its own clone of `work`
        // to check a task's level before it hands out or accepts a plan; see `crate::plan`'s
        // module doc for why that does not mean `crate::mcp::PlanReach` holds one too.
        let plans = crate::plan::Handle::new(crate::plan::Plans::open(
            crate::store::plan::FilePlanStore::new(root.path.clone()),
            work.clone(),
        ));
        // The missions, on the plans' own footing and for the same reasons: one implementation, so
        // it is built here; a work handle of its own, because a mission *is* its parent task; the
        // plan service, for the first revision of a plan and the guidance document.
        let missions = crate::mission::Handle::new(crate::mission::Missions::open(
            work.clone(),
            plans.clone(),
            root.path.clone(),
            // How the MCP listener's half wakes the runner: `MissionSchedule` said into this same
            // inbox (`crate::mission`).
            host.voice(),
        ));
        // Kubiq's own MCP servers, on one loopback port for every agent this process will start.
        // Bound *before* the agents are built, because the URL a run is composed with is written
        // into the harness's configuration and never revisited — there is no later moment to tell
        // a run where the port is. A port that will not bind is said once, here, and every run
        // then composes with no injected servers rather than failing (`crate::mcp`).
        // Shared with the MCP listener for the same reason the board is: the `kubiq-kb` server
        // reads and writes the same sources a window does, and the in-flight sync states live in
        // this one object's memory.
        // A protected wiki's password is filed in the OS keychain through the connector family's
        // store, the one place Kubiq files secrets (`D206`).
        let kb = Arc::new(Kb::with_keychain(
            root.path.clone(),
            Arc::new(crate::connectors::store::Store::open(&root.path)),
            kb::vault::KdfParams::default(),
        ));
        // Reserved here rather than beside `web_assets` below: the MCP listener's `kubiq-help`
        // server needs it started before it can be handed to `mcp::start`, on the same footing as
        // the knowledge base above. It belongs to no project, and the interface is told a path
        // rather than a maybe — a root that will not take the directory is still named, because
        // what is kept there is a cache and downgrades rather than fails.
        let shared_workarea_path = crate::projects::reserve_shared_workarea(&root.path);
        let help = Arc::new(Help::new(std::path::PathBuf::from(&shared_workarea_path)));
        let mcp_agents = crate::mcp::Registry::new();
        // The parked questions, shared with the listener for the reason the knowledge base is:
        // `kubiq-ask`'s tool waits on this table from its own thread and this one answers into it.
        let asks = Arc::new(crate::ask::Asks::new());
        // The registered dialogs, shared the same way and with the same two halves — armed on the
        // listener's thread, raised on a pump's, answered on this one.
        let armed = Arc::new(crate::armed::Armed::new());
        // The browser commands, shared the same way: the `kubiq-browser` call thread waits in the
        // table, this one addresses each command and releases it on the window's reply.
        let browser_commands = Arc::new(crate::browser::Commands::new());
        // The remote calls, shared the same way and for the same reason.
        let remote_calls = Arc::new(crate::mcp::RemoteCalls::new());
        let browser_history =
            crate::browser::History::start(root.path.clone(), host.mailbox(To::Everyone));
        // The database family, built here so the SQL servers can be handed a handle on it: they run
        // on the listener's own threads and reach the same sessions and editors a window does
        // (`D202`). Settings are shared from here so a connection's SSH profile is read from them at
        // dial time.
        let settings = Arc::new(settings);
        let ssh_settings = settings.clone();
        let ssh_profile: crate::runbook::Profiles = Arc::new(move |id| {
            ssh_settings
                .host()
                .ssh_profiles
                .into_iter()
                .find(|profile| profile.id == id)
        });
        let db = crate::db::Db::new(root.path.clone(), ssh_profile.clone());
        // A Databricks connection may sign in through a Kubiq Entra connection.
        let token_settings = settings.clone();
        let token_store = Arc::new(crate::connectors::store::Store::open(&root.path));
        db.set_tokens(Arc::new(move |id, resource| {
            let record = token_settings
                .host()
                .connections
                .into_iter()
                .find(|held| held.id == id)
                .ok_or("the Kubiq connection of this connection no longer exists")?;
            crate::connectors::refresh::token_for(&token_settings, &token_store, &record, resource)
                .map_err(|error| error.to_string())
        }));
        // The object stores: the same SSH profiles for SFTP, and the connector family for a Kubiq
        // connection's token.
        let data = crate::data::Data::new(
            root.path.clone(),
            data_drivers,
            ssh_profile.clone(),
            Some(crate::data::cred::TokenReach {
                settings: settings.clone(),
                store: Arc::new(crate::connectors::store::Store::open(&root.path)),
            }),
        );
        let api = crate::api::Api::new(root.path.clone());
        // The PostgreSQL tool folders per major version, read from the settings at each search.
        let tool_settings = settings.clone();
        crate::db::utility::set_tool_dirs(Arc::new(move || {
            tool_settings.host_shared().pg_tool_dirs.clone()
        }));
        // The private copies a host that ended left behind, removed off this thread.
        let _ = std::thread::Builder::new()
            .name("kubiq-db-sweep".into())
            .spawn(crate::db::utility::Scratch::sweep);
        // The runbooks, built before the listener so `kubiq-runbook` reaches the same worker a
        // window does. A connection is an SSH profile of these settings, read at run time; a
        // secret's value is in the keychain, through the connector family's store.
        let runbooks = crate::runbook::Runbooks::start(
            root.path.clone(),
            host.mailbox(To::Everyone),
            Some(host.voice()),
            runbook_providers,
            Some(Arc::new(crate::runbook::HostResolver::new(
                ssh_profile,
                Arc::new(crate::connectors::store::Store::open(&root.path)),
                root.path.clone(),
            ))),
        );
        let notebooks = crate::notebook::Notebooks::start(
            root.path.clone(),
            host.mailbox(To::Everyone),
            host.voice(),
        );
        // The tests, built before the listener so `kubiq-tests` reaches the same worker a window
        // does.
        let tests =
            crate::tests::Tests::new(root.path.clone(), test_adapters, host.mailbox(To::Everyone));
        let discoveries = crate::discovery::Discoveries::new(
            root.path.clone(),
            discovery_sections,
            tests.clone(),
            host.mailbox(To::Everyone),
        );
        // The figures, on the same footing: `kubiq-figure` files them and the pumps place them.
        if html_figures {
            crate::mcp::catalogue::offer_html();
        }
        let figures = crate::figures::Figures::new(
            root.path.clone(),
            layout_engines,
            html_figures,
            settings.clone(),
            host.mailbox(To::Everyone),
            host.voice(),
        );
        // One set of places for the calls that wait on a window: the browser's and the figures'.
        let browser_reach = crate::mcp::BrowserReach::new(browser_commands.clone());
        // The canvases: `kubiq-canvas` opens them, and the pumps place their cards.
        let canvases = crate::canvas::Canvases::new(
            root.path.clone(),
            figures.clone(),
            settings.clone(),
            crate::mcp::FigureWindow::new(browser_reach.clone(), host.voice()),
            host.voice(),
            crate::canvas::runs::IDLE,
        );
        // The agents' workspace tools reach the run loop through this channel (D252).
        let workspace_asks = flume::unbounded();
        let agents_asks = flume::unbounded();
        let mut crew = crate::crew::Crew::default();
        crew.set_sessions(root.path.join("sessions"));
        // The agents' code navigation tools reach the run loop through this one.
        let code_asks = flume::unbounded();
        // The connections, whose store the spaces use too.
        let connectors = Connectors::new(settings.clone(), &root.path);
        // The spaces, built before the listener so `kubiq-spaces` reaches the engines of the windows.
        let (spaces_ask, spaces_asks) = flume::unbounded();
        let spaces = crate::spaces::Spaces::new(
            root.path.clone(),
            settings.clone(),
            connectors.store(),
            spaces_ask,
            host.voice(),
            crate::mcp::WorkAccess {
                work: work.clone(),
                everyone: host.mailbox(To::Everyone),
                wake: host.voice(),
                remote: crate::tasksrc::store::RemoteText::new(root.path.clone()),
            },
            missions.clone(),
        );
        // The agents' item tools reach the project providers, which are made after the servers.
        let item_tools = crate::tasksrc::projects::agents::Late::default();
        // The SQL servers' reach, kept here as well: a database write an agent asks for is armed
        // as its confirm dialog, and this thread decides it and runs it once applied (`D262`).
        let sql =
            crate::mcp::SqlReach::new(db.agent_handle(host.mailbox(To::Everyone)), armed.clone());
        // The object-store servers' reach, on the same footing: a storage change is confirmed.
        let store_mcp = crate::mcp::store::StoreReach::new(data.agent_handle(), armed.clone());
        let work_access = crate::mcp::WorkAccess {
            work: work.clone(),
            everyone: host.mailbox(To::Everyone),
            wake: host.voice(),
            remote: crate::tasksrc::store::RemoteText::new(root.path.clone()),
        };
        let plan_reach = crate::mcp::PlanReach {
            plans: plans.clone(),
            everyone: host.mailbox(To::Everyone),
            agents: mcp_agents.clone(),
        };
        let kb_reach = crate::mcp::KbReach {
            kb: kb.clone(),
            everyone: host.mailbox(To::Everyone),
        };
        let cross = crate::mcp::CrossReach {
            asks: agents_asks.0.clone(),
            voice: host.voice(),
            work: work_access.clone(),
            plan: plan_reach.clone(),
            kb: kb_reach.clone(),
            sql: Some(sql.clone()),
            services: [
                crate::mcp::tests_reach(tests.clone()),
                crate::mcp::workspaces_reach(workspace_asks.0.clone(), host.voice()),
            ]
            .into_iter()
            .chain(store_mcp.services())
            .collect(),
        };
        spaces.serve_stores(data.agent_handle());
        let mcp = crate::mcp::start(
            mcp_agents.clone(),
            host.voice(),
            Some(work_access),
            Some(plan_reach),
            // The missions, on the plans' own footing: one handle, shared with the listener
            // (`D120`).
            Some(crate::mcp::MissionReach {
                missions: missions.clone(),
                everyone: host.mailbox(To::Everyone),
            }),
            Some(kb_reach),
            Some(crate::mcp::HelpReach { help: help.clone() }),
            Some(crate::mcp::AskReach {
                asks: asks.clone(),
                armed: armed.clone(),
            }),
            Some(sql.clone()),
            Some(crate::mcp::ArchifyReach {
                everyone: host.mailbox(To::Everyone),
            }),
            Some(browser_reach.clone()),
            Some(crate::mcp::RemoteReach::new(remote_calls.clone())),
            Some(cross.clone()),
            [
                crate::mcp::runbook_reach(runbooks.clone()),
                crate::mcp::notebook_reach(notebooks.clone()),
                crate::mcp::tests_reach(tests.clone()),
                crate::mcp::discovery_reach(discoveries.clone()),
                crate::mcp::figure_reach(figures.clone(), browser_reach, host.voice()),
                crate::mcp::workspaces_reach(workspace_asks.0.clone(), host.voice()),
                crate::mcp::agents_reach(agents_asks.0.clone(), host.voice()),
                crate::mcp::cli::reach(),
                crate::mcp::projects_reach(agents_asks.0.clone(), host.voice(), kb.clone()),
                crate::mcp::code_reach(code_asks.0.clone(), host.voice()),
                crate::mcp::spaces_reach(spaces.clone()),
                crate::tasksrc::projects::agents::reach(item_tools.clone()),
            ]
            .into_iter()
            .chain(store_mcp.services())
            .chain(crate::mcp::canvas_reach(canvases.clone()))
            // An edition's servers (`D268`): into the catalogue, and served the same way.
            .chain(mcp_servers.services(crate::mcp::ext::Reach {
                everyone: host.mailbox(To::Everyone),
                sql: sql.clone(),
                db: db.reach(),
            }))
            .collect(),
        )
        .inspect_err(|error| {
            tracing::warn!("Kubiq's own MCP servers are not available: {error:#}");
        })
        .ok();
        if let Some(mcp) = &mcp {
            spaces.serve_tools(mcp.desk());
        }

        // A run directory outlives its pane only when Kubiq did not get to close it, and no pane
        // from a previous process is still running, so the sweep happens once here.
        let acp_voice = host.voice();
        let mut agents = {
            let host = settings.host();
            let mut agents = Agents::new(root.path.clone(), host.isolate_agents);
            agents.set_policy(host.agent_home.clone(), host.extra_grants.clone());
            agents.set_environment(crate::environment::Environment::load(&root.path));
            agents.set_commands(host.agent_commands.clone());
            agents.set_figures(host.figures);
            agents.set_canvas(host.canvas);
            crate::acp::install_harnesses(
                &root.path,
                &host.acp_agents,
                &host.agent_commands,
                &acp_voice,
            );
            if !host.acp_agents.is_empty() {
                crate::acp::refresh_in_background(&root.path, &acp_voice);
            }
            if let Some(serving) = &mcp {
                agents.set_mcp(serving.base_url(), mcp_agents.clone());
            }
            agents
        };
        agents.sweep();
        // A fresh install gets its three agent definitions here, once, before any window asks
        // for the list — and only when the root holds none, so nobody's own list is added to.
        // Pinned to the default agent when one was chosen.
        if let Err(error) =
            agents.ensure_default_definitions(settings.host().default_agent.as_ref())
        {
            tracing::warn!("the default agent definitions could not be written: {error:#}");
        }
        let repos = Repos::new(settings.clone(), connectors.store());
        // The grants of remote MCP servers, in the connector family's store (`D248`). The proxy
        // route spends them, and the composition reads their index, which is read here, before
        // the coordinator takes a launch. A thread tells every window the state of every remote
        // server in every catalog layer this host knows.
        let mcp_grants = Arc::new(crate::mcp::auth::Grants::open(
            connectors.store(),
            &root.path,
        ));
        mcp_agents.set_proxy_target(Arc::new(crate::mcp::auth::HostProxy::new(
            mcp_grants.clone(),
            mcp_agents.clone(),
            Catalog::new(root.path.clone()),
            host.mailbox(To::Everyone),
            host.voice(),
        )));
        agents.set_mcp_grants(mcp_grants.clone());
        crate::mcp::auth::announce(
            mcp_grants.clone(),
            Catalog::new(root.path.clone()),
            std::iter::once(None)
                .chain(projects.records().iter().map(|record| Some(record.id)))
                .collect(),
            host.mailbox(To::Everyone),
        );
        let mcp_sign_ins = crate::mcp::sign_in::SignIns::new(mcp_grants.clone(), root.path.clone());
        // The task-source sync worker: the **third** holder of the work handle, after this thread
        // and the MCP listener, and for the same reason (`D120`). It polls each bound project's
        // board on that binding's own interval and writes what it pulls through `Work`, so a
        // pulled task is an ordinary task and every window redraws without this thread answering a
        // question. It holds no catalogue — `sync_tasks_due` hands it the project list.
        // Whatever this edition registered, seeded with the base's own (`D189`). Nothing is added
        // here: a provider this thread built itself could not be substituted or removed, and the
        // seam would have a base-side user and no contributor — which is the shape the extension
        // pattern exists to refuse.
        let tasksrc_registry = Arc::new(providers);
        // Two instances over one root rather than one shared: `ProjectDirs` holds a memo of the
        // pointer files it has read, not state, so a second one costs a second lookup at worst and
        // spares the family an `Arc` it would otherwise need for nothing.
        let tasksrc_dirs = crate::store::project_dir::ProjectDirs::new(root.path.clone());
        // One gate over each `tasksrc.toml`, shared by the poll and by the wire family's own
        // threads. Two passes over one project's sidecar — the five-minute tick and a force button
        // pressed during it — are otherwise last-writer-wins over the link table.
        let tasksrc_lines = crate::tasksrc::line::Lines::default();
        let tasksrc = crate::tasksrc::sync::start(crate::tasksrc::sync::Job {
            work: work.clone(),
            everyone: host.mailbox(To::Everyone),
            dirs: tasksrc_dirs,
            registry: tasksrc_registry.clone(),
            settings: settings.clone(),
            connections: connectors.store(),
            lines: tasksrc_lines.clone(),
        });
        // The same registry and the same gates, answering the §3.6 family M7 drew a page against
        // (`D188`, `G364`). Every arm that touches a network runs on a thread of its own.
        let tasksrc_service = crate::tasksrc::service::TaskSrc::new(
            tasksrc_registry.clone(),
            settings.clone(),
            connectors.store(),
            crate::store::project_dir::ProjectDirs::new(root.path.clone()),
            work.clone(),
            tasksrc_lines.clone(),
        );
        let provider_asks = flume::unbounded();
        let project_providers = crate::tasksrc::projects::Projects::new(
            tasksrc_registry,
            settings.clone(),
            connectors.store(),
            crate::store::project_dir::ProjectDirs::new(root.path.clone()),
            work.clone(),
            tasksrc_lines,
            provider_asks.0.clone(),
            workspace_asks.0.clone(),
            host.voice(),
        );
        let (renewed, everyone) = (project_providers.clone(), host.mailbox(To::Everyone));
        connectors.on_renewed(move |connection| renewed.renewed(connection, &everyone));
        // An agent is no window: what is said to the asker alone goes nowhere.
        let _ = item_tools.set((
            project_providers.clone(),
            crate::tasksrc::projects::Sinks {
                client: kubiq_proto::bus::HOST_VOICE,
                asker: host.mailbox(To::Client(kubiq_proto::bus::HOST_VOICE)),
                everyone: host.mailbox(To::Everyone),
            },
        ));
        // `shared_workarea_path` was reserved above, before `mcp::start`, because `help` had to
        // exist by then; kept under this name for every use from here on, the way `web_assets`
        // has always been told it.
        let shared_workarea = shared_workarea_path;
        let web_assets = Arc::new(Mutex::new(WebAssets::new(std::path::PathBuf::from(
            &shared_workarea,
        ))));
        // The provider family shares the connector family's keychain — one store, one probe of
        // whether this platform has one — and is built before the backend because it is what
        // lends `select` the key a backend is constructed with.
        let ai_providers = Providers::open(settings.clone(), connectors.store(), &root.path);
        let assist = {
            let held = settings.host();
            assist::select(&held.assist, &held.ai_providers, &ai_providers)
        };
        // The catalogue was opened before the settings were parsed, so the tree it is allowed to
        // delete a project's own folder from is named here, and swept once now: an ephemeral clone
        // whose window went without a clean forget has nobody left to remove it.
        projects.point_ephemeral_at(crate::settings::ephemeral_root(
            &settings.host(),
            &root.path,
        ));
        projects.sweep_ephemeral();
        let catalogue = Arc::new(FileHarnessCache::new(
            root.path.join("cache").join("harness-models.toml"),
        ));
        // A meter that will not open is a stats screen with empty rows, and nothing else. Said
        // once, here, rather than on every sample.
        let usage = Usage::open(&root.path)
            .map(Arc::new)
            .inspect_err(|error| tracing::warn!("the usage meter is not available: {error}"))
            .ok();
        // Machine facts start sampling now so the first attach already has them; the thread keeps
        // them fresh every twenty seconds after that (`crate::host_meta`).
        let meta = host_meta::start(root.path.clone());

        // The conversations the last process left behind, back as launch recipes.
        //
        // **Only the rows marked persistent.** An unmarked row is a leftover — the sweep above has
        // just deleted its run directory, and the run directory *is* the harness's session store,
        // so there is nothing left for a resume to find. Restoring it would offer the user a
        // conversation that comes back empty.
        //
        // What comes back is the recipe and nothing else: no `WorkAgent`, no owner, no `resume`
        // token. A restored row is what [`Self::revive_conversation`] reads its facts out of, not a
        // live agent — `drives` answers false for one, so nothing can be driven into it by accident
        // before a window has asked for it back.
        // Taken before the root is moved into the struct: the quota worker probes from a thread of
        // its own and everything it needs is a path.
        let quota_root = root.path.clone();
        let pending_conversations = conversation_record::all(&root.path.join("sessions"))
            .into_iter()
            .filter(|(_, row)| row.persistent)
            .map(|(agent_id, row)| {
                (
                    agent_id,
                    PendingConversation {
                        project_id: row.project_id,
                        agent_type: row.agent_type,
                        account: row.account,
                        definition: row.definition,
                        bare: row.bare,
                        cwd: row.cwd,
                        chosen_model: row.model,
                        chosen_thinking: row.thinking,
                        chosen_mode: row.mode,
                        catalogue: Vec::new(),
                        next_seq: row.next_seq,
                        opening_prompt: None,
                        // A row that carries a title has already been through the naming pass, and
                        // a conversation is named once however many processes it outlives.
                        named: row.title.is_some(),
                        harness_title: None,
                        resume: None,
                        fork: false,
                        // A revive sets it: this row is only what one reads.
                        redraw: false,
                        mcps: row.mcps,
                        skills: row.skills,
                        extra_rw: row.extra_rw,
                        policies: row.policies,
                        exact: row.exact,
                        // Not persisted: a revived remote agent comes back unbound (`G461`).
                        remote: None,
                        system_prompt: row.system_prompt,
                        opening: None,
                    },
                )
            })
            .collect();
        // The retention window, swept once per start on a thread of its own: a directory walk and
        // a delete per stale conversation are nothing the first window should wait behind. Nothing
        // is live yet, so nothing needs keeping beyond what the collector already exempts — a
        // persistent row, and anything younger than the window. A restorable conversation left
        // untouched past the window ages out with everything else, revive or not.
        {
            let sessions = root.path.join("sessions");
            let retain_days = settings.host().retain_conversations_days;
            let _ = thread::Builder::new()
                .name("kubiq-retention".to_string())
                .spawn(move || {
                    let removed = crate::gc::collect_conversations(
                        &sessions,
                        &HashSet::new(),
                        retain_days,
                        std::time::SystemTime::now(),
                    );
                    tracing::info!(
                        removed,
                        retain_days,
                        "retention: collected stale conversations"
                    );
                });
        }
        let updates = crate::updates::Updater::start(root.path.clone(), host.mailbox(To::Everyone));
        let feedback =
            crate::feedback::Feedback::start(Arc::clone(&settings), host.mailbox(To::Everyone));
        let history = Arc::new(crate::history::HistoryTracks::open(&root.path));

        Self {
            host,
            root,
            projects,
            work,
            plans,
            missions,
            settings,
            connectors,
            mcp_grants,
            mcp_sign_ins,
            repos,
            tasksrc,
            tasksrc_service,
            project_providers,
            provider_asks,
            web_assets,
            help,
            runbooks,
            tests,
            discoveries,
            figures,
            canvases,
            exts: crate::ext::Registry::new(),
            notebooks,
            shared_workarea,
            agents,
            catalogue,
            history,
            files: Files::start(),
            kb,
            db,
            data,
            api,
            git: Git::start(),
            quota: crate::quota::Quota::start(quota_root),
            quotas: crate::quota::Quotas::new(),
            feedback,
            updates,
            search: Search::start(),
            index: crate::index::Index::start(),
            nav: crate::nav::Nav::start(),
            active_navs: HashMap::new(),
            active_searches: HashMap::new(),
            assist,
            ai_providers,
            active_suggests: HashMap::new(),
            notifications: notifications::Centre::new(),
            watchers: HashMap::new(),
            git_releases: git::release::Releases::default(),
            pending,
            pane_projects: HashMap::new(),
            pane_handles: HashMap::new(),
            pane_sessions: HashMap::new(),
            pane_tools: HashMap::new(),
            runners,
            discovered: HashMap::new(),
            scanning: HashSet::new(),
            tool_askers: HashMap::new(),
            scans: flume::unbounded(),
            workspace_done: flume::unbounded(),
            removing: HashSet::new(),
            provisioning: HashMap::new(),
            workspace_asks,
            agents_asks,
            held_projects: HashMap::new(),
            proposed: Vec::new(),
            inspections: HashMap::new(),
            cross,
            window_facts: HashMap::new(),
            digests: HashMap::new(),
            crew,
            spaces,
            spaces_asks,
            code_asks,
            panes: HashMap::new(),
            owners: HashMap::new(),
            pane_addresses: HashMap::new(),
            focused: HashMap::new(),
            conversations: HashMap::new(),
            conversation_owners: HashMap::new(),
            doc_queue: Default::default(),
            doc_backoff: HashMap::new(),
            held_answers: HashMap::new(),
            settled_writes: flume::unbounded(),
            asks,
            armed,
            sql,
            store_mcp,
            cell_gates: HashMap::new(),
            browser_commands,
            remote_calls,
            browser_history,
            publishes: crate::publish::Publishes::default(),
            shares: crate::share::Shares::new(),
            pending_conversations,
            logins: HashMap::new(),
            ext_panes: HashMap::new(),
            ext_pane_asks: flume::unbounded(),
            device_logins: HashMap::new(),
            started: Instant::now(),
            tasks_synced: Instant::now(),
            idle_checked: Instant::now(),
            agents_this_run: 0,
            usage,
            meta,
            mcp,
            drones,
        }
    }

    /// One reading of the host, taken because a window asked. Counts and usage are sampled here
    /// and now; machine resources come from the metadata sampler's cached snapshot
    /// (`crate::host_meta`), refreshed every twenty seconds and never realtime.
    ///
    /// The two usage vectors come back empty when the meter is absent *or* when reading it fails,
    /// and a failure is a log line. A screen that reports how healthy the host is must never be
    /// the thing that takes it down.
    fn stats(&self) -> HostStats {
        let read = |what: &str, rows: Option<Result<Vec<UsageRow>, _>>| match rows {
            Some(Ok(rows)) => rows,
            Some(Err(error)) => {
                tracing::warn!("could not read {what} usage: {error}");
                Vec::new()
            }
            None => Vec::new(),
        };
        let meta = self.meta.lock().ok().map(|guard| guard.clone());

        HostStats {
            rss_bytes: memory_stats::memory_stats().map(|m| m.physical_mem as u64),
            uptime_secs: self.started.elapsed().as_secs(),
            open_projects: self.projects.open_count(),
            agents_live: self.conversations.len(),
            agents_this_run: self.agents_this_run,
            sessions_count: self
                .pane_sessions
                .values()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            cpu_load_pct: meta.as_ref().and_then(|meta| meta.cpu_load_pct),
            mem_free_bytes: meta.as_ref().and_then(|meta| meta.mem_free_bytes),
            mem_total_bytes: meta.as_ref().and_then(|meta| meta.mem_total_bytes),
            disk_free_bytes: meta.as_ref().and_then(|meta| meta.disk_free_bytes),
            this_run: read("this run's", self.usage.as_ref().map(|u| u.this_run())),
            // Only the window the Token usage page reads, not every hour ever recorded.
            history: read(
                "historical",
                self.usage
                    .as_ref()
                    .map(|u| u.history(now_ms() / 1000 - HISTORY_WINDOW_SECS)),
            ),
        }
    }

    fn run(mut self) {
        loop {
            // A queued preference has to be written even if nobody says anything else, so the wait
            // is bounded whenever something is pending. A harness that ends on its own sets a flag
            // rather than sending anything (see `Conversation::ended`), so nothing would otherwise
            // wake this loop to notice — the wait is bounded the same way whenever a conversation
            // is live, taking the sooner of the two deadlines, or its run directory (credentials
            // seeded into it included) would outlive it until the next thing the user did.
            let due = self.projects.next_due(Instant::now());
            let idle = self.conversations.is_empty()
                && !self.repos.busy()
                && !self.figures.illustrating()
                && !self.canvases.working();
            let wait = if idle {
                due
            } else {
                Some(due.map_or(CONVERSATION_POLL, |due| due.min(CONVERSATION_POLL)))
            };
            let wait = match (wait, self.git_releases.next_due(Instant::now())) {
                (Some(wait), Some(release)) => Some(wait.min(release)),
                (None, Some(release)) => Some(release),
                (wait, None) => wait,
            };
            let wait = match wait {
                Some(wait) => Some(wait.min(TASK_SYNC_EVERY)),
                None => Some(TASK_SYNC_EVERY),
            };
            let event = match wait {
                Some(wait) => match self.host.recv_timeout(wait) {
                    Ok(event) => Some(event),
                    Err(flume::RecvTimeoutError::Timeout) => None,
                    Err(flume::RecvTimeoutError::Disconnected) => break,
                },
                None => match self.host.recv() {
                    Ok(event) => Some(event),
                    Err(_) => break,
                },
            };

            match event {
                Some(FromClient::Connected(client)) => self.client_here(client),
                Some(FromClient::Said { client, message }) => self.dispatch(client, message),
                Some(FromClient::Gone(client)) => self.client_gone(client),
                None => {}
            }
            self.collect_scans();
            self.collect_workspaces();
            self.collect_workspace_asks();
            self.collect_agents_asks();
            self.collect_provider_asks();
            self.collect_code_asks();
            self.collect_spaces_asks();
            self.collect_ext_panes();
            self.start_illustrators();
            self.start_canvas_agents();
            self.reap_navs();
            self.sync_tasks_due();
            self.remember_sessions();
            self.name_conversations();
            self.adopt_harness_titles();
            self.reap_conversations();
            self.reap_space_agents();
            self.flush_doc_queue();
            self.collect_settled_writes();
            self.flush_held_answers();
            self.count_spend();
            self.report_ended_turns();
            self.flush_mail();
            // After every delivery above, so an agent that something waits for has it by now.
            self.unload_idle_due();
            self.register_clones();
            self.release_idle_git();
            self.projects.flush_due(Instant::now());
        }
        // Nothing is left to say it to, but what the user last did still belongs on disk.
        self.projects.flush();
        self.figures
            .stop_all(Some("Kubiq stopped before the figure was ready."));
        self.canvases
            .stop_all(Some("Kubiq stopped before the canvas agent finished."));
        // A fork's copy can still be in the queue, and it is not made again.
        self.figures.flush(Duration::from_secs(5));
        // Every publish stops with the host. Stopping is a flag: nothing here waits for a server.
        self.publishes.stop_where(|_, _| true);
        // Every share is deleted on its server, waiting a few seconds at most: nothing else is
        // left for this thread to do.
        self.shares.shutdown();
    }

    /// A window attached. It is told what the host is, and hears anything the catalogue wanted to
    /// say before there was anybody to say it to.
    fn client_here(&mut self, client: ClientId) {
        tracing::debug!("{client} attached");
        let meta = self.meta.lock().ok().map(|guard| guard.clone());
        self.host.send(
            To::Client(client),
            Message::HostInfo {
                config_root: self.root.path.to_string_lossy().into_owned(),
                is_default: self.root.is_default(),
                hostname: meta.as_ref().and_then(|meta| meta.hostname.clone()),
                os: meta.as_ref().map(|meta| meta.os.clone()),
                arch: meta.as_ref().map(|meta| meta.arch.clone()),
                triplet: meta.as_ref().map(|meta| meta.triplet.clone()),
                cpu_count: meta.as_ref().map(|meta| meta.cpu_count),
                mem_total_bytes: meta.as_ref().and_then(|meta| meta.mem_total_bytes),
                shared_workarea: Some(self.shared_workarea.clone()),
            },
        );
        for reply in std::mem::take(&mut self.pending) {
            self.host.send(To::Client(client), reply.into_message());
        }
        for status in self.drones.statuses() {
            self.host.send(To::Client(client), status);
        }
    }

    /// Mint a token for any `http` drone mode that has none, persist it, and make what runs match
    /// the host record (`D232`). At boot, after every host-layer write, and after a token is
    /// rotated. A minted token is said to every window with the record it now sits in.
    fn sync_drone_modes(&mut self) {
        let mut host = self.settings.host();
        let unminted = host.drone_modes.iter().any(
            |mode| matches!(&mode.kind, DroneModeKind::Http { token, .. } if token.is_empty()),
        );
        if unminted {
            match self.settings.update_host(|settings| {
                settings.mint_drone_tokens(crate::remote::generate_token);
            }) {
                Ok(written) => {
                    host = written;
                    self.host
                        .send(To::Everyone, host_settings(&host).into_message());
                }
                // Not durable: the modes still start, on tokens this run alone knows.
                Err(error) => {
                    tracing::warn!("drone mode tokens were not stored: {error}");
                    host.mint_drone_tokens(crate::remote::generate_token);
                }
            }
        }
        self.drones.reconcile(&host.drone_modes);
    }

    /// Rotate one `http` mode's token: persisted, said to every window, and the mode restarted on
    /// it — which closes every remote attached on the old one.
    fn regenerate_drone_token(&mut self, client: ClientId, id: String) {
        let mut found = false;
        let written = self.settings.update_host(|settings| {
            for mode in &mut settings.drone_modes {
                if mode.id == id
                    && let DroneModeKind::Http { token, .. } = &mut mode.kind
                {
                    *token = crate::remote::generate_token();
                    found = true;
                }
            }
        });
        match written {
            Ok(_) if !found => self.answer(
                client,
                vec![settings_error(format!("no http drone mode `{id}`"))],
            ),
            Ok(host) => {
                // Every window, not only the asker: each one's settings copy now holds a dead token.
                self.host
                    .send(To::Everyone, host_settings(&host).into_message());
                self.drones.reconcile(&host.drone_modes);
            }
            Err(error) => self.answer(client, vec![settings_error(error)]),
        }
    }

    /// The two sinks a flow thread is given: the window that asked, and everybody. A flow reports
    /// its own stages to the asker and a changed record to every window, and it must not have to
    /// learn the routing table to do either.
    fn sinks(&self, client: ClientId) -> (kubiq_proto::bus::Mailbox, kubiq_proto::bus::Mailbox) {
        (
            self.host.mailbox(To::Client(client)),
            self.host.mailbox(To::Everyone),
        )
    }

    /// The hook every MCP sign-in message goes through (`D248`). A sign-in and a sign-out run on
    /// threads of their own ([`crate::mcp::sign_in`]); a paste and a cancel only reach a flow.
    fn mcp_sign_in(&mut self, client: ClientId, ask: McpSignInAsk) {
        match ask {
            McpSignInAsk::Begin {
                flow,
                server,
                scope,
            } => {
                let (asker, everyone) = self.sinks(client);
                let replies = self
                    .mcp_sign_ins
                    .begin(client, flow, server, scope, asker, everyone);
                self.answer(client, replies);
            }
            McpSignInAsk::Paste { flow, redirect_url } => {
                self.mcp_sign_ins.paste(client, flow, redirect_url);
            }
            McpSignInAsk::Cancel { flow } => self.mcp_sign_ins.cancel(client, flow),
            McpSignInAsk::SignOut { server, scope } => {
                let (asker, everyone) = self.sinks(client);
                self.mcp_sign_ins.sign_out(server, scope, asker, everyone);
            }
        }
    }

    /// Tell `to` the sign-in state of the remote MCP servers in `scope`'s catalog layer, from a
    /// thread of its own (`D248`).
    fn announce_mcp_auth(&self, scope: Option<ProjectId>, to: kubiq_proto::bus::Mailbox) {
        crate::mcp::auth::announce(
            self.mcp_grants.clone(),
            Catalog::new(self.root.path.clone()),
            vec![scope],
            to,
        );
    }

    /// Say what the catalogue answered, to whoever it is for.
    fn answer(&self, client: ClientId, replies: Vec<Reply>) {
        for reply in replies {
            let to = if reply.is_broadcast() {
                To::Everyone
            } else {
                To::Client(client)
            };
            self.host.send(to, reply.into_message());
        }
    }

    /// A window has gone. Everything it owned goes with it.
    ///
    /// This used to happen by itself: a closed window dropped its whole bus, the coordinator thread
    /// ended, and the pseudo-terminals went with it. One host outlives every window, so nothing
    /// drops now and the reaping has to be deliberate — without this, every closed window leaves a
    /// live harness behind.
    fn client_gone(&mut self, client: ClientId) {
        self.notebooks
            .submit(crate::notebook::Job::ClientGone(client));
        self.focused.remove(&client);
        self.held_projects.remove(&client);
        self.window_facts.remove(&client);
        self.end_leases_of_closed_projects();
        self.proposed.retain(|it| it.client != client);
        // Its mission launches will never be answered, and it can be addressed no more.
        self.missions.lock().client_gone(client);
        for waiting in self.provisioning.values_mut() {
            waiting.retain(|waiter| {
                !matches!(waiter, BoundWaiter::Launch(provision) if provision.client == client)
            });
        }
        self.tool_askers.remove(&client);
        // Its projects closed with it, and their publishes stop.
        let stopped = self.publishes.stop_where(|_, owner| owner == client);
        self.say_publishes_stopped(stopped);
        let deleted = self.shares.delete_where(|_, owner| owner == client);
        self.say_shares_deleted(deleted);
        // Dropping a watch stops its `notify` handle and ends its debounce thread.
        let dropped: Vec<ProjectId> = self
            .watchers
            .keys()
            .filter(|(owner, _)| *owner == client)
            .map(|(_, project_id)| *project_id)
            .collect();
        self.watchers.retain(|(owner, _), _| *owner != client);
        // An index is worth keeping only while somebody has the project open. A project another
        // window still holds keeps its own — the watch map is the only record of who has what.
        for project_id in dropped {
            let still_open = self
                .watchers
                .keys()
                .any(|(_, watched)| *watched == project_id);
            if !still_open {
                self.index.submit(crate::index::Job::Drop(project_id));
                self.git_releases.arm(project_id, Instant::now());
            }
        }
        let owned: Vec<PaneId> = self
            .owners
            .iter()
            .filter(|(_, owner)| **owner == client)
            .map(|(pane_id, _)| *pane_id)
            .collect();

        // Dropping the pseudo-terminal would end nothing for certain: the reader thread holds the
        // master open through a descriptor of its own. So each pane is stopped as a close stops it.
        for pane_id in owned {
            self.owners.remove(&pane_id);
            let pane = self.panes.remove(&pane_id);
            if pane.is_some() {
                tracing::info!("{client} has gone; stopping the harness in pane {pane_id}");
            }
            self.pane_gone(client, pane_id, pane);
        }

        let talking: Vec<AgentId> = self
            .conversation_owners
            .iter()
            .filter(|(_, (owner, _))| *owner == client)
            .map(|(agent_id, _)| *agent_id)
            .collect();
        for agent_id in talking {
            tracing::info!("{client} has gone; stopping agent {agent_id}");
            // The agent of a space has nothing that the user could come back to.
            if self.spaces.headless(agent_id) {
                self.dispatch(client, Message::EndConversation { agent_id });
                continue;
            }
            self.end_conversation(agent_id, StopReason::Cancelled);
        }
        // Again, after the agents: ending them woke the runner, and a launch that pass addressed
        // to this window (through an agent it still owned) will never be answered either.
        self.missions.lock().client_gone(client);
        // A flow whose window has gone has nobody left to answer its next question, and neither
        // has a clone: dropping its sender is what stops the transfer mid-fetch.
        self.connectors.client_gone(client);
        self.mcp_sign_ins.client_gone(client);
        self.repos.client_gone(client);
        // A bundle fetch is not cancelled with the window that asked: another window may be
        // waiting on the same one, and the bytes are worth having whoever wanted them. This only
        // stops it being told.
        self.web_assets.lock().unwrap().client_gone(client);
        // Its database sessions close, and what they were running is stopped.
        self.db.client_gone(client);
        // A browser command it was carrying out will never be answered.
        self.browser_commands.client_gone(client);
        // And no remote call it was relaying will be answered either.
        self.remote_calls.client_gone(client);
        // Its spaces end, each with the programs that it started.
        self.spaces.client_gone(client);
        // Its nav requests stop: nobody is left to read the answer.
        self.active_navs.retain(|_, nav| {
            if nav.client == client {
                nav.cancel.store(true, Ordering::Relaxed);
            }
            nav.client != client
        });
    }

    /// A project has moved to another window: everything running in it is now that window's.
    ///
    /// Only the routing changes. No pseudo-terminal is opened or closed, no harness is signalled
    /// and no conversation is stopped — `owners` and `conversation_owners` are the whole of what
    /// a pane or a conversation belongs to, so re-homing them is the whole of the move. From here
    /// the pane's bytes are addressed to `client`, and the keystrokes, resizes and closes it sends
    /// are the ones [`Self::owns`] lets through.
    ///
    /// A focus the previous owner recorded goes with the pane rather than staying behind: the
    /// window that no longer draws the pane cannot be the one typing into it, and the new owner
    /// says where its own keyboard is with its own [`Message::Focus`].
    fn adopt_project(&mut self, client: ClientId, project_id: ProjectId) {
        let moved: Vec<PaneId> = self
            .pane_projects
            .iter()
            .filter(|(_, owned_by_project)| **owned_by_project == project_id)
            .map(|(pane_id, _)| *pane_id)
            .collect();
        for pane_id in &moved {
            let previous = self.owners.insert(*pane_id, client);
            if previous == Some(client) {
                continue;
            }
            // The reader and the reaper hold a mailbox rather than consulting `owners`, so the
            // bytes only follow the pane because of this.
            if let Some(address) = self.pane_addresses.get(pane_id) {
                address.point_at(To::Client(client));
            }
            if let Some(previous) = previous {
                if self.focused.get(&previous) == Some(pane_id) {
                    self.focused.remove(&previous);
                }
                tracing::info!("pane {pane_id} moved from {previous} to {client}");
            }
        }

        // Conversations key on the project, so adopting any of its workspaces takes them (D250).
        let project = self.projects.project_of(project_id);
        // Publishes follow the project too, or the old window's close would stop them.
        self.publishes.adopt(client, |publish| {
            self.projects.project_of(publish.project_id) == project
        });
        self.shares.adopt(client, |share| {
            self.projects.project_of(share.project_id) == project
        });
        let mut agents = 0usize;
        for (owner, owned_by_project) in self.conversation_owners.values_mut() {
            if *owned_by_project == project && *owner != client {
                *owner = client;
                agents += 1;
            }
        }
        tracing::info!(
            "{client} adopted project {project_id}: {} panes, {agents} conversations",
            moved.len()
        );
    }

    /// Take the folders finished clones left into the catalogue.
    ///
    /// A clone's own thread cannot: [`Projects`] is this thread's, which is why a finished clone
    /// posts a `Registered` and this drains it. The project is added exactly as a folder the user
    /// picked would be, so [`Message::ProjectAdded`] is the success signal and there is no
    /// clone-success message to keep in step with it.
    fn register_clones(&mut self) {
        for (clone_id, error) in self.repos.failed() {
            self.cloned_for_agent(clone_id, Err(cross::clone_failure(&error)));
        }
        for done in self.repos.registered() {
            tracing::info!("clone {} landed at {}", done.clone_id, done.path);
            // A clone is Kubiq-managed: nothing in the clone request says otherwise, and writing
            // a `.kubiq/` into a tree that was just fetched from somebody else's remote is not
            // something the user asked for.
            let replies = self.projects.add(
                &done.path,
                Some(done.name),
                None,
                None,
                done.ephemeral,
                kubiq_proto::projects::StorageMode::KubiqManaged,
            );
            let made = cross::project_of_replies(&replies);
            self.answer(done.client, replies);
            self.cloned_for_agent(done.clone_id, made);
        }
    }

    /// A pane has ended, however it ended: the project it belonged to has one fewer.
    ///
    /// `pane` is its pseudo-terminal, if it still had one. Everything it started is stopped here,
    /// on a thread of its own, unless its harness had already exited by itself.
    fn pane_gone(&mut self, client: ClientId, pane_id: PaneId, pane: Option<Pty>) {
        // The pane owned its run's configuration directory — credentials seeded into it included
        // — so that goes when the pane's processes do: a harness saves its transcript there as it
        // stops. A harness that exited by itself reaches here too: the interface closes the tab on
        // `PaneExited`, and closing a tab is a `CloseWorkspace`.
        self.spaces.agent_gone(&pane_id.to_string());
        let retire = self.agents.retiring(pane_id);
        match pane {
            Some(pane) => pane.close(retire),
            None => retire(),
        }
        // A login pane owns no run directory and no project, so the retire above and the
        // count below both find nothing — what it owns is the answer to whether it captured
        // anything, and this is the only moment that answer exists.
        self.login_gone(client, pane_id);
        self.ext_pane_gone(client, pane_id);
        self.pane_addresses.remove(&pane_id);
        self.pane_sessions.remove(&pane_id);
        // A single-instance tool's next run is allowed the moment its pane is gone, so this goes
        // with the pane rather than being swept later.
        self.pane_tools.remove(&pane_id);
        // Its handle is free for the next pane or conversation the moment it is gone.
        self.pane_handles.remove(&pane_id);
        if let Some(project_id) = self.pane_projects.remove(&pane_id) {
            let replies = self.projects.pane_closed(project_id);
            self.answer(client, replies);
        }
    }

    /// Tell the window that asked that its pane never started.
    ///
    /// A `PaneError` and no `WorkspaceSpawned`: the interface was never told the pane exists, so
    /// there is nothing on screen to close, and the error belongs where the user was looking.
    fn refuse_pane(&self, client: ClientId, pane_id: PaneId, error: String) {
        self.host
            .send(To::Client(client), Message::PaneError { pane_id, error });
    }

    /// Every handle in use in one project: its live conversations' names and its harness panes'
    /// handles. One namespace, so `unique_name` never hands a pane and a conversation the same one.
    fn taken_names(&self, project_id: ProjectId) -> Vec<String> {
        let mut taken = self.work.lock().live_agent_names(project_id);
        taken.extend(
            self.pane_handles
                .iter()
                .filter(|(pane, _)| {
                    self.pane_projects
                        .get(pane)
                        .is_some_and(|root| self.projects.project_of(*root) == project_id)
                })
                .map(|(_, handle)| handle.clone()),
        );
        taken
    }

    /// The one window a browser command from `caller` (an agent's URL segment) goes to: the window
    /// owning that conversation or pane, else one window that has the project open, else none.
    /// The lowest client id among those watching, so the choice is stable between two calls.
    fn browser_target(&self, caller: &str, project_id: ProjectId) -> Option<ClientId> {
        if let Ok(agent_id) = caller.parse::<AgentId>()
            && let Some((owner, _)) = self.conversation_owners.get(&agent_id)
        {
            return Some(*owner);
        }
        if let Ok(pane_id) = caller.parse::<PaneId>()
            && let Some(owner) = self.owners.get(&pane_id)
        {
            return Some(*owner);
        }
        self.watchers
            .keys()
            .filter(|(_, watched)| *watched == project_id)
            .map(|(owner, _)| *owner)
            .min()
    }

    /// Send a command that waits in [`crate::browser::Commands`] to the one window that carries it
    /// out, or end it when there is none.
    fn ask_one_window(&mut self, project_id: ProjectId, req_id: BrowserReqId, message: Message) {
        let Some(caller) = self.browser_commands.caller(req_id) else {
            return;
        };
        // The window of a space is the one that shows it, and no other window stands in for it.
        let target = match self.browser_commands.window(req_id) {
            Some(window) => Some(window).filter(|w| self.spaces.serves(*w)),
            None => self.browser_target(&caller, project_id),
        };
        match target {
            Some(owner) => {
                self.browser_commands.sent_to(req_id, owner);
                self.host.send(To::Client(owner), message);
            }
            None => {
                self.browser_commands
                    .finish(req_id, Err(crate::browser::NO_WINDOW.to_string()));
            }
        }
    }

    /// Whether this window is the one that owns the pane. A message about somebody else's pane is
    /// a wiring mistake, not something to act on.
    fn owns(&self, client: ClientId, pane_id: PaneId) -> bool {
        match self.owners.get(&pane_id) {
            Some(owner) if *owner == client => true,
            Some(_) => {
                tracing::warn!(
                    "{client} sent a message about pane {pane_id}, which it does not own"
                );
                false
            }
            // The pane has already gone; its last messages are in flight behind it.
            None => false,
        }
    }

    fn dispatch(&mut self, client: ClientId, mut message: Message) {
        self.capture_inbound(&message);
        // D250: a data message keys on the project, never on a workspace, so one project has one
        // store and the answer names the owner. The window redirects it to the workspace it shows.
        // The root the window sent is kept: a database connection binds `{workspace}` and
        // `{branch}` to it (§11).
        let data_root = message.project_data_id_mut().map(|id| *id);
        if let Some(id) = message.project_data_id_mut() {
            *id = self.projects.project_of(*id);
        }
        // The project family acts on the project record, never on a root. The window sends the
        // root it shows, which may be a linked workspace, so the id becomes the owner's here.
        match &mut message {
            Message::UpdateProject { project_id, .. }
            | Message::SetProjectInitials { project_id, .. }
            | Message::SetProjectToolsShell { project_id, .. }
            | Message::SetProjectHarnessAgents { project_id, .. }
            | Message::SyncProjectHarnessAgents { project_id, .. }
            | Message::SetProjectStorage { project_id, .. }
            | Message::ForgetProject { project_id, .. }
            | Message::LocateProject { project_id, .. }
            | Message::RefreshProject { project_id, .. } => {
                *project_id = self.projects.project_of(*project_id);
            }
            _ => {}
        }
        match message {
            Message::SpawnWorkspace {
                session_id,
                project_id,
                rel_path,
                agent_type,
                args,
                picks,
            } => self.spawn_workspace(
                client, session_id, project_id, rel_path, agent_type, args, picks,
            ),

            Message::TerminalInput { pane_id, bytes } => {
                if !self.owns(client, pane_id) {
                    return;
                }
                if let Some(pane) = self.panes.get_mut(&pane_id)
                    && let Err(error) = pane.write(&bytes)
                {
                    self.host.send(
                        To::Client(client),
                        Message::PaneError {
                            pane_id,
                            error: error.to_string(),
                        },
                    );
                }
            }

            // A resize for a pane that has gone is ignored: the geometry has nowhere to land.
            Message::TerminalResize {
                pane_id,
                cols,
                rows,
            } => {
                if !self.owns(client, pane_id) {
                    return;
                }
                if let Some(pane) = self.panes.get(&pane_id)
                    && let Err(error) = pane.resize(cols, rows)
                {
                    self.host.send(
                        To::Client(client),
                        Message::PaneError {
                            pane_id,
                            error: error.to_string(),
                        },
                    );
                }
            }

            Message::Focus { pane_id } => {
                if self.owns(client, pane_id) {
                    self.focused.insert(client, pane_id);
                }
            }

            Message::CloseWorkspace { pane_id } => {
                if !self.owns(client, pane_id) {
                    return;
                }
                self.owners.remove(&pane_id);
                let pane = self.panes.remove(&pane_id);
                if pane.is_some() {
                    tracing::info!("closing pane {pane_id}, stopping its harness");
                }
                if self.focused.get(&client) == Some(&pane_id) {
                    self.focused.remove(&client);
                }
                self.pane_gone(client, pane_id, pane);
            }

            // Stop the process, keep the pane: the reaper's `PaneExited` follows, and the pane then
            // closes or waits the way its tool row says. `Pty::stop` is what `CloseWorkspace` does
            // minus the removal.
            Message::StopPane { pane_id } => {
                if !self.owns(client, pane_id) {
                    return;
                }
                match self.panes.get_mut(&pane_id) {
                    Some(pane) => {
                        tracing::info!("stopping pane {pane_id}");
                        pane.stop();
                    }
                    None => tracing::debug!("stop for pane {pane_id}, which holds no process"),
                }
            }

            // What can be started here, asked by the new-pane menu as it opens. Probed on every
            // ask: a shell installed since the window opened is offered without a restart.
            Message::ListStats => {
                let stats = self.stats();
                self.host.send(To::Client(client), Message::Stats { stats });
            }
            Message::ListShells => {
                self.host.send(
                    To::Client(client),
                    Message::ShellList {
                        shells: shells::available(),
                    },
                );
            }
            // A finished runner scan waking the loop (see `scan_runners`), or an extension's ask
            // for a pane: `collect_scans` and `collect_ext_panes` run after this turn and do the
            // whole of it.
            Message::ListTools { .. } if client.is_host_voice() => {}
            Message::ListTools { project_id } => {
                match project_id {
                    Some(project_id) => {
                        self.tool_askers.insert(client, project_id);
                        self.scan_runners(project_id);
                    }
                    None => {
                        self.tool_askers.remove(&client);
                    }
                }
                self.send_tools(client, project_id);
            }
            Message::RunTool {
                session_id,
                project_id,
                scope,
                id,
            } => self.run_tool(client, session_id, project_id, scope, id),

            // ── the notification family ─────────────────────────────
            // The centre decides everything: whether a rule silences the request, whether the
            // desktop is told, and who hears the answer. Nothing here draws a conclusion of its
            // own — see `crates/kubiq-host/src/notifications/mod.rs`.
            Message::RaiseNotification { request } => {
                let replies = self.notifications.raise(request);
                self.answer(client, replies);
            }
            Message::ListNotifications => {
                let replies = self.notifications.list();
                self.answer(client, replies);
            }
            Message::ReadNotifications { id } => {
                let replies = self.notifications.read(id);
                self.answer(client, replies);
            }
            Message::DismissNotifications { id } => {
                let replies = self.notifications.dismiss(id);
                self.answer(client, replies);
            }
            Message::MuteNotifications {
                scope,
                max_level,
                duration,
            } => {
                let replies = self.notifications.mute(scope, max_level, duration);
                self.answer(client, replies);
            }
            Message::UnmuteNotifications { scope } => {
                let replies = self.notifications.unmute(scope);
                self.answer(client, replies);
            }

            // ── the project family ──────────────────────────────────
            Message::ProjectsHeld {
                projects,
                session_id,
                remotes,
            } => {
                self.held_projects.insert(client, projects);
                self.window_facts.insert(client, (session_id, remotes));
                self.end_leases_of_closed_projects();
            }
            Message::ProjectOpenedBehind { project_id, error } => {
                self.opened_behind(client, project_id, error);
            }
            Message::OpenKubiqAgent { start } => self.open_kubiq_agent(client, start),
            Message::EnsureKubiqDefinition { reset } => self.ensure_kubiq_definition(client, reset),
            Message::KubiqAgent { .. } => {
                tracing::warn!("the host was sent the Kubiq agent, which only it may send");
            }
            Message::ListProjects => {
                let reply = self.projects.list_projects();
                self.answer(client, vec![reply]);
            }
            Message::AddProject {
                path,
                name,
                colour,
                custom_colour,
                temporary,
                storage,
                runs_on,
            } => {
                let replies = match runs_on {
                    Some(origin) => {
                        self.projects
                            .add_far(&path, name, colour, custom_colour, temporary, origin)
                    }
                    None => {
                        self.projects
                            .add(&path, name, colour, custom_colour, temporary, storage)
                    }
                };
                self.answer(client, replies);
            }
            Message::ForgetProject { project_id } => {
                // Its linked workspaces' roots go with it: their records, git handles, watches
                // and indexes. Their folders stay.
                let workspaces: Vec<ProjectId> = self
                    .projects
                    .record(project_id)
                    .map(|record| record.workspaces.iter().map(|ws| ws.id).collect())
                    .unwrap_or_default();
                // Its publishes and its workspaces' stop, before the records that relate them go.
                let stopped = self.publishes.stop_where(|publish, _| {
                    publish.project_id == project_id || workspaces.contains(&publish.project_id)
                });
                self.say_publishes_stopped(stopped);
                // Its shares and its workspaces' are deleted the same way.
                let deleted = self.shares.delete_where(|share, _| {
                    share.project_id == project_id || workspaces.contains(&share.project_id)
                });
                self.say_shares_deleted(deleted);
                for workspace in workspaces {
                    self.git_forget(client, workspace);
                    self.watchers
                        .retain(|(_, watched), _| *watched != workspace);
                    self.index.submit(crate::index::Job::Drop(workspace));
                }
                let replies = self.projects.forget(project_id);
                // The catalogue went first and took the project's directory with it, so the
                // tasks on disk are already gone. This is the memory that was left, and this
                // is the only place that knows both services.
                self.work.lock().forget(project_id);
                // The plans agents named (`D267`) live in memory only.
                self.sql.plans.forget(project_id);
                self.git_forget(client, project_id);
                // Dropping a watch stops its `notify` handle and ends its debounce thread — the
                // catalogue no longer holds this project, so nothing should still be sending
                // `ProjectFilesChanged` for it.
                self.watchers
                    .retain(|(_, watched), _| *watched != project_id);
                // The index goes with it. Its directory sits under the project's own, which
                // Forget removes, so what is left to do is close the handle holding it open.
                self.index.submit(crate::index::Job::Drop(project_id));
                // The harness history track sits under the config root, not the project's
                // directory, so it goes on its own.
                self.history.forget(project_id);
                self.answer(client, replies);
            }
            Message::UpdateProject {
                project_id,
                name,
                colour,
                custom_colour,
                search_excludes,
                hidden,
                index,
                mission_term,
                tools,
                managed_repos,
                lanes,
                runs_on,
                definitions_use_global,
                definitions_allowed,
            } => {
                let managed_changed = managed_repos.is_some();
                let replies = self.projects.update(
                    project_id,
                    name,
                    colour,
                    custom_colour,
                    search_excludes,
                    hidden,
                    index,
                    mission_term,
                    tools,
                    managed_repos,
                    lanes,
                    runs_on,
                    definitions_use_global,
                    definitions_allowed,
                );
                self.answer(client, replies);
                // A level the user just changed takes effect now, not at the next open: turning
                // indexing off and watching the disk not free up would read as a setting that
                // does nothing.
                if index.is_some() {
                    self.settle_index(project_id);
                }
                // The same for a repository just taken on or let go: the badges and the Git screen
                // read the observation, so it is redone now rather than at the next restart.
                if managed_changed {
                    self.git_job(client, project_id, String::new(), git::Request::Full);
                }
                // `runs_on` gets no such settle: per D116 the coordinator never learns a drone
                // exists. It is stored and rebroadcast as part of the record above, and that is
                // the whole of the coordinator's involvement — no reader is spawned, no relay is
                // dialed, nothing here treats the project as remote. The absence is the decision.
            }
            Message::SetProjectInitials {
                project_id,
                initials,
            } => {
                let replies = self.projects.set_initials(project_id, &initials);
                self.answer(client, replies);
            }
            Message::SetProjectToolsShell {
                project_id,
                terminal_env,
                shell,
            } => {
                let replies = self
                    .projects
                    .set_tools_shell(project_id, terminal_env, shell);
                self.answer(client, replies);
            }
            // The definitions list follows, because it is what the answer changes: it gains or
            // loses the harness agents, and turning sync on aligns the folders on the way.
            Message::SetProjectHarnessAgents {
                project_id,
                harness_agents,
            } => {
                let replies = self.projects.set_harness_agents(project_id, harness_agents);
                self.answer(client, replies);
                self.align_harness_agents(project_id);
                self.send_definitions(client);
                // Listed, they are definitions the project runs, so the window hears which of
                // them this machine does not trust yet (`D230`).
                self.send_untrusted(client, project_id);
            }
            Message::SyncProjectHarnessAgents { project_id } => {
                self.align_harness_agents(project_id);
                self.send_definitions(client);
                self.send_untrusted(client, project_id);
            }
            Message::SetProjectStorage {
                project_id,
                storage,
            } => {
                // A conversation has no pane, so `Projects` cannot see it: its own refusal
                // counts panes, and this one counts the agents in the chat panel. Together they
                // are the whole of "something is running in this project" — the two routing
                // tables the coordinator already keeps to decide where a message goes.
                // Conversations key on the owner, so one in a linked workspace counts here (D250).
                if self
                    .conversation_owners
                    .values()
                    .any(|(_, owner)| *owner == project_id)
                {
                    self.host.send(
                        To::Client(client),
                        Message::ProjectStorageError {
                            project_id,
                            storage,
                            error: "end the agents running in this project first".to_string(),
                        },
                    );
                    return;
                }
                let replies = self.projects.set_storage(project_id, storage);
                self.answer(client, replies);
            }
            Message::LocateProject { project_id, path } => {
                let replies = self.projects.locate(project_id, &path);
                self.git_forget(client, project_id);
                self.answer(client, replies);
            }
            Message::OpenedProject { project_id: root } => {
                // A workspace is watched as its own root, and its project answers the rest: the
                // stamp, the harness agents and trust (D250).
                let replies = self.projects.opened(root);
                self.answer(client, replies);
                self.watch_project(client, root);
                let project_id = self.projects.project_of(root);
                if let Some((root, flags)) = self.harness_agents_of(project_id)
                    && flags.sync
                {
                    crate::harness_agents::sync(&root);
                }
                // Project-layer settings this machine does not trust are said once, on open, so
                // the window can ask about them before a launch is refused (`D230`).
                let local = self.local_agents(project_id);
                let items = crate::trust::untrusted(&self.root.path, project_id, local.as_deref());
                if !items.is_empty() {
                    self.send_untrusted(client, project_id);
                }
            }
            Message::TrustProjectItems { project_id, items } => {
                if self.projects.record(project_id).is_some() {
                    let local = self.local_agents(project_id);
                    crate::trust::approve(&self.root.path, project_id, &items, local.as_deref());
                }
                self.send_untrusted(client, project_id);
            }
            Message::AdoptProject { project_id } => self.adopt_project(client, project_id),
            // A drone's verb. This catalogue is the user's own, written through `AddProject`, and
            // a window never sends it here — the bus addresses it to a drone by name.
            Message::ServeProject { project_id, .. } => self.host.send(
                To::Client(client),
                Message::ProjectError {
                    project_id: Some(project_id),
                    error: "a local host serves only its own catalogue".to_string(),
                },
            ),
            Message::RefreshProject { project_id } => {
                let replies = self.projects.refresh(project_id);
                self.answer(client, replies);
            }

            // ── workspaces (D249) ──────────────────────
            // Any workspace id of the project is accepted and read as its owner. The git work
            // runs on the git thread; a record change comes back through `collect_workspaces`.
            Message::ListWorkspaces { project_id } => {
                self.workspace_job(
                    client,
                    project_id,
                    git::worktree::Op::List,
                    git::worktree::Then::Answer,
                );
            }
            Message::CreateWorkspace { project_id, spec } => {
                self.workspace_job(
                    client,
                    project_id,
                    git::worktree::Op::Create(spec),
                    git::worktree::Then::Answer,
                );
            }
            Message::AdoptWorkspace { project_id, path } => {
                self.workspace_job(
                    client,
                    project_id,
                    git::worktree::Op::Adopt(path),
                    git::worktree::Then::Answer,
                );
            }
            Message::PruneWorkspaces { project_id } => {
                self.workspace_job(
                    client,
                    project_id,
                    git::worktree::Op::Prune,
                    git::worktree::Then::Answer,
                );
            }
            Message::RemoveWorkspace {
                project_id,
                workspace,
                branch,
                discard_changes,
            } => {
                let owner = self.projects.project_of(project_id);
                let Some(record) = self
                    .projects
                    .record(owner)
                    .and_then(|record| record.workspace(workspace))
                    .cloned()
                else {
                    self.workspace_refused(
                        client,
                        owner,
                        None,
                        kubiq_proto::workspace::WorkspaceRefusal::NoSuchWorkspace,
                    );
                    return;
                };
                let live = self.live_in(workspace);
                if live > 0 {
                    self.workspace_refused(
                        client,
                        owner,
                        None,
                        kubiq_proto::workspace::WorkspaceRefusal::Live(live),
                    );
                    return;
                }
                self.workspace_job(
                    client,
                    owner,
                    git::worktree::Op::Remove {
                        workspace: record,
                        branch,
                        discard_changes,
                    },
                    git::worktree::Then::Answer,
                );
            }
            Message::ForgetWorkspace {
                project_id,
                workspace,
            } => {
                let owner = self.projects.project_of(project_id);
                let known = self
                    .projects
                    .record(owner)
                    .is_some_and(|record| record.workspace(workspace).is_some());
                if !known {
                    self.workspace_refused(
                        client,
                        owner,
                        None,
                        kubiq_proto::workspace::WorkspaceRefusal::NoSuchWorkspace,
                    );
                    return;
                }
                self.workspace_gone(client, owner, workspace);
            }
            // The git thread's wake-up after a workspace operation: the run loop drains its outcome
            // after this event. Nothing else says it here — a carrier answers a window's own.
            Message::Ping { .. } if client.is_host_voice() => {}
            Message::GetPreferences { scope } => {
                let reply = self.projects.get_preferences(scope);
                self.answer(client, vec![reply]);
            }
            Message::SetPreferences { scope, value } => {
                self.projects.set_preferences(scope, value, Instant::now());
            }
            // The host's own voice asking means the registry harnesses may have changed — a
            // registry check or install finished, or the user's `PATH` arrived: re-offer them from
            // the settings as they stand now, and tell every window.
            Message::ListAgentTypes if client.is_host_voice() => {
                let host = self.settings.host();
                crate::acp::install_harnesses(
                    &self.root.path,
                    &host.acp_agents,
                    &host.agent_commands,
                    &self.host.voice(),
                );
                let agent_types = self.agents.types();
                self.host
                    .send(To::Everyone, Message::AgentTypes { agent_types });
            }
            Message::ListAgentTypes => {
                let agent_types = self.agents.types();
                self.host
                    .send(To::Client(client), Message::AgentTypes { agent_types });
            }
            Message::CheckAgentCommand {
                agent_type,
                command,
            } => {
                self.check_agent_command_job(client, agent_type, command);
            }
            Message::CheckAcpRegistry => self.acp_registry_job(client, None),
            Message::InstallAcpAdapter {
                id,
                allow_unverified,
            } => self.acp_registry_job(client, Some((id, allow_unverified))),
            Message::ListHarnessCatalogue {
                agent_type,
                account,
            } => {
                self.list_harness_catalogue_job(client, agent_type, account);
            }
            // Answered inline, with no thread and no process: this is a read of what a past
            // handshake recorded, not a probe. A harness nothing has conversed with answers
            // `None`, which is the truth rather than a failure.
            Message::ListAcpCapabilities { agent_type } => {
                let capabilities = self.catalogue.acp_capabilities(&agent_type);
                self.host.send(
                    To::Client(client),
                    Message::AcpCapabilities {
                        agent_type,
                        capabilities,
                    },
                );
            }

            Message::ListAccounts => {
                self.send_accounts(client);
            }
            Message::ListAgentDefinitions => {
                self.send_definitions(client);
            }
            Message::ListPolicies => self.send_policies(To::Client(client)),
            Message::ReadPolicy { name } => {
                let answer = self.agents.policy_store().read(&name);
                self.host.send(
                    To::Client(client),
                    match answer {
                        Ok((row, layer, toml)) => Message::PolicyBody {
                            info: crate::policy::info(row),
                            doc: crate::policy::doc_of(&layer),
                            toml,
                        },
                        Err(error) => policy_error(error),
                    },
                );
            }
            Message::SavePolicy {
                name,
                replaces,
                description,
                doc,
            } => {
                let saved = crate::policy::layer_of(&doc)
                    .map_err(|error| anyhow::anyhow!("{error}"))
                    .and_then(|layer| {
                        self.agents.policy_store().save(
                            &name,
                            replaces.as_deref(),
                            &description,
                            &layer,
                        )
                    });
                self.policy_changed(client, saved);
            }
            Message::ClonePolicy { name, new_name } => {
                let cloned = self.agents.policy_store().clone_policy(&name, &new_name);
                self.policy_changed(client, cloned);
            }
            Message::DeletePolicy { name } => {
                let deleted = self.agents.policy_store().delete(&name);
                self.policy_changed(client, deleted);
            }
            Message::SetPolicyDefault { name, default } => {
                let set = self.agents.policy_store().set_default(&name, default);
                self.policy_changed(client, set);
            }
            // A clone of a remote repository: seconds, and the network's to decide, so it runs on
            // a thread of its own and the reader goes on.
            Message::ImportPolicies { url, git_ref } => {
                let store = self.agents.policy_store();
                let asker = self.host.mailbox(To::Client(client));
                let everyone = self.host.mailbox(To::Everyone);
                thread::Builder::new()
                    .name("policy-import".to_string())
                    .spawn(move || match store.import(&url, git_ref.as_deref()) {
                        Ok(names) => {
                            asker.send(Message::PolicyImported { url, names });
                            everyone.send(policies_message(&store));
                        }
                        Err(error) => {
                            asker.send(policy_error(error));
                        }
                    })
                    .ok();
            }
            Message::SaveAgentDefinition {
                definition,
                replaces,
            } => {
                if let Some(outcome) = self.save_harness_agent(&definition, replaces.as_deref()) {
                    match outcome {
                        Ok(()) => self.send_definitions(client),
                        Err(error) => self.host.send(
                            To::Client(client),
                            Message::AccountError {
                                error: format!("Agent not saved: {error:#}"),
                            },
                        ),
                    }
                    return;
                }
                let renamed = replaces
                    .clone()
                    .filter(|old| *old != definition.id)
                    .map(|old| (old, definition.id.clone(), definition.project));
                let root = definition
                    .project
                    .and_then(|project| self.project_root(project));
                match self.agents.save_definition_replacing(
                    definition,
                    replaces.as_deref(),
                    root.as_deref(),
                ) {
                    Ok(()) => {
                        if let Some((old, new, scope)) = renamed {
                            self.retarget_definition(client, &old, &new, scope);
                        }
                        self.send_definitions(client)
                    }
                    Err(error) => self.host.send(
                        To::Client(client),
                        Message::AccountError {
                            error: format!("{error:#}"),
                        },
                    ),
                }
            }
            Message::CloneAgentDefinition {
                id,
                new_id,
                project,
            } => match self
                .clone_harness_agent(&id, &new_id, project)
                .unwrap_or_else(|| self.agents.clone_definition(&id, &new_id, project))
            {
                Ok(()) => self.send_definitions(client),
                Err(error) => self.host.send(
                    To::Client(client),
                    Message::AccountError {
                        error: format!("{error:#}"),
                    },
                ),
            },
            // The onboarding's Default agent step: the definitions first, so a refusal records
            // nothing; then the setting, to every window.
            Message::SetDefaultAgent { agent_type, model } => {
                let default = kubiq_proto::settings::DefaultAgent { agent_type, model };
                if let Err(error) = self.agents.set_default_agent(&default) {
                    self.host.send(
                        To::Client(client),
                        Message::AccountError {
                            error: format!("Default agent not set: {error:#}"),
                        },
                    );
                    return;
                }
                let written = self
                    .settings
                    .update_host(|host| host.default_agent = Some(default));
                let replies = match written {
                    Ok(host) => vec![host_settings(&host)],
                    Err(reason) => vec![settings_error(reason)],
                };
                self.answer(client, replies);
                self.send_definitions(client);
            }
            Message::DeleteAgentDefinition { id, project } => {
                // A harness agent is the project's files, not a record: deleting it removes
                // every copy. A stored definition of the same id is the one listed, and goes first.
                let local = project
                    .filter(|project| !self.stores_definition(*project, &id))
                    .and_then(|project| self.harness_agents_of(project))
                    .filter(|(root, _)| crate::harness_agents::holds(root, &id));
                let deleted = match (local, project) {
                    (Some((root, _)), Some(project)) => crate::harness_agents::delete(&root, &id)
                        .inspect(|()| {
                            crate::trust::record(
                                &self.root.path,
                                project,
                                TrustKind::Definition,
                                &id,
                                None,
                            )
                        }),
                    _ => self.agents.delete_definition(&id, project),
                };
                match deleted {
                    Ok(()) => self.send_definitions(client),
                    Err(error) => self.host.send(
                        To::Client(client),
                        Message::AccountError {
                            error: format!("{error:#}"),
                        },
                    ),
                }
            }
            // The catalogue is a constant of this build, so it is answered from the table itself
            // rather than from anything running: the panel's checklist and the tools a harness
            // will be offered come from the one place, and cannot disagree (`crate::mcp`).
            Message::ListMcps => self.host.send(
                To::Client(client),
                Message::Mcps {
                    servers: crate::mcp::catalogue(),
                },
            ),
            // ── the skill and MCP catalog ───────────────────────────
            // A layer is a directory the library reads and writes (`crate::catalog`). What can
            // reach the network — an install, a source search, a registry search — runs on a
            // thread of its own; the rest is a file edit and is answered where it is asked.
            Message::ListCatalog { scope } => {
                let answer = if !self.catalog_scope_known(scope) {
                    Message::CatalogError {
                        error: "no such project".to_string(),
                    }
                } else {
                    Catalog::new(self.root.path.clone())
                        .snapshot(scope)
                        .unwrap_or_else(|error| Message::CatalogError {
                            error: format!("{error:#}"),
                        })
                };
                let listed = matches!(answer, Message::Catalog { .. });
                self.host.send(To::Client(client), answer);
                // The layer's remote servers carry a sign-in state the listing does not (`D248`).
                if listed {
                    self.announce_mcp_auth(scope, self.host.mailbox(To::Client(client)));
                }
            }
            Message::AddSkill {
                scope,
                from: SkillAdd::Remote { source, path, id },
            } => self.catalog_change(client, scope, true, move |catalog| {
                catalog.install_remote(scope, &source, &path, id.as_deref())
            }),
            Message::AddSkill { scope, from } => {
                self.catalog_change(client, scope, false, move |catalog| {
                    catalog.add_skill(scope, &from)
                })
            }
            Message::RemoveSkill { scope, id } => {
                self.catalog_change(client, scope, false, move |catalog| {
                    catalog.remove_skill(scope, &id)
                })
            }
            Message::RemoveSkillFolder { scope, path } => {
                self.catalog_change(client, scope, false, move |catalog| {
                    catalog.remove_skill_folder(scope, &path)
                })
            }
            Message::SaveSkillSources { sources } => {
                self.catalog_change(client, None, false, move |catalog| {
                    catalog.save_sources(&sources)
                })
            }
            Message::SaveCatalogMcp {
                scope,
                mcp,
                previous_id,
            } => self.catalog_change(client, scope, false, move |catalog| {
                catalog.save_mcp(scope, &mcp, previous_id.as_deref())
            }),
            Message::RemoveCatalogMcp { scope, id } => {
                self.catalog_change(client, scope, false, move |catalog| {
                    catalog.remove_mcp(scope, &id)
                })
            }
            Message::SearchSkills { query, source } => {
                let catalog = Catalog::new(self.root.path.clone());
                self.catalog_answer(client, "skill-search", move || {
                    catalog.search_skills(&query, source.as_deref())
                });
            }
            Message::ParseMcpConfig { text } => {
                self.host
                    .send(To::Client(client), Catalog::parse_config(&text));
            }
            Message::SearchMcpRegistry { query, cursor } => {
                self.catalog_answer(client, "mcp-registry", move || {
                    Catalog::search_mcp_registry(&query, cursor.as_deref())
                });
            }
            Message::BeginHarnessLogin {
                agent_type,
                account,
            } => {
                self.begin_harness_login(client, agent_type, account);
            }
            Message::BeginDeviceLogin {
                agent_type,
                account,
            } => {
                self.begin_device_login(client, agent_type, account);
            }
            // A device-code sign-in's thread reporting its outcome through the host's voice (see
            // `begin_device_login`): the outcome goes to the window that asked, and a success is
            // recorded exactly as a pane sign-in's clean exit is.
            Message::HarnessHomeSignedIn {
                agent_type,
                account,
            } if client.is_host_voice() => {
                self.device_login_ended(agent_type, account, None);
            }
            Message::HarnessLoginFailed {
                agent_type,
                account,
                error,
            } if client.is_host_voice() => {
                self.device_login_ended(agent_type, account, Some(error));
            }
            Message::CheckHarnessLogin {
                agent_type,
                account,
            } => {
                let status = self.agents.check_login(&agent_type, &account, now_ms());
                self.host.send(
                    To::Client(client),
                    Message::HarnessLoginStatus {
                        agent_type,
                        account,
                        status,
                    },
                );
            }
            Message::SignOutHarness {
                agent_type,
                account,
            } => self.sign_out_harness(client, agent_type, account),
            Message::RenameHarness {
                agent_type,
                account,
                new_account,
            } => match self
                .agents
                .rename_harness(&agent_type, &account, &new_account)
            {
                Ok(()) => {
                    let projects: Vec<ProjectId> =
                        self.projects.records().iter().map(|it| it.id).collect();
                    for project in projects {
                        self.agents.retarget_account(
                            Some(project),
                            &agent_type,
                            &account,
                            &new_account,
                        );
                    }
                    self.forget_quota(&agent_type, &account);
                    self.forget_quota(&agent_type, &new_account);
                    self.broadcast_accounts();
                    self.send_definitions(client);
                }
                Err(error) => self.account_error(client, format!("{error:#}")),
            },
            Message::DeleteHarness {
                agent_type,
                account,
            } => match self.agents.delete_harness(&agent_type, &account) {
                Ok(()) => {
                    self.forget_quota(&agent_type, &account);
                    self.broadcast_accounts();
                }
                Err(error) => self.account_error(client, format!("{error:#}")),
            },

            // ── the feedback family ─────────────────────────────────
            // Every one of these is a command to the feedback worker: the keychain, the POST and
            // the test all block, and one queue keeps an offer from overtaking a change.
            Message::QueryFeedback => {
                self.feedback.offer(self.host.mailbox(To::Client(client)));
            }
            Message::QueryFeedbackSettings => {
                self.feedback.query(self.host.mailbox(To::Client(client)));
            }
            Message::SetFeedbackSettings { change } => self.feedback.set(change),
            Message::TestFeedback => {
                self.feedback.test(self.host.mailbox(To::Client(client)));
            }
            Message::SendFeedback { report } => {
                self.feedback.submit(crate::feedback::Job {
                    report,
                    reply_to: self.host.mailbox(To::Client(client)),
                });
            }

            // ── the update family ───────────────────────────────────
            // Each of these blocks (the feed, the download, the helper's spawn), so each is a
            // command to the updater's own thread; it broadcasts what it becomes.
            Message::QueryUpdates => {
                self.host.send(To::Client(client), self.updates.snapshot());
            }
            // The feed read is the updater's too; its answer is the asker's alone.
            Message::QueryReleases => self.updates.releases(self.host.mailbox(To::Client(client))),
            Message::CheckForUpdates => self.updates.check(),
            Message::SaveUpdateSettings { settings } => self.updates.save(settings),
            Message::DownloadUpdate => self.updates.download(),
            Message::ApplyUpdate { relaunch } => self.updates.apply(relaunch),

            // ── Quota family: how much of an account's plan is left ──
            Message::QueryQuota {
                account,
                harness,
                fresh,
            } => {
                self.query_quota(client, account, harness, fresh);
            }
            // Filed by a host-side thread rather than asked by a window: the quota worker says
            // this when a probe worked, and a conversation's pump says it when a running harness
            // pushed a reading mid-turn. Both reach here through `bus::Voice`, because `quotas`
            // is this thread's — the same rule a finished clone's `Registered` obeys.
            Message::QuotaChanged {
                account,
                harness,
                snapshot,
            } => {
                if self.quotas.put(snapshot.clone()) {
                    // Every window showing that account is looking at the same fact, so all of
                    // them hear it — the precedent `ProjectFilesChanged` sets.
                    self.host.send(
                        To::Everyone,
                        Message::QuotaChanged {
                            account,
                            harness,
                            snapshot,
                        },
                    );
                }
            }

            // ── Connector family: the identities an external *service* runs as ──
            // Everything a file can answer is answered here; everything that touches a network is
            // a flow on its own thread, a probe included. Nothing in this block blocks.
            Message::ListConnections => {
                let replies = self.connectors.list();
                self.answer(client, replies);
            }
            Message::BeginConnect {
                connect_id,
                provider,
                instance,
                label,
                auth,
                client_id,
                oauth_app,
                via,
                replaces,
            } => {
                let (asker, everyone) = self.sinks(client);
                let replies = self.connectors.begin(
                    client, connect_id, provider, instance, label, auth, client_id, oauth_app, via,
                    replaces, asker, everyone,
                );
                self.answer(client, replies);
            }
            Message::CancelConnect { connect_id } => self.connectors.cancel(connect_id),
            Message::SubmitConnectSecret { connect_id, secret } => {
                let replies = self.connectors.answer(connect_id, Answer::Secret(secret));
                self.answer(client, replies);
            }
            Message::SubmitConnectRedirect { connect_id, url } => {
                let replies = self.connectors.answer(connect_id, Answer::Redirect(url));
                self.answer(client, replies);
            }
            Message::TrustCertificate {
                connect_id,
                origin,
                sha256,
            } => {
                let replies = self
                    .connectors
                    .answer(connect_id, Answer::Certificate { origin, sha256 });
                self.answer(client, replies);
            }
            Message::RenameConnection { connection, label } => {
                let replies = self.connectors.rename(connection, label);
                self.answer(client, replies);
            }
            Message::DeleteConnection { connection } => {
                let replies = self.connectors.delete(connection);
                self.answer(client, replies);
            }
            Message::CheckConnection { connection, probe } => {
                let (asker, everyone) = self.sinks(client);
                let replies = self
                    .connectors
                    .check(client, connection, probe, asker, everyone);
                self.answer(client, replies);
            }
            Message::ForgetCertificate { origin } => {
                let replies = self.connectors.forget_cert(origin);
                self.answer(client, replies);
            }
            Message::SaveOauthApp {
                id,
                provider,
                name,
                origin,
                client_id,
            } => {
                let replies = self
                    .connectors
                    .save_app(id, provider, name, origin, client_id);
                self.answer(client, replies);
            }
            Message::DeleteOauthApp { id } => {
                let replies = self.connectors.delete_app(id);
                self.answer(client, replies);
            }
            Message::SetAppSecret { app, secret } => {
                let replies = self.connectors.set_app_secret(app, secret);
                self.answer(client, replies);
            }
            Message::ClearAppSecret { app } => {
                let replies = self.connectors.clear_app_secret(app);
                self.answer(client, replies);
            }
            Message::CheckOauthApp {
                check,
                app,
                provider,
                origin,
                client_id,
                secret,
            } => {
                let (asker, _) = self.sinks(client);
                self.connectors
                    .check_app(check, app, provider, origin, client_id, secret, asker);
            }

            // ── MCP sign-in family (`D248`) ──
            // A sign-in talks to a network, so it runs as a flow on a thread of its own. Every arm
            // goes through one hook, `mcp_sign_in` ([`crate::mcp::sign_in`]).
            Message::McpSignIn {
                flow,
                server,
                scope,
            } => self.mcp_sign_in(
                client,
                McpSignInAsk::Begin {
                    flow,
                    server,
                    scope,
                },
            ),
            Message::McpSignInPaste { flow, redirect_url } => {
                self.mcp_sign_in(client, McpSignInAsk::Paste { flow, redirect_url })
            }
            Message::McpSignInCancel { flow } => {
                self.mcp_sign_in(client, McpSignInAsk::Cancel { flow })
            }
            Message::McpSignOut { server, scope } => {
                self.mcp_sign_in(client, McpSignInAsk::SignOut { server, scope })
            }

            // ── Repository family: cloning one into a project ──
            // Every arm here starts a thread and answers nothing itself: a listing is a round
            // trip and a clone is minutes of transfer. A finished clone comes back through
            // `register_clones`, because the catalogue is this thread's.
            Message::ListRepos {
                query_id,
                connection,
                query,
            } => {
                let (asker, _) = self.sinks(client);
                self.repos.list(query_id, connection, query, asker);
            }
            Message::ListRepoBranches { query_id, source } => {
                let (asker, _) = self.sinks(client);
                self.repos.branches(query_id, source, asker);
            }
            Message::CloneRepo { request } => {
                let (asker, _) = self.sinks(client);
                self.repos.clone(client, request, asker);
            }
            Message::CancelClone { clone_id } => self.repos.cancel(clone_id),

            // ── Task-source family: binding a board somewhere else ──
            // `D188`, and the half `G364` recorded as missing: M7 drew every surface and this
            // thread answered none of them. The split is the repository family's — what a file
            // answers is answered here, and everything that touches a network is a thread of its
            // own. A listing goes back to its asker with the query id it was minted under; a pass
            // changes the project's tasks, so it goes to everyone.
            Message::ListTaskProviders { query_id } => {
                let (asker, _) = self.sinks(client);
                self.tasksrc_service.providers(query_id, &asker);
            }
            // The project providers of a project. The family's own threads do the rest
            // (`crate::tasksrc::projects`).
            Message::Providers {
                project_id,
                request,
            } => {
                let (asker, everyone) = self.sinks(client);
                self.project_providers.handle(
                    self.projects.project_of(project_id),
                    *request,
                    crate::tasksrc::projects::Sinks {
                        client,
                        asker,
                        everyone,
                    },
                );
            }
            Message::CheckReach { connection } => {
                let (asker, _) = self.sinks(client);
                if !self.project_providers.reach(connection, asker.clone()) {
                    self.connectors.reach(connection, asker);
                }
            }
            Message::ListRemoteContainers {
                query_id,
                provider,
                connection,
            } => {
                let (asker, _) = self.sinks(client);
                self.tasksrc_service
                    .containers(query_id, provider, connection, asker);
            }
            Message::ListRemoteLanes { query_id, binding } => {
                let (asker, _) = self.sinks(client);
                self.tasksrc_service.lanes(query_id, *binding, asker);
            }
            Message::TestTaskSource { query_id, binding } => {
                let (asker, _) = self.sinks(client);
                self.tasksrc_service.test(query_id, *binding, asker);
            }
            Message::GetTaskSource { project_id } => {
                let (asker, _) = self.sinks(client);
                self.tasksrc_service.get(project_id, &asker);
            }
            Message::SetTaskSource {
                project_id,
                binding,
            } => {
                let (asker, everyone) = self.sinks(client);
                self.tasksrc_service
                    .set(project_id, binding.map(|held| *held), asker, everyone);
            }
            Message::ListRemoteItems {
                query_id,
                project_id,
                binding,
            } => {
                let (asker, _) = self.sinks(client);
                self.tasksrc_service
                    .items(query_id, project_id, *binding, asker);
            }
            Message::ImportRemoteItems { project_id, items } => {
                let (_, everyone) = self.sinks(client);
                self.tasksrc_service.import(project_id, items, everyone);
            }
            Message::SyncTaskSource { project_id, scope } => {
                let (_, everyone) = self.sinks(client);
                self.tasksrc_service.sync(project_id, scope, everyone);
            }
            Message::ResolveTaskDrift {
                project_id,
                task_id,
                side,
                owners,
            } => {
                let (_, everyone) = self.sinks(client);
                self.tasksrc_service
                    .resolve(project_id, task_id, side, owners, everyone);
            }
            Message::UnlinkTask {
                project_id,
                task_id,
            } => {
                let (_, everyone) = self.sinks(client);
                self.tasksrc_service.unlink(project_id, task_id, &everyone);
            }

            // The vendor bundle a web panel needs. Everything after this — the progress, the
            // answer, the failure — comes from a thread of its own, except the one case that
            // touches no network: a bundle already on disk is answered from here.
            Message::EnsureWebBundle { app } => {
                let (asker, _) = self.sinks(client);
                let mut web_assets = self.web_assets.lock().unwrap();
                web_assets.ensure(client, &app, asker);
            }

            // Kubiq's own documentation. Resolved and, if needed, unpacked inline — no thread and
            // no watcher list, because this is nothing like the web bundle above: a help bundle
            // is already local, and the answer is cached after the first ask (`crate::help`'s
            // module doc says why).
            Message::EnsureHelp => {
                let (asker, _) = self.sinks(client);
                self.help.ensure(&asker);
            }

            // The `kubiq` command on PATH. Every path in the exchange is the host's: the interface
            // says which of the three things to do and is told what is there afterwards.
            Message::CliShortcut { action } => {
                let reply = Reply::Asker(cli_shortcut::handle(action));
                self.answer(client, vec![reply]);
            }

            // *Open in Kubiq* in the file manager's context menu, on CliShortcut's terms: every key
            // and path is the host's, the interface names one of three actions, and the answer is
            // read back from the machine rather than remembered. A handful of registry calls on
            // Windows, nothing at all elsewhere — inline, like the shortcut's directory listing.
            Message::ShellIntegration { action } => {
                let reply = Reply::Asker(shell_integration::handle(action));
                self.answer(client, vec![reply]);
            }

            // ── the assist family ───────────────────────────────────
            // Whether a model is there is a fact about this machine, answered from the backend
            // already held — no device is asked twice and no window learns a vendor's words.
            Message::GetAssist => {
                self.answer(client, vec![Reply::Asker(assist::describe(&*self.assist))]);
            }
            // Best effort, and that is the whole contract: the flag stops the reply being
            // forwarded, it does not stop the model. A generation already inside the framework
            // runs to its end and its answer is dropped.
            Message::CancelSuggest { suggest_id } => {
                if let Some(cancel) = self.active_suggests.get(&suggest_id) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            Message::Suggest {
                suggest_id,
                subject,
            } => self.suggest_job(client, suggest_id, subject),

            // ── the ai provider family ──────────────────────────────
            // Everything but a model refresh is answered from a file and the keychain, on this
            // thread. A refresh is a network call, so `models` puts it on a thread of its own and
            // answers nothing here.
            Message::GetAiProviders => {
                let replies = self.ai_providers.list();
                self.answer(client, replies);
            }
            Message::AddAiProvider { draft, key } => {
                // The mailbox is for the model listing a new provider starts with: the picker the
                // user is about to need cannot be filled before an id and a key exist.
                let asker = self.host.mailbox(To::Client(client));
                let replies = self.ai_providers.add(draft, key, asker);
                self.answer(client, replies);
                self.resettle_assist();
            }
            Message::UpdateAiProvider {
                provider_id,
                draft,
                key,
            } => {
                let replies = self.ai_providers.update(provider_id, draft, key);
                self.answer(client, replies);
                // An edit can change the model or the endpoint the selected provider runs on, so
                // the held backend is rebuilt from what is now on disk.
                self.resettle_assist();
            }
            Message::ForgetAiProvider { provider_id } => {
                let replies = self.ai_providers.forget(provider_id);
                self.answer(client, replies);
                // The delete may have switched assistance off, since a setting cannot point at a
                // record that is gone.
                self.resettle_assist();
            }
            // ── an ssh profile's material ───────────────────────────
            // The profile itself rides `SetSettings`; only the secret comes this way, and it
            // never goes back — what the interface is told is the flag.
            Message::SetSshSecret { profile_id, secret } => {
                let replies = self.set_ssh_secret(profile_id, secret);
                self.answer(client, replies);
            }
            Message::ClearSshSecret { profile_id } => {
                let replies = self.clear_ssh_secret(profile_id);
                self.answer(client, replies);
            }

            Message::ListAiModels {
                provider_id,
                refresh,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                let replies = self.ai_providers.models(provider_id, refresh, asker);
                self.answer(client, replies);
            }

            Message::GetSettings { layer } => {
                let reply = self.settings.get(layer);
                self.answer(client, vec![reply]);
            }
            Message::SetSettings { layer, value } => {
                let before = self.settings.host();
                let was = before.assist;
                let mut replies = self.settings.set(layer, value);
                // The ssh profiles rode the blob whole, flags and all, and the interface is not
                // the half that knows what is filed. A write that landed is reconciled against
                // the secret store: stale material pruned, every flag re-stamped from what is
                // actually there.
                if layer == SettingsLayer::Host && replies.is_empty() {
                    replies.extend(self.reconcile_ssh_secrets(&before.ssh_profiles));
                    // The drone modes rode the blob whole: start, stop or restart to match.
                    self.sync_drone_modes();
                }
                // How an agent is confined is acted on at the next spawn, so the settings are
                // re-read here rather than kept in a copy that could go stale.
                let host = self.settings.host();
                self.agents.set_isolate(host.isolate_agents);
                self.agents
                    .set_policy(host.agent_home.clone(), host.extra_grants.clone());
                self.agents.set_commands(host.agent_commands.clone());
                self.agents.set_figures(host.figures);
                if !host.figures {
                    self.figures.stop_all(None);
                }
                if host.spaces != before.spaces {
                    self.spaces.rules_changed();
                }
                self.agents.set_canvas(host.canvas);
                if !host.canvas {
                    self.canvases.stop_all(None);
                }
                crate::acp::install_harnesses(
                    &self.root.path,
                    &host.acp_agents,
                    &host.agent_commands,
                    &self.host.voice(),
                );
                // The assist backend is the exception to re-reading: selecting one can mean
                // opening an FFI handle or reading a key, so it is held and rebuilt only when the
                // provider itself moved.
                if host.assist != was {
                    self.assist =
                        assist::select(&host.assist, &host.ai_providers, &self.ai_providers);
                }
                self.answer(client, replies);
                // The default moved, so every project that never overrode it moved with it. Only
                // open projects are settled: a closed one has no index either way, and builds one
                // when it opens.
                let open: Vec<ProjectId> = self
                    .watchers
                    .keys()
                    .map(|(_, project_id)| *project_id)
                    .collect();
                for project_id in open {
                    self.settle_index(project_id);
                }
            }

            // ── the drone-mode family (`D232`) ───────────────────────
            Message::RestartDroneMode { id } => {
                if !self.drones.restart(&id) {
                    self.answer(
                        client,
                        vec![settings_error(format!("no drone mode `{id}`"))],
                    );
                }
            }
            Message::RegenerateDroneToken { id } => self.regenerate_drone_token(client, id),

            // ── the host browse family ───────────────────────────────
            // No project to look up, and so no syscall here either: the request goes straight to
            // the same worker the file family uses.
            Message::BrowseHostDir { path } => {
                self.browse_job(client, path);
            }

            // ── the host file family ─────────────────────────────────
            // The write half of a guest tab: an absolute path, no project to look up either, so
            // straight to the worker on `browse_job`'s own reasoning.
            Message::WriteHostFile {
                path,
                bytes,
                expected,
            } => {
                self.host_write_job(client, path, bytes, expected);
            }
            // The export half: the same worker, the same atomic write, no version to check.
            Message::SaveHostFileAs { path, bytes } => {
                self.files.submit(files::Job {
                    kind: files::JobKind::HostSaveAs { path, bytes },
                    reply_to: self.host.mailbox(To::Client(client)),
                });
            }

            // ── the file family ─────────────────────────────────────
            // Five arms, no syscall: the record is a lookup in memory and the work goes to the
            // worker with the root it resolved against.
            Message::ProjectTree {
                project_id,
                rel_path,
                depth,
                prefetch,
            } => {
                let request = files::Request::Tree {
                    rel_path: rel_path.clone(),
                    depth,
                    prefetch,
                };
                self.file_job(client, project_id, &rel_path, request);
            }
            Message::ReadProjectFile {
                project_id,
                rel_path,
                max_bytes,
            } => {
                let request = files::Request::Read {
                    rel_path: rel_path.clone(),
                    max_bytes,
                };
                self.file_job(client, project_id, &rel_path, request);
            }
            Message::WriteProjectFile {
                project_id,
                rel_path,
                bytes,
                expected,
                overwrite,
            } => {
                // An annotated markdown file is written under the plans lock and stamped as the
                // user's (`D208`), so an agent's merge cannot land between this write's version
                // check and its write, and the threads and provenance follow the save.
                if let Some((root, target)) = self.annotated_file(project_id, &rel_path) {
                    let outcome = self
                        .plans
                        .lock()
                        .file_save(&target, &root, &rel_path, &bytes, expected, overwrite);
                    match outcome {
                        Ok((version, replies)) => {
                            self.host.send(
                                To::Client(client),
                                Message::ProjectFileWritten {
                                    project_id,
                                    rel_path,
                                    version,
                                },
                            );
                            self.answer(client, replies);
                        }
                        Err(error) => self.host.send(
                            To::Client(client),
                            files::file_error(project_id, &rel_path, error),
                        ),
                    }
                } else {
                    let request = files::Request::Write {
                        rel_path: rel_path.clone(),
                        bytes,
                        expected,
                        overwrite,
                    };
                    self.file_job(client, project_id, &rel_path, request);
                }
            }
            Message::DiffProjectFile {
                project_id,
                rel_path,
                base,
                old,
                new,
                ignore_eol,
            } => {
                let request = files::Request::Diff {
                    rel_path: rel_path.clone(),
                    base,
                    old,
                    new,
                    ignore_eol,
                };
                self.file_job(client, project_id, &rel_path, request);
            }
            Message::EditProjectPath {
                project_id,
                rel_path,
                to,
                op,
                carry_related,
            } => {
                // A publish at or below `rel_path` follows a rename or a move, and stops on a
                // delete. The worker never says how the edit went, so the publish watches the
                // disk for it.
                if let Some(root) = self.project_root(project_id) {
                    self.publishes
                        .follow_edit(project_id, &root, &rel_path, to.as_deref(), op);
                }
                // An open notebook keeps its unsaved edits and its kernel under the new path.
                if op == kubiq_proto::files::PathOp::Move
                    && let Some(to) = &to
                {
                    self.notebooks.submit(crate::notebook::Job::Moved {
                        project_id,
                        from: rel_path.clone(),
                        to: to.clone(),
                    });
                }
                let request = files::Request::Edit {
                    rel_path: rel_path.clone(),
                    to,
                    op,
                    carry_related,
                };
                self.file_job(client, project_id, &rel_path, request);
            }
            Message::RelatedProjectFiles {
                project_id,
                rel_path,
            } => {
                let request = files::Request::Related {
                    rel_path: rel_path.clone(),
                };
                self.file_job(client, project_id, &rel_path, request);
            }
            Message::ImportIntoProject {
                project_id,
                into,
                sources,
                mode,
            } => {
                let request = files::Request::Import {
                    into: into.clone(),
                    sources,
                    mode,
                };
                self.file_job(client, project_id, &into, request);
            }

            // ── the knowledge-base family ────────────────────────────
            // A source list is this family's own, not the catalogue's, so unlike the file family
            // there is no project record to look up first — a project ulid with no list written
            // is simply an empty one. Only `KbTree` and `ReadKbFile` reach the worker; the other
            // three settle in memory or on a sync thread and answer directly. The project's own
            // path still has to be found, for `KbOrigin::Git { store: KbStore::Project, .. }`'s
            // sake — a project ulid with no record has no such source to resolve either, so an
            // empty path is exactly as unused as the lookup that produced it.
            Message::KbSources { project_id } => {
                // A protected wiki whose password the keychain holds is opened before the list is
                // drawn, so it reads `Ready` rather than prompting (`D206`).
                self.kb.auto_unlock(project_id);
                let sources = self
                    .kb
                    .sources(project_id, &self.kb_project_path(project_id));
                self.host.send(
                    To::Client(client),
                    Message::KbSourcesListed {
                        project_id,
                        sources,
                    },
                );
            }
            Message::SetKbSources {
                project_id,
                sources,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                let project_path = self.kb_project_path(project_id);
                // Listed again after the auto-unlock below, so a wiki the keychain opens reads
                // `Ready` in this very answer.
                self.kb
                    .set_sources(project_id, sources, asker, &project_path);
                self.kb.auto_unlock(project_id);
                let sources = self.kb.sources(project_id, &project_path);
                self.host.send(
                    To::Client(client),
                    Message::KbSourcesListed {
                        project_id,
                        sources,
                    },
                );
            }
            Message::KbTree {
                project_id,
                source,
                rel_path,
                depth,
            } => {
                let request = files::Request::Tree {
                    rel_path: rel_path.clone(),
                    depth,
                    prefetch: false,
                };
                self.kb_job(client, project_id, source, &rel_path, request);
            }
            Message::ReadKbFile {
                project_id,
                source,
                rel_path,
                max_bytes,
            } => {
                let request = files::Request::Read {
                    rel_path: rel_path.clone(),
                    max_bytes,
                };
                self.kb_job(client, project_id, source, &rel_path, request);
            }
            Message::SyncKbSource { project_id, source } => {
                let asker = self.host.mailbox(To::Client(client));
                let project_path = self.kb_project_path(project_id);
                self.kb.sync(project_id, source, asker, &project_path);
            }
            // A protected wiki's password (`D206`). Answered inline: one Argon2 derivation for an
            // unlock, and a re-seal of every document for a change — a wiki of hand-written pages,
            // not a tree worth a thread. The password is never logged; it leaves its `Secret` only
            // to be stretched into a key and, if asked, filed in the keychain.
            Message::UnlockKbSource {
                project_id,
                source,
                password,
                remember,
            } => {
                let result = self
                    .kb
                    .unlock(project_id, source, password.expose(), remember);
                self.kb_password_answer(client, project_id, source, result);
            }
            Message::ChangeKbPassword {
                project_id,
                source,
                old,
                new,
                remember,
            } => {
                let result = self.kb.change_password(
                    project_id,
                    source,
                    old.expose(),
                    new.expose(),
                    remember,
                );
                self.kb_password_answer(client, project_id, source, result);
            }
            // The six below are writes, a rename or a lookup against one already-resolved
            // source — cheap enough, and rare enough, to answer inline rather than through
            // `Files`: unlike `ProjectFileContents`, a knowledge-base document is markdown or a
            // diagram, never the multi-megabyte read `Files` exists to keep off this thread.
            Message::WriteKbFile {
                project_id,
                source,
                rel_path,
                contents,
            } => match self.kb_resolve(project_id, source) {
                Ok((found, base, key)) => {
                    match kb::ops::write_file(&base, &found, &rel_path, &contents, key.as_deref()) {
                        Ok(()) => self.kb_changed(client, project_id, source, &rel_path),
                        Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
                    }
                }
                Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
            },
            Message::CreateKbEntry {
                project_id,
                source,
                rel_path,
                kind,
            } => match self.kb_resolve(project_id, source) {
                Ok((found, base, key)) => {
                    match kb::ops::create(&base, &found, &rel_path, kind, key.as_deref()) {
                        Ok(()) => self.kb_changed(client, project_id, source, &rel_path),
                        Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
                    }
                }
                Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
            },
            Message::RenameKbEntry {
                project_id,
                source,
                rel_path,
                new_name,
            } => match self.kb_resolve(project_id, source) {
                Ok((found, base, key)) => {
                    match kb::ops::rename(&base, &found, &rel_path, &new_name, key.as_deref()) {
                        Ok(_new_rel) => self.kb_changed(client, project_id, source, &rel_path),
                        Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
                    }
                }
                Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
            },
            Message::DeleteKbEntry {
                project_id,
                source,
                rel_path,
            } => match self.kb_resolve(project_id, source) {
                Ok((found, base, key)) => {
                    match kb::ops::delete(&base, &found, &rel_path, key.as_deref()) {
                        Ok(()) => self.kb_changed(client, project_id, source, &rel_path),
                        Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
                    }
                }
                Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
            },
            Message::RevealKbPath {
                project_id,
                source,
                rel_path,
            } => match self.kb_resolve(project_id, source) {
                Ok((found, base, _key)) => match kb::ops::absolute(&base, &found, &rel_path) {
                    Ok(path) => {
                        if let Err(error) = kb::ops::reveal(&path) {
                            self.kb_failed(
                                client,
                                project_id,
                                source,
                                &rel_path,
                                FileError::Failed(error.to_string()),
                            );
                        }
                    }
                    Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
                },
                Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
            },
            Message::AskKbPath {
                project_id,
                source,
                rel_path,
            } => match self.kb_resolve(project_id, source) {
                Ok((found, base, _key)) => match kb::ops::absolute(&base, &found, &rel_path) {
                    Ok(path) => self.host.send(
                        To::Client(client),
                        Message::KbPath {
                            project_id,
                            source,
                            rel_path: rel_path.clone(),
                            path: path.to_string_lossy().into_owned(),
                        },
                    ),
                    Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
                },
                Err(error) => self.kb_failed(client, project_id, source, &rel_path, error),
            },

            // ── the git family ──────────────────────────────────────
            // Two arms, no syscall: the record is a lookup in memory and the work goes to the
            // worker with the root it resolved against. A status walk on this thread would stall
            // every pane behind it.
            Message::ProjectGit { project_id, repo } => {
                self.git_job(client, project_id, repo, git::Request::Overview);
            }
            Message::RefreshProjectGit { project_id, full } => {
                let request = if full {
                    git::Request::Full
                } else {
                    git::Request::Overview
                };
                self.git_job(client, project_id, String::new(), request);
            }
            Message::ProjectGitRefs {
                project_id,
                repo,
                with_tracking,
            } => {
                self.git_job(
                    client,
                    project_id,
                    repo,
                    git::Request::Refs { with_tracking },
                );
            }
            Message::ProjectGitLog {
                project_id,
                repo,
                cursor,
                count,
                rel_path,
                first_parent,
                rev,
            } => {
                self.git_job(
                    client,
                    project_id,
                    repo,
                    git::Request::Log {
                        cursor,
                        count,
                        rel_path,
                        first_parent,
                        rev,
                    },
                );
            }
            Message::WriteProjectGit {
                project_id,
                repo,
                op,
            } => {
                self.git_job(client, project_id, repo, git::Request::Write { op });
            }
            Message::ProjectGitChanged {
                project_id,
                repo,
                from,
                to,
            } => {
                self.git_job(client, project_id, repo, git::Request::Changed { from, to });
            }

            // ── the work family ─────────────────────────────────────
            // Sixteen arms and one helper. Every one names a project, and none of them touches a
            // user's folder — a task file lives under Kubiq's own config root, which the catalogue
            // and the view state already write from this thread.
            Message::ListWork { project_id } => {
                self.work_job(client, project_id, |work| work.list(project_id));
            }
            Message::CreateTask {
                project_id,
                title,
                session,
            } => {
                self.work_job(client, project_id, |work| {
                    work.create(project_id, title, session)
                });
            }
            Message::UpdateTask {
                project_id,
                task_id,
                title,
                description,
                priority,
            } => {
                self.work_job(client, project_id, |work| {
                    work.update(project_id, task_id, title, description, priority)
                });
                self.wake_runner(project_id, task_id);
            }
            Message::SetTaskField {
                project_id,
                task_id,
                field,
            } => {
                // A mission is its parent task, so the level control is where one comes into being
                // and where one is thrown away. Promotion writes nothing extra (no settings reads
                // as a legacy mission). Demoting one that has tasks or a live agent is refused
                // here, before anything is written: `Work` knows nothing about missions.
                let known = self.projects.record(project_id).is_some();
                let demoted = matches!(field, TaskField::Level(None))
                    && known
                    && self.missions.lock().is_mission(project_id, task_id);
                let live = self.live_set();
                let refusal = if demoted {
                    self.missions
                        .lock()
                        .demotion_refusal(project_id, task_id, &|a| live.contains(&a))
                } else {
                    None
                };
                if let Some(refusal) = refusal {
                    self.host.send(
                        To::Client(client),
                        Message::MissionError {
                            project_id,
                            task_id: Some(task_id),
                            error: refusal,
                        },
                    );
                    return;
                }
                self.work_job(client, project_id, |work| {
                    work.set_field(project_id, task_id, field)
                });
                if demoted {
                    let replies = self.missions.lock().gone(project_id, task_id, false);
                    self.answer(client, replies);
                } else {
                    self.wake_runner(project_id, task_id);
                }
            }
            Message::MoveTask {
                project_id,
                task_id,
                status,
                before,
            } => {
                // **A mission card's column is its phase**, and a phase moves only through the
                // mission's own controls (`MissionControl`) — the plan gate lives there. A drag of
                // a mission parent to another column is refused; one that lands in its own column
                // is a reorder and falls through to `move_task` with its `before`.
                let moved_mission = self.projects.record(project_id).is_some()
                    && self.missions.lock().is_mission(project_id, task_id)
                    && self
                        .work
                        .lock()
                        .tasks(project_id)
                        .1
                        .iter()
                        .any(|t| t.id == task_id && t.status != status);
                if moved_mission {
                    self.host.send(
                        To::Client(client),
                        Message::MissionError {
                            project_id,
                            task_id: Some(task_id),
                            error: "move a mission from its panel".to_string(),
                        },
                    );
                    return;
                }
                // A child's move writes its `Moved` line in `Work::move_task` itself.
                self.work_job(client, project_id, |work| {
                    work.move_task(project_id, task_id, status, before)
                });
                self.wake_runner(project_id, task_id);
            }
            Message::AssignTask {
                project_id,
                task_id,
                session,
            } => {
                self.work_job(client, project_id, |work| {
                    work.assign(project_id, task_id, session)
                });
            }
            Message::DeleteTask {
                project_id,
                task_id,
            } => {
                let mission = self.projects.record(project_id).is_some()
                    && self.missions.lock().is_mission(project_id, task_id);
                let parent = self.missions.lock().mission_of_task(project_id, task_id);
                self.work_job(client, project_id, |work| work.delete(project_id, task_id));
                // A deleted task must not leave its plan orphaned on disk. Guarded the same way
                // `work_job` guards every other plan-family arm below: a project the catalogue
                // does not hold gets nothing written under it, plan included.
                if self.projects.record(project_id).is_some() {
                    let replies = self
                        .plans
                        .lock()
                        .delete(&crate::plan::Target::plan(project_id, task_id));
                    self.answer(client, replies);
                    // The mission's directory rides the deletion the same way, for the same
                    // reason: documents keyed by a task that is gone can never be reached again.
                    if mission {
                        let replies = self.missions.lock().gone(project_id, task_id, true);
                        self.answer(client, replies);
                    } else if let Some(parent) = parent {
                        self.wake_runner(project_id, parent);
                    }
                }
            }
            Message::ArchiveTasks { project_id } => {
                self.work_job(client, project_id, |work| work.archive(project_id));
            }
            Message::AddStep {
                project_id,
                task_id,
                title,
            } => {
                self.work_job(client, project_id, |work| {
                    work.add_step(project_id, task_id, title)
                });
            }
            Message::RenameStep {
                project_id,
                task_id,
                step_id,
                title,
            } => {
                self.work_job(client, project_id, |work| {
                    work.rename_step(project_id, task_id, step_id, title)
                });
            }
            Message::RemoveStep {
                project_id,
                task_id,
                step_id,
            } => {
                self.work_job(client, project_id, |work| {
                    work.remove_step(project_id, task_id, step_id)
                });
            }
            Message::MoveStep {
                project_id,
                task_id,
                step_id,
                to,
            } => {
                self.work_job(client, project_id, |work| {
                    work.move_step(project_id, task_id, step_id, to)
                });
            }
            Message::ToggleStep {
                project_id,
                task_id,
                step_id,
            } => {
                self.work_job(client, project_id, |work| {
                    work.toggle_step(project_id, task_id, step_id)
                });
            }
            Message::AddComment {
                project_id,
                task_id,
                text,
                plugin,
            } => {
                self.work_job(client, project_id, |work| {
                    work.add_window_comment(project_id, task_id, plugin, text)
                });
            }
            Message::AssignAgent {
                project_id,
                agent_id,
                task_id,
            } => {
                self.work_job(client, project_id, |work| {
                    work.assign_agent(project_id, agent_id, task_id)
                });
                // The assignment is what the agent's mission is read from, so its facts are
                // settled straight after it — an agent moved onto a mission's task is in that
                // mission from its next tool call.
                let mission = self.settle_mission(project_id, agent_id);
                self.agents
                    .mcp_agents()
                    .set_mission(&agent_id.to_string(), mission);
            }
            Message::SendToAgent {
                project_id,
                agent_id,
                text,
            } => {
                self.work_job(client, project_id, |work| {
                    work.send_to_agent(project_id, agent_id, text)
                });
            }
            // Named boards (`T-360`): the registry, and the envelope a board's task edits travel in.
            Message::OnBoard { board, message } => self.board_job(client, board, *message),
            Message::ListBoards { project_id } => {
                self.work_job(client, project_id, |work| work.list_boards(project_id));
            }
            Message::CreateBoard { project_id, name } => {
                self.work_job(client, project_id, |work| {
                    work.create_board(project_id, name)
                });
            }
            Message::SetBoardEnabled {
                project_id,
                board,
                enabled,
            } => {
                self.work_job(client, project_id, |work| {
                    work.set_board_enabled(project_id, &board, enabled)
                });
            }
            Message::DeleteBoard { project_id, board } => {
                self.work_job(client, project_id, |work| {
                    work.delete_board(project_id, &board)
                });
            }

            // ── the annotated-document family ───────────────────────
            // Every arm here names a `DocumentHandle` and nothing else. What this decides is only
            // whether the project exists and where the document's body is — `plan_job` resolves
            // the handle to a `plan::Target` once, at the edge, and the level check for a plan
            // stays inside `crate::plan::Plans` on `work_job`'s own footing.
            Message::LoadPlan { doc } => {
                self.plan_job(client, &doc, |plans, target| plans.load(target));
            }
            Message::SavePlan {
                doc,
                body,
                expected,
            } => {
                // `SavePlan` is the interface's message and nothing else sends it, so the origin
                // is settled here and never looked at again. An agent's save arrives through
                // `kubiq-doc`'s `write_doc` and never becomes this message.
                //
                // `expected` is mandatory on the wire and is passed straight through: the window
                // never gets to skip the check, so a save made against a watermark somebody has
                // moved past is refused here with `PlanConflict` rather than landing on top of a
                // copy its author never read.
                self.plan_job(client, &doc, |plans, target| {
                    plans.save(target, body, &crate::plan::Saver::human(), Some(expected))
                });
            }
            Message::DeletePlan { doc } => {
                self.plan_job(client, &doc, |plans, target| plans.delete(target));
            }
            Message::ExportPlan { doc, rel_path } => {
                self.export_plan(client, &doc, rel_path);
            }
            Message::ListPlanAnnotations { doc, open } => {
                self.plan_job(client, &doc, |plans, target| {
                    if open {
                        plans.reopen_lineage(target);
                    }
                    plans.annotations(target)
                });
            }
            // The author is stamped from the path the message arrived on and never read off the
            // wire — `D121`'s rule for a task's comments, and a window is a user by construction.
            Message::AnnotatePlan {
                doc,
                block_id,
                quote,
                text,
                marks,
                to,
            } => {
                let mut thread = None;
                self.plan_job(client, &doc, |plans, target| {
                    let replies = plans.annotate(
                        target,
                        block_id,
                        quote,
                        kubiq_proto::work::CommentAuthor::User,
                        text,
                        marks,
                        to,
                    );
                    thread = crate::plan::queued_from(&replies, None);
                    replies
                });
                self.deliver_to_agent(&doc, thread, to);
            }
            // A window's disk merge kept the user's words over another writer's (`D208`): the
            // other side's passages become threads, checked against the disk and authored by
            // whoever provenance says moved it — `Plans::disk_conflicts`.
            Message::DocMergeConflicts { doc, conflicts } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.disk_conflicts(target, conflicts)
                });
            }
            Message::ReplyToAnnotation {
                doc,
                annotation_id,
                text,
                to,
            } => {
                let mut thread = None;
                self.plan_job(client, &doc, |plans, target| {
                    let replies = plans.reply_to(
                        target,
                        annotation_id,
                        kubiq_proto::work::CommentAuthor::User,
                        text,
                        to,
                    );
                    thread = crate::plan::queued_from(&replies, Some(annotation_id));
                    replies
                });
                self.deliver_to_agent(&doc, thread, to);
            }
            Message::MarkAnnotation {
                doc,
                annotation_id,
                mark,
                on,
            } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.set_mark(target, annotation_id, mark, on)
                });
            }
            Message::SetBlockHighlight {
                doc,
                block_ids,
                colour,
            } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.set_highlights(target, &block_ids, colour)
                });
            }
            Message::ResolveAnnotation {
                doc,
                annotation_id,
                resolved,
            } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.resolve(target, annotation_id, resolved)
                });
            }
            Message::ListPlanChanges {
                doc,
                since_revision,
            } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.changes(target, since_revision)
                });
            }
            Message::EditAnnotationComment {
                doc,
                annotation_id,
                comment_id,
                text,
            } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.edit_comment(target, annotation_id, comment_id, text)
                });
            }
            // ── the doc binding (`D207`) ──
            Message::SetDocAgent { doc, agent_id } => {
                let mut bound = false;
                self.plan_job(client, &doc, |plans, target| {
                    let replies = plans.set_agent(target, agent_id);
                    bound = !failed(&replies);
                    replies
                });
                if bound {
                    // A thread queued for the old agent is no longer its to answer.
                    for agent in self.doc_queue.drop_doc(&doc, agent_id) {
                        self.deliver_doc_queue(agent, doc.project_id());
                    }
                }
            }
            Message::SetDocAutoSend { doc, auto_send } => {
                self.plan_job(client, &doc, |plans, target| {
                    plans.set_auto_send(target, auto_send)
                });
            }
            Message::AskDocAgent {
                doc,
                annotation_ids,
            } => {
                let mut found = None;
                self.plan_job(client, &doc, |plans, target| {
                    match plans.awaiting_threads(target, &annotation_ids) {
                        Ok((binding, _)) if binding.agent.is_none() => vec![Reply::Asker(
                            crate::plan::doc_error(target, "no agent is bound to this document"),
                        )],
                        Ok((binding, threads)) => {
                            found = binding.agent.map(|agent| (agent, threads));
                            Vec::new()
                        }
                        Err(error) => vec![Reply::Asker(crate::plan::doc_error(target, error))],
                    }
                });
                // Nothing waiting on the agent is nothing to say: no message, no empty report.
                if let Some((agent, threads)) = found.filter(|(_, threads)| !threads.is_empty()) {
                    for thread in threads {
                        self.doc_queue.push(agent, thread);
                    }
                    self.deliver_doc_queue(agent, doc.project_id());
                }
            }

            // ── the mission family ──────────────────────────────────
            // Every arm notes the window as the one the mission's launches go to, then hands the
            // work to `Missions` with the liveness only this thread knows (contract §3).
            Message::ListMissions { project_id } => {
                self.mission_job(client, project_id, None, |missions, ctx| {
                    missions.list(project_id, ctx)
                });
            }
            Message::CreateMission {
                project_id,
                mission,
            } => {
                let file_plan = match &mission.initial_plan {
                    kubiq_proto::mission::InitialPlan::File { target } => {
                        Some(self.read_initial_plan(project_id, target))
                    }
                    _ => None,
                };
                self.mission_job(client, project_id, None, |missions, ctx| {
                    missions.create(project_id, *mission, file_plan, ctx)
                });
            }
            Message::SetMissionField {
                project_id,
                task_id,
                field,
            } => {
                // An open agent coordinates only if it was started with the coordinator's tools:
                // a conversation's servers are fixed at its start, and a revive cannot add them.
                if let kubiq_proto::mission::MissionField::CoordinatorAgent(Some(agent)) = &field
                    && let Some(missing) = self.missing_coordinator_tools(*agent)
                {
                    self.host.send(
                        To::Client(client),
                        Message::MissionError {
                            project_id,
                            task_id: Some(task_id),
                            error: format!(
                                "this agent cannot coordinate: it was started without {missing}"
                            ),
                        },
                    );
                    return;
                }
                self.mission_job(client, project_id, Some(task_id), |missions, ctx| {
                    missions.set_field(project_id, task_id, field, ctx)
                });
            }
            Message::MissionControl {
                project_id,
                task_id,
                action,
            } => {
                self.mission_job(client, project_id, Some(task_id), |missions, ctx| {
                    missions.control(project_id, task_id, action, ctx)
                });
            }
            Message::MissionTask {
                project_id,
                task_id,
                action,
            } => {
                let mission = self.missions.lock().mission_of_task(project_id, task_id);
                // Said by `start_task` on the listener's thread: the coordinator agent's ▶, whose
                // refusals are reported to it rather than to a window.
                let by_coordinator = client.is_host_voice();
                self.mission_job(client, project_id, mission, |missions, ctx| {
                    if by_coordinator {
                        missions.coordinator_task_action(project_id, task_id, action, ctx)
                    } else {
                        missions.task_action(project_id, task_id, action, ctx)
                    }
                });
            }
            Message::AddGuidance {
                project_id,
                task_id,
                text,
                send_to_running,
            } => {
                self.mission_job(client, project_id, Some(task_id), |missions, ctx| {
                    missions.guidance(project_id, task_id, text, send_to_running, ctx)
                });
            }
            Message::LoadHistory {
                project_id,
                task_id,
            } => {
                self.mission_job(client, project_id, None, |missions, _| {
                    crate::mission::Effects {
                        replies: missions.history(project_id, task_id),
                        ..Default::default()
                    }
                });
            }
            // The host's wake to itself, said by an MCP tool on the listener's thread.
            Message::MissionSchedule {
                project_id,
                task_id,
            } => {
                self.wake_runner(project_id, task_id);
            }

            Message::StartConversation {
                agent_id,
                project_id,
                session_id,
                rel_path,
                agent_type,
                account,
                definition,
                model,
                thinking,
                mode,
                mcps,
                skills,
                spawned_by,
                grants,
                policies,
                remote,
                workspace,
                system_prompt,
            } => {
                // D252: the workspace is made first, on the git thread, and the start runs in its
                // root once it exists. A refusal starts nothing.
                if let Some(spec) = workspace {
                    let start = Message::StartConversation {
                        agent_id,
                        project_id,
                        session_id,
                        rel_path,
                        agent_type,
                        account,
                        definition,
                        model,
                        thinking,
                        mode,
                        mcps,
                        skills,
                        spawned_by,
                        grants,
                        policies,
                        remote,
                        workspace: None,
                        system_prompt,
                    };
                    self.workspace_job(
                        client,
                        project_id,
                        git::worktree::Op::Create(spec),
                        git::worktree::Then::Start(Box::new(start)),
                    );
                    return;
                }
                self.start_conversation(
                    client,
                    agent_id,
                    project_id,
                    session_id,
                    rel_path,
                    agent_type,
                    account,
                    definition,
                    model,
                    thinking,
                    mode,
                    mcps,
                    skills,
                    spawned_by,
                    rw_paths(grants),
                    policies,
                    remote,
                    system_prompt,
                    false,
                );
            }
            Message::PromptAgent { agent_id, text } => {
                // **A prompt may come from the host's own voice**, not only from a window. The
                // voice owns no conversation, so it borrows the owning window's id for the
                // ownership check —
                // the same re-addressing the `AskUser` arm does in the other direction (`D138`).
                //
                // **And it only ever drives a conversation that is already live.** A voice prompt
                // is a line about the mission, never a reason to start a harness the user has not
                // started: for an agent that has not launched, the line is already in its thread
                // and that is the whole of the delivery.
                let voiced = client.is_host_voice();
                // **The user typed instead of answering.** A registered dialog *is* the question
                // this turn ended on, and answering it is what opens the next one — so a prompt
                // from the window closes whatever is on screen for it, and there is no path where
                // the same turn is both answered and spoken to (`D175`). Only a window's own
                // prompt: the host's voice is a mission line, not the user.
                if !voiced {
                    self.close_armed_dialogs(agent_id);
                    if self.drives(client, agent_id) {
                        self.user_spoke_to(agent_id);
                    }
                }
                let client = if voiced {
                    let Some((owner, _)) = self.conversation_owners.get(&agent_id) else {
                        return;
                    };
                    *owner
                } else {
                    client
                };
                // The asked half of the opening exchange, kept before the prompt is handed on
                // and moved. Only the first one: a conversation is named after what it was
                // started for, and a later turn is about where the work has got to.
                if !voiced
                    && let Some(pending) = self.pending_conversations.get_mut(&agent_id)
                    && !pending.named
                    && pending.opening_prompt.is_none()
                {
                    pending.opening_prompt = Some(text.clone());
                }
                // The user's side of the conversation, written down a turn at a time so a restore
                // can draw it when the harness will not replay it (`revive_conversation`). Only
                // the user's own turns, and only into a conversation this window owns.
                if !voiced
                    && self
                        .conversation_owners
                        .get(&agent_id)
                        .is_some_and(|(owner, _)| *owner == client)
                {
                    conversation_record::append_prompt(&self.sessions(), agent_id, now_ms(), &text);
                }
                if self.conversations.contains_key(&agent_id) {
                    self.drive(client, agent_id, |conversation| conversation.prompt(text));
                } else if !voiced {
                    self.launch_pending(client, agent_id, text);
                }
            }
            Message::CancelTurn { agent_id } => {
                if self.drives(client, agent_id) {
                    self.user_stopped(agent_id);
                }
                self.drive(client, agent_id, |conversation| conversation.cancel());
            }
            Message::AnswerPermission {
                agent_id,
                request_id,
                option_id,
            } => {
                self.drive(client, agent_id, |conversation| {
                    conversation.answer_permission(request_id, option_id)
                });
            }
            // ── the ask family ──────────────────────────────────────
            // Raised by the `kubiq-ask` tool through the host's own voice, not by a window: the
            // coordinator is the only half that knows which window owns the conversation, so it
            // does the addressing and the tool call knows nothing about clients (`D138`).
            Message::AskUser {
                agent_id,
                ask_id,
                questions,
                batch_at,
                batch_of,
            } => {
                // The headless agent of a space has nobody to ask, so nothing is allowed and no
                // question has an answer.
                if self.spaces.headless(agent_id)
                    && let Some((owner, _)) = self.conversation_owners.get(&agent_id).copied()
                {
                    let outcome = kubiq_proto::ask::AskOutcome::Chat;
                    self.dispatch(
                        owner,
                        Message::AnswerAsk {
                            agent_id,
                            ask_id,
                            outcome,
                        },
                    );
                    return;
                }
                match self.conversation_owners.get(&agent_id) {
                    Some((owner, _)) => self.host.send(
                        To::Client(*owner),
                        Message::AskUser {
                            agent_id,
                            ask_id,
                            questions,
                            batch_at,
                            batch_of,
                        },
                    ),
                    // Nobody to ask. Ended here rather than left to the timeout: a tool call that
                    // waits an hour for a window that does not exist is a wedged agent.
                    None => {
                        tracing::debug!(
                            agent = %agent_id,
                            ask = %ask_id,
                            "an ask was raised by a conversation nobody owns",
                        );
                        self.asks.end(ask_id, AskClosed::Gone);
                        // The same for the other mode, where there is no call to end and only a
                        // row to forget. Whatever that does to the row's batch is moot: there is
                        // no window to have answered the rest and no conversation to prompt.
                        let _ = self.armed.close(ask_id);
                    }
                }
            }
            Message::AnswerAsk {
                agent_id,
                ask_id,
                outcome,
            } => {
                // The same owner gate every conversation-family message passes, then whichever
                // table is holding this ask. An answer naming an ask nobody is holding — one that
                // timed out while the dialog was still open, or a second answer — is dropped
                // quietly by both.
                if !self.drives(client, agent_id) || !self.ask_belongs(ask_id, agent_id) {
                    return;
                }
                // The two modes differ only here. A parked call is released with the outcome and
                // reads it as its own tool result; a registered dialog has no call left to
                // release, so the outcome becomes the next turn instead (`D175`). `Chat` sends
                // nothing either way: the user would rather type, and that is what they do next.
                //
                // **The armed table is asked first, and that is what makes a late answer land.**
                // A parked call that gave up on its bound hands its row over to the armed table
                // under the same id (`D191`), so an answer arriving after the tool result has
                // gone finds it here rather than falling through to a call nobody is holding.
                //
                // **And an armed answer may not be the whole of what is waiting.** Everything one
                // turn registered is raised together, so answering the first of three settles a
                // row and submits nothing — the prompt is opened once, by whichever answer
                // completes the set, and carries all of them (`G362`). A set nobody said anything
                // to opens no turn at all.
                if let Some(gate) = self.cell_gates.remove(&ask_id) {
                    self.decide_cell_gate(gate, &outcome);
                }
                // A database write's confirm dialog is decided before the armed table settles the
                // row, so the write is never left without its decision (`D262`).
                self.sql.writes.decide(ask_id, &outcome);
                self.store_mcp.writes.decide(ask_id, &outcome);
                // An agent's action is told to it as a result, so its card adds no answer to the
                // batch's own prose (`D326`).
                self.crew.edit(ask_id, &outcome);
                let outcome = match self.crew.decide(ask_id, crate::crew::choice(&outcome)) {
                    true => kubiq_proto::ask::AskOutcome::Chat,
                    false => outcome,
                };
                match self.armed.answer(ask_id, &outcome) {
                    crate::armed::Answering::Settled(settled) => {
                        self.settle_batch(client, agent_id, settled);
                    }
                    crate::armed::Answering::Waiting { .. } => {}
                    crate::armed::Answering::NotOurs => {
                        self.asks.answer(ask_id, outcome);
                    }
                }
            }
            // The one ask message that travels both ways, so the sender is what tells them apart.
            // The owning window is the only client that says it: it holds no conversation to draw
            // the ask in, and the parked call is freed here rather than left to the timeout.
            // Anything else on this arm came from the `kubiq-ask` thread's own voice — a wait that
            // gave up — and the host's voice owns no conversation, so the two never read as each
            // other. That one is addressed exactly as `AskUser` above is.
            Message::AskEnded {
                agent_id,
                ask_id,
                why,
            } => match self.conversation_owners.get(&agent_id).copied() {
                Some((owner, _)) if owner == client && !self.ask_belongs(ask_id, agent_id) => {}
                Some((owner, _)) if owner == client => {
                    // An id the host is no longer holding — one that timed out first — is
                    // dropped quietly by the table. Both tables: a window that cannot draw a
                    // registered dialog leaves nothing to answer either.
                    //
                    // **Giving one dialog up settles its row rather than forgetting it**, so a
                    // set raised together is not wedged by the one the user dismissed: it
                    // contributes nothing, and if it was the last one still open the rest is
                    // submitted here (`G362`).
                    self.asks.end(ask_id, why);
                    self.sql.writes.dismiss(ask_id);
                    self.store_mcp.writes.dismiss(ask_id);
                    if let crate::armed::Answering::Settled(settled) = self.armed.close(ask_id) {
                        self.settle_batch(client, agent_id, settled);
                    }
                }
                Some((owner, _)) => self.host.send(
                    To::Client(owner),
                    Message::AskEnded {
                        agent_id,
                        ask_id,
                        why,
                    },
                ),
                // No owner: nobody to tell, and nothing the table is still holding for it — the
                // `AskUser` arm above ended it as `Gone` when it was raised.
                None => {}
            },

            Message::SetAgentConfig {
                agent_id,
                config_id,
                value,
            } => {
                // Nothing is running yet: the pick is only remembered, for `launch_pending` to
                // pass as `RunFlags.model` — a model cannot change after launch (see
                // `_docs/inbox/completed/agent-setup.md`'s Traps), so a live conversation still goes through
                // `drive`/`Conversation::set_config` exactly as before.
                if self.pending_conversations.contains_key(&agent_id) {
                    if !self.drives(client, agent_id) {
                        return;
                    }
                    let pending = self
                        .pending_conversations
                        .get_mut(&agent_id)
                        .expect("just checked above");
                    if config_id == "model" {
                        // ponytail: re-reads the cache rather than holding the probe's result; a
                        // miss would cost one re-probe and cannot happen — the discovery thread
                        // wrote the cache before it ever sent the `ConfigOptions` that made this
                        // pick possible.
                        let account_key = pending.account.clone().unwrap_or_default();
                        let catalogue = probe_catalogue(
                            &pending.agent_type,
                            &account_key,
                            self.agents.commands(),
                            &self.catalogue,
                        )
                        .unwrap_or_default();
                        // The thinking picker the window is *already* showing, rebuilt from the
                        // same inputs that produced it: the previous pick, or — before any pick —
                        // the remembered-or-default resolution the discovery thread used.
                        let (last_model, last_thinking) = self
                            .catalogue
                            .last_used(&pending.agent_type)
                            .unwrap_or_default();
                        let resend = config_options_after_model_pick(
                            &pending.agent_type,
                            &catalogue,
                            &advertised_model(
                                &catalogue,
                                pending.chosen_model.as_deref(),
                                &last_model,
                            ),
                            match pending.chosen_model {
                                // Every re-send resets thinking to the model's own default, so
                                // that is what the last one showed.
                                Some(_) => "",
                                None => &last_thinking,
                            },
                            &value,
                        );

                        pending.chosen_model = Some(value);
                        pending.catalogue = catalogue;
                        if let Some(options) = resend {
                            // Pre-increment, mirroring the pump's own `seq += 1` before it sends:
                            // the discovery thread's message already claimed seq 1, so a resend
                            // is seq 2, and `next_seq` still names "the last seq used" when
                            // `launch_pending` later hands it to `Conversation::start` as the
                            // pump's own starting point.
                            pending.next_seq += 1;
                            let seq = pending.next_seq;
                            self.host.mailbox(To::Client(client)).send(
                                Message::ConversationUpdate {
                                    agent_id,
                                    seq,
                                    update: Box::new(ConvUpdate::ConfigOptions(options)),
                                    raw: None,
                                },
                            );
                        }
                    } else if config_id == "thinking" {
                        pending.chosen_thinking = Some(value);
                    } else if config_id == "mode" {
                        pending.chosen_mode = Some(value);
                    } else {
                        tracing::debug!(
                            agent = %agent_id,
                            config_id,
                            "no such config on an agent that has not launched yet"
                        );
                    }
                    // A pick is part of the recipe, so the row has to hear about it — a relaunch
                    // after a restart runs what the picker last said, not what it started with.
                    self.remember_conversation(agent_id);
                } else {
                    self.drive(client, agent_id, |conversation| {
                        conversation.set_config(config_id, value)
                    });
                }
            }
            Message::EndConversation { agent_id } => {
                // Read before `end_conversation` takes the entry with it: the window that has to
                // hear the conversation is gone for good is whichever one owned it.
                let owner = self.conversation_owners.get(&agent_id).map(|(c, _)| *c);
                self.end_conversation(agent_id, StopReason::Cancelled);
                for child in self.crew.deleted(agent_id) {
                    self.publish_control(child);
                }
                // The one place the user really means *gone*. `end_conversation` only parks a
                // persistent conversation, so the delete is spelled out here — and it is all three
                // of the run directory, Kubiq's own row and the library's session record. Never one
                // without the others: a row with no directory offers a resume that comes back
                // empty, and a record with no row is a conversation nothing can name. The last two
                // share one directory, so the second call takes both.
                // The figures are in that shared directory too, and a call still in flight must not
                // write one back. A fork that still copies them delays the delete.
                self.agents.retire_agent(agent_id);
                conversation_record::forget(&self.sessions(), agent_id);
                let dir = self.sessions().join(agent_id.to_string());
                self.canvases.forget(agent_id);
                self.figures.forget(agent_id, move || {
                    let _ = std::fs::remove_dir_all(dir);
                });
                // `end_conversation` says nothing on its own — `ConversationEnded` would say the
                // transcript stays, which here is exactly wrong. Only the window that had it open
                // has anything to drop.
                if let Some(client) = owner {
                    self.host.send(
                        To::Client(client),
                        Message::ConversationDeleted { agent_id },
                    );
                }
            }
            Message::UnloadConversation { agent_id } => {
                if self.drives(client, agent_id) {
                    self.user_stopped(agent_id);
                }
                self.unload_conversation(client, agent_id);
            }
            Message::AbortConversation { agent_id } => {
                if self.drives(client, agent_id) {
                    self.user_stopped(agent_id);
                }
                self.abort_conversation(client, agent_id);
            }
            Message::ResumeConversation { agent_id } => {
                self.resume_conversation(client, agent_id);
            }
            Message::AskConversationSetup { agent_id } => {
                self.send_conversation_setup(client, agent_id);
            }
            Message::UpdateConversationSetup { agent_id, setup } => {
                self.update_conversation_setup(client, agent_id, setup);
            }
            Message::SetConversationPersistent {
                agent_id,
                persistent,
            } => {
                self.set_conversation_persistent(client, agent_id, persistent);
            }
            Message::SetConversationAcceptAll {
                agent_id,
                accept_all,
            } => {
                self.set_conversation_accept_all(client, agent_id, accept_all);
            }
            Message::SetConversationBackground {
                agent_id,
                background,
            } => self.set_background(client, agent_id, background),
            Message::RevokeAgentLeases { agent_id } => self.revoke_leases(client, agent_id),
            Message::AnswerAgentBudget { agent_id, go_on } => {
                self.answer_budget(client, agent_id, go_on)
            }
            Message::StopAgentFamily { agent_id } => self.stop_family(client, agent_id),
            Message::InspectAgent { agent_id } => self.inspect_agent(client, agent_id),
            Message::AgentInspected { .. } => {
                tracing::warn!("the host was sent an inspection, which only it may send");
            }
            Message::RenameConversation { agent_id, name } => {
                self.rename_conversation(client, agent_id, name);
            }
            Message::SetConversationDebugDump {
                agent_id,
                debug_dump,
            } => {
                self.set_conversation_debug_dump(client, agent_id, debug_dump);
            }
            Message::ReviveConversation {
                source,
                agent_id,
                project_id,
                session_id,
                remote,
            } => {
                self.revive_conversation(client, source, agent_id, project_id, session_id, remote);
            }
            Message::ListHarnessHistory { project_id } => {
                self.history_job(client, project_id);
            }
            Message::ResumeHarnessSession {
                agent_id,
                project_id,
                session_id,
                rel_path,
                agent_type,
                account,
                harness_session_id,
            } => {
                self.resume_harness_session(
                    client,
                    agent_id,
                    project_id,
                    session_id,
                    rel_path,
                    agent_type,
                    account,
                    harness_session_id,
                );
            }

            // ── the search family ───────────────────────────────────
            // Two arms. The walk runs on the search worker, not here; this thread only resolves
            // the project and hands over a job.
            Message::SearchProject {
                project_id,
                search_id,
                query,
                scope: _, // v1: `Files` and `Project` search the same thing.
                filter,
            } => {
                self.search_job(client, project_id, search_id, query, filter);
            }
            Message::CancelSearch {
                project_id,
                search_id,
            } => {
                if let Some((active_id, cancel)) = self.active_searches.get(&project_id)
                    && *active_id == search_id
                    && !cancel.load(Ordering::Relaxed)
                {
                    cancel.store(true, Ordering::Relaxed);
                    tracing::info!(search = %search_id, project = %project_id, "search cancelled");
                }
            }

            // ── the nav family ──────────────────────────────────────
            // Resolved here, answered on the nav threads. A request for a project the catalogue
            // does not hold is answered empty at once.
            Message::FindDefinition {
                pane_id,
                nav_id,
                project_id,
                path,
                name,
                kind_hint,
                receiver,
                qualifier,
            } => {
                let request = crate::nav::Request::Definition {
                    path,
                    name,
                    kind_hint,
                    receiver,
                    qualifier,
                };
                self.nav_job(client, pane_id, nav_id, project_id, request);
            }
            Message::FindReferences {
                pane_id,
                nav_id,
                project_id,
                name,
                text_matches,
            } => {
                let request = crate::nav::Request::References { name, text_matches };
                self.nav_job(client, pane_id, nav_id, project_id, request);
            }
            Message::ProjectSymbols {
                pane_id,
                nav_id,
                project_id,
                query,
            } => {
                let request = crate::nav::Request::Symbols { query };
                self.nav_job(client, pane_id, nav_id, project_id, request);
            }
            // Only the window that started a request can stop it. `project_id` routed the cancel
            // here; the id alone names the request.
            Message::CancelNav {
                pane_id: _,
                nav_id,
                project_id: _,
            } => {
                if self
                    .active_navs
                    .get(&nav_id)
                    .is_some_and(|nav| nav.client == client)
                    && let Some(nav) = self.active_navs.remove(&nav_id)
                {
                    nav.cancel.store(true, Ordering::Relaxed);
                }
                self.active_navs
                    .retain(|_, nav| !nav.cancel.load(Ordering::Relaxed));
            }

            // ── the browser family ──────────────────────────────────
            // A runbook request is the runbook thread's: resolved against the project's local folder
            // here, served there, in order. A drone-served project has no local folder to run in.
            Message::Runbook {
                project_id,
                rel,
                request,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                match self.projects.record(project_id) {
                    Some(record) if record.runs_on.is_none() => {
                        self.runbooks.submit(
                            asker,
                            project_id,
                            &PathBuf::from(&record.path),
                            &rel,
                            request,
                        );
                    }
                    found => {
                        let reason = if found.is_some() {
                            "this project's runbooks run on the drone that serves it, which is not attached"
                        } else {
                            "no such project"
                        };
                        asker.send(Message::RunbookEvent {
                            project_id,
                            rel,
                            event: Box::new(kubiq_proto::runbook::RunbookEvent::Refused {
                                reason: reason.to_string(),
                            }),
                        });
                    }
                }
            }
            Message::RunbookEvent { .. } => {
                tracing::warn!("the host was sent a runbook event, which only it may send");
            }

            // ── the API family ──────────────────────────────────────
            // Rooted as a runbook is: the files are in the folder the window shows, and the list,
            // the values and the secrets are the owner's. `Api` queues all of it, so nothing here
            // blocks. A drone-served project has no local folder to read.
            Message::Api {
                project_id,
                request,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                let owner = self.projects.owner_record(project_id);
                match self.projects.record(project_id) {
                    Some(record) if record.runs_on.is_none() => {
                        let workspace = owner
                            .and_then(|owner| owner.workspace(project_id))
                            .map_or_else(|| record.name.clone(), |ws| ws.name.clone());
                        let roots = owner.map_or_else(
                            || vec![project_id],
                            |owner| {
                                std::iter::once(owner.id)
                                    .chain(owner.workspaces.iter().map(|ws| ws.id))
                                    .collect()
                            },
                        );
                        self.api.handle(
                            crate::api::Ctx {
                                asker,
                                everyone: self.host.mailbox(To::Everyone),
                                project_id,
                                project_path: PathBuf::from(&record.path),
                                workspace,
                                roots,
                            },
                            *request,
                        );
                    }
                    found => {
                        let reason = if found.is_some() {
                            "This project runs on a drone. Kubiq cannot send its API requests yet."
                        } else {
                            "There is no such project."
                        };
                        asker.send(Message::ApiEvent {
                            project_id,
                            event: Box::new(kubiq_proto::api::ApiEvent::Refused {
                                reason: reason.to_string(),
                            }),
                        });
                    }
                }
            }
            Message::ApiEvent { .. } => {
                tracing::warn!("the host was sent an API event, which only it may send");
            }

            // ── the test family ─────────────────────────────────────
            // Answered by the test worker on a thread of its own, against the project's local
            // folder. A drone-served project has no local folder to run in.
            Message::Tests {
                project_id,
                request,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                match self.projects.record(project_id) {
                    Some(record) if record.runs_on.is_none() => {
                        self.tests
                            .submit(asker, project_id, PathBuf::from(&record.path), request);
                    }
                    found => {
                        let reason = if found.is_some() {
                            "this project's tests run on the drone that serves it"
                        } else {
                            "no such project"
                        };
                        asker.send(Message::TestsEvent {
                            project_id,
                            event: Box::new(kubiq_proto::tests::TestsEvent::Refused {
                                reason: reason.to_string(),
                            }),
                        });
                    }
                }
            }
            Message::TestsEvent { .. } => {
                tracing::warn!("the host was sent a test event, which only it may send");
            }

            // ── the discovery family ────────────────────────────────
            // Project discovery's: a start seeds the draft there and starts the agent here, as the
            // window's own `StartConversation` would, with `kubiq-discovery` added and the
            // discovery prompt as its first turn. Every other request is answered there.
            Message::Discovery {
                project_id,
                request,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                let refuse = |reason: &str| {
                    asker.send(Message::DiscoveryEvent {
                        project_id,
                        event: Box::new(kubiq_proto::discovery::DiscoveryEvent::Refused {
                            reason: reason.to_string(),
                        }),
                    });
                };
                let folder = match self.projects.record(project_id) {
                    Some(record) if record.runs_on.is_none() => PathBuf::from(&record.path),
                    Some(_) => {
                        refuse(
                            "project discovery runs on this machine only, and this project is served by a drone",
                        );
                        return;
                    }
                    None => {
                        refuse("no such project");
                        return;
                    }
                };
                let kubiq_proto::discovery::DiscoveryRequest::Start {
                    agent,
                    sections,
                    prompt,
                } = request
                else {
                    self.discoveries.request(asker, project_id, folder, request);
                    return;
                };
                let running = |id: &AgentId| {
                    self.conversations.contains_key(id)
                        || self.pending_conversations.contains_key(id)
                };
                let text = match self.discoveries.start(
                    project_id,
                    &folder,
                    agent.clone(),
                    sections,
                    prompt,
                    &running,
                ) {
                    Ok(text) => text,
                    Err((reason, draft)) => {
                        if let Some(draft) = draft {
                            asker.send(Message::DiscoveryEvent {
                                project_id,
                                event: Box::new(kubiq_proto::discovery::DiscoveryEvent::Draft(
                                    Some(Box::new(draft)),
                                )),
                            });
                        }
                        refuse(&reason);
                        return;
                    }
                };
                let agent_id = agent.agent_id;
                self.dispatch(
                    client,
                    Message::StartConversation {
                        agent_id,
                        project_id,
                        session_id: agent.session_id,
                        rel_path: None,
                        agent_type: agent.agent_type,
                        account: agent.account,
                        definition: agent.definition,
                        model: agent.model,
                        thinking: agent.thinking,
                        mode: agent.mode,
                        mcps: vec![crate::mcp::catalogue::KUBIQ_DISCOVERY.to_string()],
                        skills: Vec::new(),
                        spawned_by: None,
                        grants: Vec::new(),
                        policies: Vec::new(),
                        remote: None,
                        workspace: None,
                        system_prompt: None,
                    },
                );
                if self.pending_conversations.contains_key(&agent_id) {
                    self.dispatch(client, Message::PromptAgent { agent_id, text });
                } else {
                    let asker = self.host.mailbox(To::Client(client));
                    asker.send(Message::DiscoveryEvent {
                        project_id,
                        event: Box::new(kubiq_proto::discovery::DiscoveryEvent::Refused {
                            reason: "The discovery's agent did not start. The draft is kept."
                                .to_string(),
                        }),
                    });
                }
            }
            Message::DiscoveryEvent { .. } => {
                tracing::warn!("the host was sent a discovery event, which only it may send");
            }

            // ── the notebook family ─────────────────────────────────
            // The notebook worker's: resolved against the project's folder here, served there.
            Message::Notebook {
                project_id,
                path,
                request,
            } => {
                let asker = self.host.mailbox(To::Client(client));
                match self.projects.record(project_id) {
                    Some(record) if record.runs_on.is_none() => {
                        self.notebooks.submit(crate::notebook::Job::Request {
                            client,
                            asker,
                            project_id,
                            root: PathBuf::from(&record.path),
                            path,
                            request,
                        });
                    }
                    found => {
                        let error = if found.is_some() {
                            "Notebook not opened: kernels run on this machine only, and this project is served by a drone"
                        } else {
                            "Notebook not opened: no such project"
                        };
                        asker.send(Message::NotebookEvent {
                            project_id,
                            path,
                            event: Box::new(kubiq_proto::notebook::NotebookEvent::Failed {
                                error: error.to_string(),
                            }),
                        });
                    }
                }
            }
            Message::NotebookEvent { .. } => {
                tracing::warn!("the host was sent a notebook event, which only it may send");
            }
            // A cell document's event for its bound agent: the doc queue's, beside its comments.
            Message::QueueDocEvent {
                project_id,
                agent_id,
                event,
            } => {
                // The conversation went after the space sent this.
                if event.server == kubiq_cells::SPACES && !self.hears_spaces(project_id, agent_id) {
                    self.end_space_events(agent_id);
                    return;
                }
                self.doc_queue.push_event(agent_id, project_id, event);
                self.deliver_doc_queue(agent_id, project_id);
            }
            // A cell document's run gate, as the agent's armed dialog (`D210`).
            Message::ArmCellGate {
                project_id,
                agent_id,
                doc,
                server,
                run,
                question,
            } => {
                let ask_id = self.armed.arm(agent_id, vec![question]);
                self.cell_gates
                    .insert(ask_id, (project_id, agent_id, doc, server, run));
            }
            // History is the worker's: this thread hands a job over and returns. A project the
            // catalogue does not hold gets nothing — no directory is resolved, nothing written
            // for an id a window made up or one that was just forgotten (`board_job`'s check).
            Message::BrowserHistoryGet { project_id }
            | Message::BrowserHistoryAdd { project_id, .. }
            | Message::BrowserHistoryClear { project_id }
                if self.projects.record(project_id).is_none() =>
            {
                tracing::debug!(project = %project_id, "browser history for no such project");
            }
            Message::BrowserHistoryGet { project_id } => {
                self.browser_history.submit(crate::browser::Job::Get {
                    project_id,
                    asker: self.host.mailbox(To::Client(client)),
                });
            }
            Message::BrowserHistoryAdd {
                project_id,
                url,
                title,
            } => {
                self.browser_history.submit(crate::browser::Job::Add {
                    project_id,
                    url,
                    title,
                    at: chrono::Utc::now(),
                });
            }
            Message::BrowserHistoryClear { project_id } => {
                self.browser_history
                    .submit(crate::browser::Job::Clear { project_id });
            }

            // ── publish ──────────────────────
            // Binding a port and probing one are quick, so both run here. Each server answers
            // on its own thread (`crate::publish`).
            // The probe connects to each candidate port, so it answers from a thread of its own.
            Message::SuggestPublishPort { project_id } => {
                let asker = self.host.mailbox(To::Client(client));
                self.publishes.suggest(project_id, asker);
            }
            Message::StartPublish {
                project_id,
                rel_path,
                port,
                bind,
                spa_fallback,
            } => {
                let remote = self
                    .projects
                    .record(project_id)
                    .is_some_and(|record| record.runs_on.is_some());
                let started = match self.project_root(project_id) {
                    // Its folder is on the drone, and this host would serve whatever is at the
                    // same path here.
                    Some(_) if remote => {
                        Err("A project that runs on a remote host cannot be published.".to_string())
                    }
                    Some(root) => self.publishes.start(
                        client,
                        project_id,
                        &root,
                        &rel_path,
                        port,
                        &bind,
                        spa_fallback,
                        self.host.mailbox(To::Everyone),
                    ),
                    None => Err("This project is not in the catalogue.".to_string()),
                };
                match started {
                    Ok(publish) => self
                        .host
                        .send(To::Everyone, Message::PublishStarted { publish }),
                    Err(reason) => self.host.send(
                        To::Client(client),
                        Message::PublishFailed {
                            project_id,
                            rel_path,
                            reason,
                        },
                    ),
                }
            }
            // `None` is every publish of exactly this root: what a window sends as it closes it.
            // A sibling workspace and the parent project keep theirs. Only `ForgetProject`
            // stops a whole family.
            Message::StopPublish {
                project_id,
                publish_id,
            } => {
                let stopped = self.publishes.stop_where(|publish, _| match publish_id {
                    Some(id) => publish.id == id,
                    None => publish.project_id == project_id,
                });
                self.say_publishes_stopped(stopped);
            }
            Message::ListPublishes => self.host.send(
                To::Client(client),
                Message::Publishes {
                    publishes: self.publishes.list(),
                },
            ),
            Message::PublishPortSuggested { .. }
            | Message::PublishStarted { .. }
            | Message::PublishMoved { .. }
            | Message::PublishFailed { .. }
            | Message::PublishStopped { .. }
            | Message::Publishes { .. } => {
                tracing::warn!("the host was sent a publish answer, which only it may send");
            }

            // ── share ────────────────────────
            // Walking a folder, packing, encrypting and uploading all run on threads of their
            // own (`crate::share`), which answer the windows directly.
            Message::ShareSummary {
                project_id,
                rel_path,
            } => match self.share_root(project_id) {
                Ok(root) => crate::share::summarize_job(
                    root,
                    project_id,
                    rel_path,
                    self.host.mailbox(To::Client(client)),
                ),
                Err(reason) => self.host.send(
                    To::Client(client),
                    Message::ShareFailed {
                        project_id,
                        rel_path,
                        share_id: None,
                        reason,
                    },
                ),
            },
            Message::StartShare {
                project_id,
                rel_path,
                downloads,
                expiry_secs,
                zip,
            } => {
                let server = self
                    .settings
                    .host()
                    .share_server
                    .unwrap_or_else(|| kubiq_proto::share::DEFAULT_SERVER.to_string());
                let started = self.share_root(project_id).and_then(|root| {
                    self.shares.start(
                        client,
                        project_id,
                        &root,
                        &rel_path,
                        downloads,
                        expiry_secs,
                        zip,
                        &server,
                        self.host.mailbox(To::Everyone),
                    )
                });
                // `ShareStarted` went out from `start` itself, ahead of anything its thread says.
                match started {
                    Ok(_) => {}
                    Err(reason) => self.host.send(
                        To::Client(client),
                        Message::ShareFailed {
                            project_id,
                            rel_path,
                            share_id: None,
                            reason,
                        },
                    ),
                }
            }
            // `None` is every share of exactly this root: what a window sends as it closes it.
            Message::DeleteShare {
                project_id,
                share_id,
            } => {
                let deleted = self.shares.delete_where(|share, _| {
                    share.project_id == project_id && share_id.is_none_or(|id| share.id == id)
                });
                self.say_shares_deleted(deleted);
            }
            Message::ListShares => self.host.send(
                To::Client(client),
                Message::Shares {
                    shares: self.shares.list(),
                },
            ),
            Message::ShareSummarized { .. }
            | Message::ShareStarted { .. }
            | Message::ShareProgress { .. }
            | Message::ShareReady { .. }
            | Message::ShareFailed { .. }
            | Message::ShareDeleted { .. }
            | Message::Shares { .. } => {
                tracing::warn!("the host was sent a share answer, which only it may send");
            }
            // Raised by a `kubiq-browser` tool call through the host's own voice, not by a window:
            // this thread is the half that knows which window owns what, so it does the
            // addressing — the `AskUser` arm's shape (`D138`). Exactly one window is asked.
            Message::BrowserCommand {
                project_id,
                req_id,
                cmd,
                space,
            } => {
                if !client.is_host_voice() {
                    tracing::warn!("{client} sent a BrowserCommand, which only the host says");
                    return;
                }
                self.ask_one_window(
                    project_id,
                    req_id,
                    Message::BrowserCommand {
                        project_id,
                        req_id,
                        cmd,
                        space,
                    },
                );
            }
            Message::BrowserReply {
                project_id: _,
                req_id,
                result,
            } => {
                self.browser_commands.reply(client, req_id, result);
            }
            // A figure only a window can draw, on the browser's own shape: said by a `kubiq-figure`
            // call through the host's voice, addressed here, and waiting in the same table.
            Message::FigureRender {
                project_id,
                req_id,
                ask,
            } => {
                if !client.is_host_voice() {
                    tracing::warn!("{client} sent a FigureRender, which only the host says");
                    return;
                }
                self.ask_one_window(
                    project_id,
                    req_id,
                    Message::FigureRender {
                        project_id,
                        req_id,
                        ask,
                    },
                );
            }
            Message::FigureRendered {
                project_id: _,
                req_id,
                result,
            } => {
                self.browser_commands
                    .reply(client, req_id, crate::mcp::figure_answered(&result));
            }
            // A brief whose background agent failed. The run loop starts the next one.
            Message::RetryFigure {
                agent_id,
                figure_id,
            } => {
                if !self.drives(client, agent_id) {
                    return;
                }
                if let Some((_, project_id)) = self.conversation_owners.get(&agent_id).copied() {
                    let project_id = self.projects.project_of(project_id);
                    self.figures.retry(agent_id, project_id, &figure_id);
                }
            }
            // Said through the host's voice when a background agent moves a figure on, and
            // addressed here to the window that shows the conversation.
            Message::FigureChanged { agent_id, figure } if client.is_host_voice() => {
                if let Some((owner, _)) = self.conversation_owners.get(&agent_id).copied() {
                    self.host.send(
                        To::Client(owner),
                        Message::FigureChanged { agent_id, figure },
                    );
                }
            }
            Message::Canvas {
                agent_id,
                canvas_id,
                request,
            } => {
                if !self.drives(client, agent_id) {
                    return;
                }
                let desk = self.canvas_desk(agent_id);
                let at = crate::canvas::At {
                    agent: agent_id,
                    id: canvas_id,
                };
                self.canvases.request(at, *request, desk);
            }
            // Said through the host's voice, and addressed here as a figure is.
            Message::CanvasEvent {
                agent_id,
                canvas_id,
                event,
            } if client.is_host_voice() => {
                if let Some((owner, _)) = self.conversation_owners.get(&agent_id).copied() {
                    self.host.send(
                        To::Client(owner),
                        Message::CanvasEvent {
                            agent_id,
                            canvas_id,
                            event,
                        },
                    );
                }
            }
            Message::CanvasEvent { .. } => {
                tracing::warn!("{client} sent a CanvasEvent, which only the host says");
            }
            // A card that the user placed, such as a pinned canvas. It gets its number here.
            Message::ConversationUpdate {
                agent_id, update, ..
            } if client.is_host_voice() => self.place_card(agent_id, *update),
            Message::FigureChanged { .. } | Message::FigureShow { .. } => {
                tracing::warn!("the host was sent a figure, which only it may send");
            }
            // Raised by a `kubiq-remote` tool call through the host's own voice, addressed here to
            // the one window that owns the calling agent — `BrowserCommand`'s shape. The window
            // relays it to the drone unread and relays the drone's result back (`D226`).
            Message::RemoteToolCall {
                call_id,
                project_id,
                remote,
                root,
                op,
            } => {
                if !client.is_host_voice() {
                    tracing::warn!("{client} sent a RemoteToolCall, which only the host says");
                    return;
                }
                let Some(caller) = self.remote_calls.caller(call_id) else {
                    return;
                };
                match self.browser_target(&caller, project_id) {
                    Some(owner) => {
                        self.remote_calls.sent_to(call_id, owner);
                        self.host.send(
                            To::Client(owner),
                            Message::RemoteToolCall {
                                call_id,
                                project_id,
                                remote,
                                root,
                                op,
                            },
                        );
                    }
                    None => {
                        self.remote_calls
                            .finish(call_id, Err(crate::mcp::remote::NO_WINDOW.to_string()));
                    }
                }
            }
            Message::RemoteToolResult {
                project_id: _,
                call_id,
                result,
            } => {
                self.remote_calls.reply(client, call_id, result);
            }

            // ── the database family ─────────────────────────────────
            // Every driver call blocks, so none is made here: `Db` queues each on a session thread
            // of its own and answers through the mailboxes handed over with it.
            message @ (Message::DbConnections { .. }
            | Message::SaveDbConnection { .. }
            | Message::DeleteDbConnection { .. }
            | Message::TestDbConnection { .. }
            | Message::DbPassword { .. }
            | Message::DbTree { .. }
            | Message::DbExportDbml { .. }
            | Message::DbTableProps { .. }
            | Message::DbObjectProps { .. }
            | Message::DbRoles { .. }
            | Message::DbTablespaces { .. }
            | Message::DbSettings { .. }
            | Message::DbActivity { .. }
            | Message::DbSignalBackend { .. }
            | Message::DbMaintenance { .. }
            | Message::DbCopy { .. }
            | Message::DbBackup { .. }
            | Message::DbRestore { .. }
            | Message::DbUtilityTools { .. }
            | Message::DbRestoreFile { .. }
            | Message::DbJobCancel { .. }
            | Message::DbAdminApply { .. }
            | Message::DbTablePage { .. }
            | Message::DbQuery { .. }
            | Message::DbApplyEdits { .. }
            | Message::DbDocQuery { .. }
            | Message::DbDocSchema { .. }
            | Message::DbDocApply { .. }
            | Message::DbDocExplain { .. }
            | Message::DbCancel { .. }
            | Message::DbCloseSession { .. }
            | Message::DbDisconnect { .. }
            | Message::DbEditors { .. }
            | Message::DbEditorEdit { .. }
            | Message::CreateDbFile { .. }
            | Message::QueryFiles { .. }
            | Message::ReadQueryFile { .. }
            | Message::CreateQueryFile { .. }
            | Message::CreateQueryFolder { .. }
            | Message::WriteQueryFile { .. }
            | Message::EditQueryFile { .. }
            | Message::SetQueryConnection { .. }
            | Message::RekeyQueryConnections { .. }) => {
                let project_path = message
                    .project_id()
                    .map(|project_id| self.kb_project_path(project_id))
                    .unwrap_or_default();
                let workspace = data_root.and_then(|root| self.db_workspace(root));
                self.db.handle(
                    crate::db::Ctx {
                        client,
                        asker: self.host.mailbox(To::Client(client)),
                        everyone: self.host.mailbox(To::Everyone),
                        project_path,
                        workspace,
                    },
                    message,
                );
            }

            // ── the store family ────────────────────────────────────
            // Object stores: every driver call blocks, so `Data` queues each request on its
            // connection's session and answers through the mailboxes handed over with it. A
            // transfer's file is in the folder the window shows, so `data_root` names it.
            message @ (Message::StoreDrivers { .. }
            | Message::StoreConnections { .. }
            | Message::SaveStoreConnection { .. }
            | Message::DeleteStoreConnection { .. }
            | Message::TestStoreConnection { .. }
            | Message::StoreRoots { .. }
            | Message::StoreList { .. }
            | Message::StoreStat { .. }
            | Message::StoreGet { .. }
            | Message::StorePut { .. }
            | Message::StoreDelete { .. }
            | Message::StoreCopy { .. }
            | Message::StoreMkdir { .. }
            | Message::StorePresign { .. }
            | Message::StoreCancel { .. }
            | Message::StoreRead { .. }) => {
                let project_path = data_root
                    .or_else(|| message.project_id())
                    .map(|root| self.kb_project_path(root))
                    .unwrap_or_default();
                self.data.handle(
                    crate::data::Ctx {
                        asker: self.host.mailbox(To::Client(client)),
                        everyone: self.host.mailbox(To::Everyone),
                        project_path,
                    },
                    message,
                );
            }

            // ── the plans agents name (`D267`) ───────────────────────
            // In memory, beside the SQL servers' writes: answered here, without a thread.
            Message::DbPlanPublish { project_id, plan } => {
                // the window checks the size first: a refusal here is only logged
                if let Err(e) = self.sql.plans.keep(project_id, *plan) {
                    tracing::warn!("a plan was not kept for agents: {e}");
                }
            }
            Message::DbPlanProposalDone {
                project_id,
                plan,
                proposal,
                applied,
            } => {
                let Some(settled) = self.sql.plans.settle(project_id, plan, proposal) else {
                    return;
                };
                self.host.mailbox(To::Everyone).send(Message::DbPlanAgent {
                    project_id,
                    state: Box::new(settled.state),
                    reveal: false,
                    node: None,
                });
                let p = &settled.proposal;
                // Apply only opens the SQL in a SQL tab: the user runs it there, or does not.
                // When it ran, the window explains again and reports the delta.
                let text = if applied {
                    format!(
                        "The user opened your {} proposal {} on plan {plan} in a SQL tab:\n{}\n\
                         Nothing has run yet. If the user runs it, Kubiq explains the statement \
                         again and sends you the change in a later message.",
                        p.kind.label(),
                        p.id,
                        p.sql
                    )
                } else {
                    format!(
                        "The user dismissed your {} proposal {} on plan {plan}. Nothing ran. Do \
                         not propose it again.",
                        p.kind.label(),
                        p.id
                    )
                };
                if let Some(agent) = settled.agent
                    && let Some((owner, _)) = self.conversation_owners.get(&agent).copied()
                {
                    self.answer_as_turn(owner, agent, text);
                }
            }

            // ── the execution family: the machine's execution models ──
            // A small TOML file under the config root, written inline like the other stores.
            Message::Exec(exec) => {
                let replies = crate::exec::service(&self.root.path).handle(exec);
                self.answer(client, replies);
            }

            // ── the space family (`D312`) ───────────────────────────
            Message::Spaces(request) => {
                let host = &self.host;
                self.spaces
                    .handle(client, request, || host.mailbox(To::Client(client)));
            }
            Message::SpacesEvent(_) => {
                tracing::warn!("a window sent a spaces event, which only the host may send");
            }

            // ── the extension family (`D265`) ───────────────────────
            // Opaque: the handler registered under its id reads it. None registered is a build
            // that does not have the edition the window speaks for: the window gets a refusal.
            // A handler that panics is caught here, so it cannot take the coordinator down, and
            // the window gets a refusal too. A refusal itself is never answered.
            Message::Ext(ext) if ext.refused.is_some() => {
                tracing::warn!("a window sent an extension refusal for {}", ext.ext);
            }
            Message::Ext(ext) => {
                let project_path = ext
                    .project_id
                    .map(|project_id| self.kb_project_path(project_id))
                    .unwrap_or_default();
                let ctx = self.ext_ctx(client, &ext.ext, project_path);
                let asker = ctx.asker.clone();
                match self.exts.get_mut(&ext.ext) {
                    Some(handler) => {
                        let refusal =
                            ext.refusal(format!("the handler for {} failed on this host", ext.ext));
                        let handled =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                handler.handle(ctx, ext)
                            }));
                        if handled.is_err() {
                            tracing::error!("the extension handler for {} panicked", refusal.ext);
                            asker.send(Message::Ext(refusal));
                        }
                    }
                    None => {
                        tracing::warn!("no extension handler is registered for {}", ext.ext);
                        let reason = format!("this host has no handler for {}", ext.ext);
                        asker.send(Message::Ext(ext.refusal(reason)));
                    }
                }
            }

            // Response-direction variants are never received here. Dropping one silently would
            // hide a wiring mistake, so it is named.
            other => {
                tracing::warn!("the coordinator was sent a message only it may send: {other:?}")
            }
        }
    }

    /// Register a conversation the window asked for, without starting its harness.
    ///
    /// P3's ordering: a model reaches a harness only as a launch flag (see
    /// `_docs/inbox/completed/agent-setup.md`), so it must be chosen before the harness exists. What used to
    /// be one eager step is now two — this settles the folder, mints the `WorkAgent` and answers
    /// `ConversationStarted` at once, so the window can draw a loader; [`Self::launch_pending`]
    /// is what actually spawns the harness, on the first prompt.
    // One argument per field of `Message::StartConversation` plus `client`: the mirror is the
    // point, and the same shape the rest of this file uses for every family's request.
    #[allow(clippy::too_many_arguments)]
    fn start_conversation(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        project_id: ProjectId,
        session_id: SessionId,
        rel_path: Option<String>,
        agent_type: String,
        account: Option<String>,
        definition: Option<String>,
        model: Option<String>,
        thinking: Option<String>,
        mode: Option<String>,
        mcps: Vec<String>,
        skills: Vec<String>,
        spawned_by: Option<AgentId>,
        extra_rw: Vec<String>,
        policies: Vec<String>,
        remote: Option<String>,
        system_prompt: Option<kubiq_proto::messages::SystemPromptPick>,
        exact: bool,
    ) {
        // A drone-served project's folder is on the far machine, so there is no local folder to
        // resolve — the harness still runs here, bound to the drone (`R7`), or not at all.
        let drone_served = self
            .projects
            .record(project_id)
            .is_some_and(|record| record.runs_on.is_some());
        let local_cwd = if drone_served {
            None
        } else {
            let Some(cwd) = self.resolve_cwd(client, project_id, rel_path.as_deref()) else {
                return;
            };
            Some(cwd)
        };
        // An agent bound to a remote runs in a scratch folder of its own under the project, not in
        // `rel_path` — the folder is deliberately not the target system — and is handed the
        // `kubiq-remote` server whose calls name the remote (`D226`). A drone-served project has no
        // folder here, so its scratch folder sits under the project's data directory instead.
        let mut mcps = mcps;
        let (cwd, remote) = match remote.filter(|id| !id.trim().is_empty()) {
            None => match local_cwd {
                Some(cwd) => (cwd, None),
                None => {
                    self.refuse_conversation(
                        client,
                        agent_id,
                        "this project's folder is on a remote machine: an agent here has to be \
                         bound to the remote that serves it"
                            .to_string(),
                    );
                    return;
                }
            },
            Some(id) => {
                let label = self
                    .settings
                    .host()
                    .remote_hosts
                    .into_iter()
                    .find(|saved| saved.id == id)
                    .map(|saved| saved.name)
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| id.clone());
                let workdir = match &local_cwd {
                    None => crate::mcp::remote::drone_workdir(
                        &self.projects.remote_scratch(project_id),
                        &label,
                    ),
                    Some(cwd) => {
                        let root = self
                            .projects
                            .record(project_id)
                            .map(|record| PathBuf::from(&record.path))
                            .unwrap_or_else(|| cwd.clone());
                        crate::mcp::remote::workdir(&root, &label)
                    }
                };
                if let Err(error) = std::fs::create_dir_all(&workdir) {
                    self.refuse_conversation(
                        client,
                        agent_id,
                        format!("{}: {error}", workdir.display()),
                    );
                    return;
                }
                if !mcps
                    .iter()
                    .any(|name| name == crate::mcp::catalogue::KUBIQ_REMOTE)
                {
                    mcps.push(crate::mcp::catalogue::KUBIQ_REMOTE.to_string());
                }
                (workdir, Some(RemoteBinding { id, label }))
            }
        };
        // A root with a remove queued is about to lose its folder (see `Self::removing`).
        let root = self
            .projects
            .root_holding(self.projects.project_of(project_id), &cwd);
        if self.removing.contains(&root) {
            self.refuse_conversation(
                client,
                agent_id,
                "this workspace is being removed".to_string(),
            );
            return;
        }

        if !self.agents.is_agent_type(&agent_type) {
            // A shell is a pane, not a conversation: there is nothing on the other end of a pipe
            // to have a conversation with.
            self.refuse_conversation(
                client,
                agent_id,
                format!("'{agent_type}' is not an agent type"),
            );
            return;
        }
        // A harness the library has no structured bridge for can be *run* — in a pane, where it
        // draws its own screen — but it cannot be conversed with, because nothing turns its
        // output into a transcript. `AgentTypeInfo::chat` keeps it out of every start menu, so
        // reaching here means a stale menu or another client; refusing names the reason rather
        // than leaving a conversation that silently never speaks.
        if !self.agents.converses(&agent_type) {
            self.refuse_conversation(
                client,
                agent_id,
                format!(
                    "'{agent_type}' has no structured bridge, so it cannot hold a conversation — \
                     run it in a terminal pane instead"
                ),
            );
            return;
        }

        let held_row = conversation_record::load(&self.sessions(), agent_id);
        let label = self
            .agents
            .types()
            .into_iter()
            .find(|offered| offered.id == agent_type)
            .map(|offered| offered.label)
            .unwrap_or_else(|| agent_type.clone());

        let base = self
            .agents
            .command_of(&agent_type)
            .unwrap_or_else(|| agent_type.clone());
        // A conversation in a linked workspace belongs to its project's work (D250): the projection,
        // the owner table and the recipe key on the owner, and only the folder is the workspace's.
        let owner = self.projects.project_of(project_id);
        let name = unique_name(&base, &self.taken_names(owner));
        let (session_name, branch, worktree) = self.workspace_facts(project_id);

        let agent = WorkAgent {
            id: agent_id,
            session: session_id,
            task: None,
            // The agent that asked for this one. A conversation that comes back has it on disk.
            parent: spawned_by.or(self.crew.member(agent_id).parent),
            name,
            // Nothing has named it yet; a revive restores the row's title right after this.
            title: None,
            definition: definition.clone(),
            summary: None,
            activity: Activity::Thinking,
            branch: branch.clone(),
            tokens: 0.0,
            harness: label,
            // No run has happened yet to say which identity actually answered, so this reports
            // what was *asked* for rather than what compose_run resolves — a known, accepted gap
            // while there is no definition UI to make the two differ; see the doc's Traps.
            account: account.clone().unwrap_or_default(),
            // Empty until the harness says which model answered — it is the only thing that
            // knows, and guessing would put a wrong name under a real conversation.
            model: String::new(),
            context_pct: 0,
            // A fresh agent has no row, so both read false; a revive's row says what the user set
            // before the restart, and a revived conversation that came back unmarked would be
            // dropped from the window's remembered tabs the next time it wrote them down.
            persistent: held_row.as_ref().is_some_and(|row| row.persistent),
            accept_all: held_row.as_ref().is_some_and(|row| row.accept_all),
            restorable: self.loads_sessions(&agent_type),
            debug_dump: None,
            // Known already, and without composing anything: a run's directory is named after the
            // agent's own id, which was minted before this message was sent. The configuration
            // directory is the library's answer and there is no run yet to ask — `launch_pending`
            // reports it once one has been composed.
            run_dir: Some(self.agents.agent_dir(agent_id).display().to_string()),
            config_dir: None,
            control: Default::default(),
            thread: Vec::new(),
        };
        // The window's own session, named after the project it is open on: the work's sessions are
        // invented and this one is not, so nothing else in the list would account for this agent.
        // D252: the workspace it runs in, named truthfully — the project's name on the main one.
        let session = WorkSession {
            id: session_id,
            name: session_name,
            branch,
            worktree,
        };
        self.work
            .lock()
            .add_live_agent(owner, agent.clone(), session.clone());
        self.conversation_owners.insert(agent_id, (client, owner));

        // Whether this harness can be conversed with is a fact of the harness, not of a running
        // process, so it is known without a bridge — the library answers it.
        //
        // **It is not the same question as "does one process take a second turn".** A one-shot
        // harness accepts every turn it is given; what ends with its answer is the *process*, and
        // the coordinator relaunches it (see `finish_one_shot_turn`). Saying `false` here for one
        // of those is what drew it as `Lifecycle::Ended` before it had spoken at all (`G95`).
        let accepts_input = self.agents.converses(&agent_type);
        // `account` is inert in `discover_models` today, but it is already the cache key's
        // identity leg — captured before `account` moves into the pending record below.
        let account_key = account.clone().unwrap_or_default();
        // A definition's model and mode are seeded into the picks rather than left to `resolve`:
        // `launch_picks` fills `flags.model` from the catalogue's default when `chosen_model`
        // is empty, and a flag outranks the definition — so a definition left unseeded would be
        // shown wrong by the picker *and* launched over. One read, both problems.
        let record = definition.as_deref().and_then(|name| {
            self.agents
                .definitions()
                .unwrap_or_default()
                .into_iter()
                .find(|record| record.id == name)
        });
        // A definition run on another harness than the one it names lends no model, level or mode:
        // those ids are the pinned harness's words, and the library's `resolve` drops its account
        // for the same reason.
        //
        // A setup that the user edited takes none of them either: there, "none" is an answer.
        let record = record.filter(|record| !exact && record.agent_type == agent_type);
        // An explicit pick outranks the definition's, the way a pick always does: a flag was the
        // user overriding what the definition set, and the definition's own record is only the
        // fallback when there was no pick.
        let chosen_model = model
            .filter(|value| !value.is_empty())
            .or_else(|| record.as_ref().and_then(|record| record.model.clone()));
        let chosen_thinking = thinking
            .filter(|value| !value.is_empty())
            .or_else(|| record.as_ref().and_then(|record| record.thinking.clone()));
        let chosen_mode = mode
            .filter(|value| !value.is_empty())
            .or_else(|| record.and_then(|record| record.mode.clone()));
        let seeded_model = chosen_model.clone();
        let seeded_mode = chosen_mode.clone().unwrap_or_default();
        let seeded_thinking = chosen_thinking.clone().unwrap_or_default();
        self.pending_conversations.insert(
            agent_id,
            PendingConversation {
                project_id: owner,
                agent_type: agent_type.clone(),
                account,
                definition,
                // `start_space_agent` and a revive set it.
                bare: false,
                cwd,
                chosen_model,
                chosen_thinking,
                chosen_mode,
                catalogue: Vec::new(),
                // The discovery thread below always sends the first message this agent_id will
                // ever see, and always as seq 1 — nothing else can race ahead of it.
                next_seq: 1,
                // Nobody has said anything yet, so there is nothing to name it after.
                opening_prompt: None,
                named: false,
                harness_title: None,
                // Nothing has run, so there is no harness session to continue.
                resume: None,
                fork: false,
                // A revive sets it once this start has registered the recipe.
                redraw: false,
                mcps,
                skills,
                extra_rw,
                policies,
                exact,
                remote,
                system_prompt,
                opening: None,
            },
        );
        self.remember_conversation(agent_id);
        let mut agent = agent;
        agent.control = self.control_of(agent_id);
        if let Some(held) = self.work.lock().live_agent_mut(owner, agent_id) {
            held.control = agent.control.clone();
        }

        let mailbox = self.host.mailbox(To::Client(client));
        mailbox.send(Message::ConversationStarted {
            project_id,
            agent: Box::new(agent),
            session,
            accepts_input,
        });

        // Discover this harness's models (+ reasoning levels) instead of starting it — a one-off
        // thread because probing blocks (it shells out), and the coordinator must keep answering
        // every other window while it runs. `Arc` clone: the thread cannot borrow `&self`.
        let discovery_mailbox = mailbox;
        let cache = self.catalogue.clone();
        let commands = self.agents.commands().clone();
        thread::Builder::new()
            .name(format!("discover-models-{agent_id}"))
            .spawn(move || {
                let models = probe_catalogue(&agent_type, &account_key, &commands, &cache)
                    .unwrap_or_else(|error| {
                        // `error:#` is anyhow's full chain — the spawn's own `with_context` names
                        // the binary and asks "is it on PATH?" — plus the resolved `PATH` itself,
                        // so a discovery failure reads as a cause (this binary, this PATH) rather
                        // than the "Default"-only symptom it degrades to below.
                        tracing::warn!(
                            agent = %agent_id,
                            harness = %agent_type,
                            path = %std::env::var("PATH").unwrap_or_default(),
                            "model discovery failed: {error:#}"
                        );
                        Vec::new()
                    });
                let (last_model, last_thinking) = cache.last_used(&agent_type).unwrap_or_default();
                let chosen_model = advertised_model(
                    &models,
                    seeded_model.as_deref().filter(|model| !model.is_empty()),
                    &last_model,
                );
                // A seeded thinking pick (from an explicit `StartConversation` field or the
                // definition record) outranks the remembered last-used level, the same way
                // `chosen_model` outranks `last_model` above.
                let thinking_for_options = if seeded_thinking.is_empty() {
                    &last_thinking
                } else {
                    &seeded_thinking
                };
                let options = build_config_options(
                    &agent_type,
                    &models,
                    &chosen_model,
                    thinking_for_options,
                    &seeded_mode,
                );
                discovery_mailbox.send(Message::ConversationUpdate {
                    agent_id,
                    seq: 1,
                    update: Box::new(ConvUpdate::ConfigOptions(options)),
                    raw: None,
                });
            })
            .ok();
    }

    /// Launch the harness a pending or unloaded agent is still waiting on — the shared core of a
    /// first [`Message::PromptAgent`] (`launch_pending`, below, forwards the prompt afterwards)
    /// and [`Message::ResumeConversation`] (which forwards nothing). `pending` is a clone of the
    /// launch recipe: the row in [`Self::pending_conversations`] itself is left in place, kept for
    /// the next relaunch, and is only ever removed by [`Self::end_conversation`]; a launch
    /// failure leaves it.
    ///
    /// Returns whether the launch succeeded. A failure retracts nothing: the `WorkAgent`, its
    /// owner, the recipe and the MCP row all stay, so the agent shows as failed and a Resume or a
    /// prompt retries it, while Close ends it the ordinary way (`end_conversation`).
    ///
    /// `first_prompt` is set only for a one-shot harness, whose turn *is* its argv: there is no
    /// pipe to write a prompt into afterwards. A multi-turn harness passes `None` and is prompted
    /// over its bridge once it is running, which is what keeps its launch byte-identical to what
    /// it was.
    /// The workspace a root id names, as a session shows it (D252): its name (the project's for the
    /// main workspace), the branch checked out there now, and whether it is a linked worktree.
    /// Reading `HEAD` opens the repository and walks nothing.
    fn workspace_facts(&self, root: ProjectId) -> (String, String, bool) {
        let Some(record) = self.projects.record(root) else {
            return ("session".to_string(), String::new(), false);
        };
        let linked = self
            .projects
            .owner_record(root)
            .and_then(|owner| owner.workspace(root));
        let name = linked
            .map(|ws| ws.name.clone())
            .unwrap_or_else(|| record.name.clone());
        let branch = match record.runs_on {
            Some(_) => None,
            None => git::worktree::head_branch(std::path::Path::new(&record.path)),
        }
        .or_else(|| linked.and_then(|ws| ws.branch.clone()))
        .unwrap_or_default();
        (name, branch, linked.is_some())
    }

    /// A project's [`crate::mcp::ProjectFacts`], as both [`Self::launch`] and
    /// [`Self::spawn_workspace`] register them for an agent's MCP row — one reading of the
    /// record is what keeps the two from drifting apart. `Default::default()` for a project
    /// that has gone missing between the spawn and the register, same as either caller lived
    /// with before this was shared.
    ///
    /// `root` is the folder's id: the project's, or a linked workspace's. The facts name the
    /// owner, and the workspace fields name the root (D252).
    fn project_facts(&self, root: ProjectId) -> crate::mcp::ProjectFacts {
        let (workspace, branch, linked) = self.workspace_facts(root);
        let record_of_root = self
            .projects
            .owner_record(root)
            .and_then(|owner| owner.workspace(root));
        self.projects
            .owner_record(root)
            .map(|record| crate::mcp::ProjectFacts {
                id: record.id.to_string(),
                name: record.name.clone(),
                // A drone-served project's path is the far machine's: a local server reading it
                // here would land on whatever folder of the same name this machine has. Its
                // agents' scratch root stands in — Kubiq's own data, never the user's (`R7`).
                path: match record.runs_on {
                    Some(_) => self
                        .projects
                        .remote_scratch(record.id)
                        .to_string_lossy()
                        .into_owned(),
                    None => record.path.clone(),
                },
                colour: record.colour,
                workspace,
                branch,
                base: record_of_root.and_then(|ws| ws.base.clone()),
                main: !linked,
                bound_to: record_of_root
                    .and_then(|ws| ws.binding)
                    .map(|binding| match binding {
                        kubiq_proto::workspace::WorkspaceBinding::Mission(task)
                        | kubiq_proto::workspace::WorkspaceBinding::Task(task) => task.to_string(),
                    }),
            })
            .unwrap_or_default()
    }

    fn launch(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        pending: PendingConversation,
        first_prompt: Option<String>,
    ) -> bool {
        let (last_model, last_thinking) = self
            .catalogue
            .last_used(&pending.agent_type)
            .unwrap_or_default();
        let (model, thinking) = launch_picks(
            pending.chosen_model.as_deref(),
            pending.chosen_thinking.as_deref(),
            &pending.catalogue,
            &last_model,
            &last_thinking,
        );
        let mode = pending.chosen_mode.filter(|v| !v.is_empty());

        // Tell the MCP listener who this agent is, *before* the harness exists to ask: the run
        // composed below spawns the process, and the first thing a harness does with an injected
        // server is call it. A row here for a launch that then fails stays, like everything else, for a
        // retry or for the close that retires it.
        let (name, harness) = self
            .work
            .lock()
            .live_agent_mut(pending.project_id, agent_id)
            .map(|agent| (agent.title_or_handle().to_string(), agent.harness.clone()))
            .unwrap_or_else(|| (pending.agent_type.clone(), pending.agent_type.clone()));
        let root = self.projects.root_holding(pending.project_id, &pending.cwd);
        let project = self.project_facts(root);
        // Which mission this run is in, settled before the harness exists to ask — the mission
        // server resolves it from the URL identity alone and there is no later moment to fill it
        // for the first call.
        let mission = self.settle_mission(pending.project_id, agent_id);
        let local_agents = self.local_agents(pending.project_id);
        self.set_budget(agent_id, pending.project_id, pending.definition.as_deref());
        let reach = self.run_reach(
            agent_id,
            pending.project_id,
            pending.definition.as_deref(),
        );
        let may_create_workspace = pending.definition.as_deref().is_some_and(|id| {
            self.agents
                .definition_may_create_workspace(id, Some(pending.project_id))
        });
        self.agents.mcp_agents().register(crate::mcp::AgentFacts {
            key: agent_id.to_string(),
            name,
            harness,
            account: pending.account.clone(),
            model: model.clone(),
            mode: mode.clone(),
            cwd: pending.cwd.display().to_string(),
            // The harness's own session id, and only when this launch is a resume into one — a
            // fresh run mints its id inside the harness and never says it here.
            session: pending.resume.clone(),
            project,
            mission,
            remote: pending.remote.as_ref().map(|binding| binding.id.clone()),
            may_create_workspace,
            reach,
            visits: false,
            space_user: None,
        });

        let mcps = self.family_mcps(agent_id, &pending.mcps);
        let digest = self.digests.entry(agent_id).or_default().clone();
        // A one-shot harness takes its prompt as an argument, so its turn starts with the process.
        if first_prompt.is_some() {
            digest.lock().prompted();
        }
        let (composed, bridge) = match self.agents.converse(
            agent_id,
            &pending.agent_type,
            &pending.cwd,
            ConverseOptions {
                account: pending.account.clone(),
                model: model.clone(),
                thinking: thinking.clone(),
                mode,
                definition: pending.definition.clone(),
                bare: pending.bare,
                // Which definitions this run can even see: the project's own, over the global
                // ones. A conversation always belongs to a project, so this is never absent.
                project: Some(pending.project_id),
                // A definition's project-relative grant means this checkout's folder (D252).
                project_root: self.project_root(root),
                local_agents,
                prompt: first_prompt,
                resume: pending.resume.clone(),
                fork: pending.fork,
                mcps,
                skills: pending.skills.clone(),
                extra_rw: pending.extra_rw.clone(),
                policies: pending.policies.clone(),
                exact: pending.exact,
                instructions: pending
                    .remote
                    .as_ref()
                    .map(|binding| crate::mcp::remote::instructions(&binding.label)),
                system_prompt: pending.system_prompt.as_ref().map(library_prompt),
                only: None,
            },
        ) {
            Ok(started) => started,
            Err(error) => {
                tracing::error!(
                    agent = %agent_id,
                    harness = %pending.agent_type,
                    "starting failed: {error:#}"
                );
                // **Put back, never forgotten** — `reap_conversations`' rule (`T-296`) applied one
                // step earlier (`T-327`). The window already holds this conversation, so dropping
                // the owner and the pending row here left Close, Resume and the next prompt all
                // hitting `drives` and vanishing: an errored agent nothing could unload or retry.
                // Kept pending, a Resume or a prompt retries the launch (with the harness's own
                // session id when there is one), and Close ends it the ordinary way. The MCP row
                // registered above stays too: a retry's `register` replaces it, and
                // `retire_agent`/`park_agent` forget it on close. The run directory stays as well,
                // because a resume's session store lives in it.
                digest.lock().stopped(Some(format!("{error:#}")));
                self.close_asks(agent_id, AskClosed::Gone);
                self.report_refused_by_trust(client, &error);
                self.refuse_conversation(client, agent_id, format!("{error:#}"));
                return false;
            }
        };
        tracing::info!(
            agent = %agent_id,
            harness = %pending.agent_type,
            dir = %composed.dir.display(),
            "conversation started"
        );
        // A continued session is already named, so `remember_sessions` sees no new id and writes
        // nothing. The library's record learns the token here instead, now the run has written it,
        // so a revive after a restart resumes the same session.
        if let Some(id) = pending.resume.as_deref().filter(|_| !pending.fork) {
            self.agents.remember_session(agent_id, id);
        }
        // A stale reference in the definition this run resolved does not stop it launching (see
        // `Composed::problems`) — it still has to reach the person who set the definition up, as a
        // dismissable entry in the bell rather than nothing at all.
        self.report_run_problems(client, &pending.agent_type, &composed.problems);
        if !composed.untrusted.is_empty() {
            self.send_untrusted(client, pending.project_id);
        }

        // The one directory the library actually provisioned this run's configuration into, said
        // back to the window now that there is a run to say it about. Kubiq pins that directory to
        // the run's own (`Agents::compose_run`), so the two paths agree today — they are reported
        // separately because it is the library that decides the second one, and a day when it
        // decides differently must not be a day the window starts opening the wrong folder.
        let config_dir = composed.dir.display().to_string();
        self.publish_conversation_flags(agent_id, |agent| {
            agent.config_dir = Some(config_dir);
        });

        // An ACP agent states what it can do in the `initialize` it has just answered, and there
        // is no second way to ask: no probe, no flag, nothing to shell out to. So the handshake is
        // the discovery, and this is the one place it is recorded — keyed on the harness, because
        // every session behind the same harness hears the same answer. Both surfaces that show it
        // read the record rather than a live bridge, which is what lets them show it with nothing
        // running. `None` for every harness on a wire of its own.
        if let Some(capabilities) = bridge.acp_capabilities() {
            self.catalogue.set_acp_capabilities(
                &pending.agent_type,
                now_ms(),
                crate::agent::acp_capabilities(capabilities),
            );
            // The first handshake on a harness is what says whether it can load a session back,
            // so the row and the live record learn it now: a crash from here on is restorable.
            let restorable = self.loads_sessions(&pending.agent_type);
            self.remember_conversation(agent_id);
            self.publish_conversation_flags(agent_id, |agent| agent.restorable = restorable);
        }

        // What actually reached the harness, not what the picker merely showed — a pick the user
        // opened and then abandoned never got here, so it never overwrites what launched.
        self.catalogue.set_last_used(
            &pending.agent_type,
            model.as_deref().unwrap_or(""),
            thinking.as_deref().unwrap_or(""),
        );

        let mailbox = self.host.mailbox(To::Client(client));
        // The launch's own dimensions, resolved once: the pump stamps them on every spend it
        // sees. Without a meter the pump simply records nothing.
        let usage = self.usage.clone().map(|meter| UsageMeter {
            meter,
            project: pending.project_id.to_string(),
            harness: pending.agent_type.clone(),
            account: pending.account.clone().unwrap_or_default(),
        });
        // Where a reading this harness pushes mid-turn is filed: under the run's account, or
        // under the empty id for the default identity (the user's own home) — a first-class key.
        let quota = Some(crate::conversation::QuotaVoice {
            voice: self.host.voice(),
            harness: pending.agent_type.clone(),
            account: pending.account.clone().unwrap_or_default(),
        });
        // A one-shot harness's process exits at the end of every turn, so its pump must not
        // announce that as the conversation ending — `finish_one_shot_turn` decides what it
        // means, and says `ConversationUnloaded` instead.
        let quiet = !self.agents.multi_turn(&pending.agent_type);
        // Kubiq's own two overrides, out of the durable row: they are properties of the
        // conversation and not of any one process, so a launch reads them rather than being told
        // them. A conversation with no row yet has neither.
        let held = conversation_record::load(&self.sessions(), agent_id);
        let flags = ConvFlags::new(
            agent_id,
            held.as_ref().is_some_and(|row| row.accept_all),
            held.as_ref().is_some_and(|row| row.debug_dump),
        );
        if let Some(ear) = self.spaces.ear(agent_id) {
            flags.listen(ear);
        }
        // The capture the launch just opened, so the window can say where it is. Nothing else
        // reports it: the flag was set while the conversation had no process to open a file.
        let dump_path = flags.dump_path();
        // A resume replays the history (an ACP `session/load`, Claude Code's transcript), and only
        // a revived window is missing it: one that unloaded and resumed in this run still holds
        // every block, and drawing them again would show the conversation twice. Once drawn, it is
        // held, so the flag is spent here.
        let bridge = if pending.redraw {
            bridge
        } else {
            crate::conversation::without_history(bridge)
        };
        if let Some(row) = self.pending_conversations.get_mut(&agent_id) {
            row.redraw = false;
        }
        let conversation = Conversation::start(
            agent_id,
            bridge,
            mailbox,
            pending.next_seq,
            usage,
            quota,
            quiet,
            flags,
            // Where a dialog this agent registers mid-turn is raised from: the pump sees the turn
            // end, and the coordinator is what addresses the question it says (`D175`).
            Some(crate::conversation::AskFire {
                armed: self.armed.clone(),
                voice: self.host.voice(),
            }),
            Some(
                crate::figures::placing::Cards::from(self.figures.feed(agent_id))
                    .and(self.canvases.feed(agent_id)),
            ),
            digest,
        );
        self.conversations.insert(agent_id, conversation);
        if dump_path.is_some() {
            self.publish_conversation_flags(agent_id, |agent| agent.debug_dump = dump_path);
        }
        self.agents_this_run += 1;
        true
    }

    /// Start an illustrator for each brief that has a place, and stop the ones that run too long.
    fn start_illustrators(&mut self) {
        // Mostly there is no brief, and then this takes no lock.
        if !self.figures.illustrating() {
            return;
        }
        self.figures.stop_overdue(Instant::now());
        while let Some(assigned) = self.figures.next_brief() {
            let key = assigned.key;
            if let Err(error) = self.start_illustrator(assigned) {
                tracing::warn!(illustrator = %key, "an illustrator did not start: {error:#}");
                self.agents.retiring_illustrator(key)();
                self.figures.abandon(
                    &key.to_string(),
                    format!("The illustrator did not start: {error:#}"),
                );
            }
        }
    }

    /// Start one illustrator, as the conversation that asked is set up (proposal, §6).
    fn start_illustrator(
        &mut self,
        assigned: crate::figures::illustrator::Assigned,
    ) -> anyhow::Result<()> {
        let crate::figures::illustrator::Assigned { key, asker, stored } = assigned;
        let detail = stored
            .commission
            .as_ref()
            .map(|it| it.detail)
            .unwrap_or_default();
        let launched = self.launch_background(
            asker,
            key,
            detail,
            crate::mcp::catalogue::KUBIQ_FIGURE,
            None,
        )?;
        self.figures
            .illustrate(crate::figures::illustrator::Illustrator {
                key,
                bridge: launched.bridge,
                stored,
                root: launched.folder,
                usage: launched.usage,
                clean: Box::new(self.agents.retiring_illustrator(key)),
            });
        Ok(())
    }

    /// Start the canvas agents that wait for a process, and stop the turns that take too long.
    fn start_canvas_agents(&mut self) {
        if !self.canvases.working() {
            return;
        }
        self.canvases.stop_overdue(Instant::now());
        while let Some(crate::canvas::runs::Start { at, key, resume }) = self.canvases.next_start()
        {
            let launched = self.launch_background(
                at.agent,
                key,
                crate::figures::store::Detail::Rich,
                crate::mcp::catalogue::KUBIQ_CANVAS_PAGE,
                resume,
            );
            let clean = Box::new(self.agents.retiring_illustrator(key));
            match launched {
                Ok(launched) => self.canvases.run(crate::canvas::runs::Started {
                    at,
                    bridge: launched.bridge,
                    usage: launched.usage,
                    clean,
                }),
                Err(error) => {
                    tracing::warn!(canvas = %at.id, "a canvas agent did not start: {error:#}");
                    clean();
                    self.canvases
                        .not_started(&at, format!("The canvas agent did not start: {error:#}"));
                }
            }
        }
    }

    /// Launch a background agent whose only server is `only`, as the conversation that asked is set
    /// up. `resume` is a session that the same key had before.
    fn launch_background(
        &self,
        asker: AgentId,
        key: AgentId,
        detail: crate::figures::store::Detail,
        only: &'static str,
        resume: Option<String>,
    ) -> anyhow::Result<Launched> {
        let pending = self
            .pending_conversations
            .get(&asker)
            .ok_or_else(|| anyhow::anyhow!("the conversation is closed"))?;
        let picks = self.illustrator_picks(asker, pending, detail);
        let project_id = pending.project_id;
        let root = self.projects.root_holding(project_id, &pending.cwd);
        self.agents.can_illustrate(&picks.agent_type)?;
        let cwd = self.agents.illustrator_cwd()?;
        let project = self.project_facts(root);
        let folder = PathBuf::from(&project.path);
        // Before the harness exists to ask, as `launch` does it.
        self.agents.mcp_agents().register(crate::mcp::AgentFacts {
            key: key.to_string(),
            name: crate::figures::illustrator::ILLUSTRATOR.to_string(),
            harness: picks.agent_type.clone(),
            account: picks.account.clone(),
            model: picks.model.clone(),
            cwd: cwd.display().to_string(),
            project,
            ..Default::default()
        });
        let (_, bridge) = self.agents.converse(
            key,
            &picks.agent_type,
            &cwd,
            ConverseOptions {
                account: picks.account.clone(),
                model: picks.model,
                thinking: picks.thinking,
                definition: picks.definition,
                project: Some(project_id),
                project_root: self.project_root(root),
                local_agents: self.local_agents(project_id),
                resume,
                only: Some(only),
                ..Default::default()
            },
        )?;
        let usage = self.usage.clone().map(|meter| UsageMeter {
            meter,
            project: project_id.to_string(),
            harness: picks.agent_type,
            account: picks.account.unwrap_or_default(),
        });
        Ok(Launched {
            bridge,
            folder,
            usage,
        })
    }

    /// Where a request of a canvas can write.
    fn canvas_desk(&self, agent_id: AgentId) -> crate::canvas::Desk {
        let owner = self.conversation_owners.get(&agent_id).map(|(_, it)| *it);
        let pending = self.pending_conversations.get(&agent_id);
        let root = pending
            .map(|it| self.projects.root_holding(it.project_id, &it.cwd))
            .or(owner);
        let folder = match root {
            _ if pending.is_some_and(|it| it.remote.is_some()) => {
                Err("The agent works on a remote host, so there is no project folder here.".into())
            }
            Some(root) => self
                .share_root(root)
                .map_err(|_| "This project has no folder on this computer.".to_string()),
            None => Err("This conversation has no project.".to_string()),
        };
        crate::canvas::Desk {
            facts: crate::mcp::AgentFacts {
                key: agent_id.to_string(),
                project: root.map(|it| self.project_facts(it)).unwrap_or_default(),
                ..Default::default()
            },
            folder,
            packs: self.web_assets.clone(),
        }
    }

    /// Put a card at the end of a transcript, in the sequence of its stream.
    fn place_card(&mut self, agent_id: AgentId, update: ConvUpdate) {
        if let Some(conversation) = self.conversations.get(&agent_id) {
            conversation.say(update);
            return;
        }
        // Nothing runs, so the next number is the coordinator's.
        let Some((owner, _)) = self.conversation_owners.get(&agent_id).copied() else {
            return;
        };
        let Some(pending) = self.pending_conversations.get_mut(&agent_id) else {
            return;
        };
        pending.next_seq += 1;
        let seq = pending.next_seq;
        self.host.send(
            To::Client(owner),
            Message::ConversationUpdate {
                agent_id,
                seq,
                update: Box::new(update),
                raw: None,
            },
        );
        self.remember_conversation(agent_id);
    }

    /// Who draws a brief of this conversation. The account is always the conversation's own. The
    /// harness and the model are too, unless a definition named `illustrator` states others. A
    /// `simple` brief takes the fast model of that definition, or else of the conversation's.
    fn illustrator_picks(
        &self,
        asker: AgentId,
        pending: &PendingConversation,
        detail: crate::figures::store::Detail,
    ) -> IllustratorPicks {
        use crate::figures::illustrator::ILLUSTRATOR;
        let project = Some(pending.project_id);
        let filled = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
        let theirs = self
            .agents
            .definition_record(pending.definition.as_deref().unwrap_or("default"), project)
            // A definition for another harness lends a launch nothing, and none here either.
            .filter(|it| {
                let pinned = it.harness.as_deref();
                pinned.is_none_or(|id| self.agents.same_harness(id, &pending.agent_type))
            })
            .unwrap_or_default();
        let own = self
            .agents
            .definition_record(ILLUSTRATOR, project)
            .filter(|own| own.harness.is_some());
        let agent_type = own
            .as_ref()
            .and_then(|own| own.harness.clone())
            .unwrap_or_else(|| pending.agent_type.clone());
        // A model id means nothing to another harness.
        let same = self.agents.same_harness(&agent_type, &pending.agent_type);
        // What the conversation launched with, where nothing was picked since.
        let launched = self.agents.mcp_agents().facts(&asker.to_string());
        let model = own
            .as_ref()
            .and_then(|own| filled(&own.defaults.model))
            .or_else(|| {
                filled(&pending.chosen_model)
                    .or_else(|| filled(&launched?.model))
                    .or_else(|| filled(&theirs.defaults.model))
                    .filter(|_| same)
            });
        let thinking = own
            .as_ref()
            .and_then(|own| filled(&own.defaults.thinking))
            .or_else(|| {
                filled(&pending.chosen_thinking)
                    .or_else(|| filled(&theirs.defaults.thinking))
                    // A level belongs to its model.
                    .filter(|_| same && own.as_ref().is_none_or(|it| it.defaults.model.is_none()))
            });
        let fast = own
            .as_ref()
            .and_then(|own| filled(&own.fast_model))
            .or_else(|| filled(&theirs.fast_model).filter(|_| same))
            .filter(|_| detail == crate::figures::store::Detail::Simple);
        let (model, thinking) = match fast {
            Some(fast) => (Some(fast), None),
            None => (model, thinking),
        };
        IllustratorPicks {
            agent_type,
            account: filled(&pending.account).or_else(|| filled(&theirs.account)),
            model,
            thinking,
            definition: match own {
                Some(_) => Some(ILLUSTRATOR.to_string()),
                None => pending.definition.clone(),
            },
        }
    }

    /// Launch a pending agent now that its next prompt has arrived — the moment P3 draws the
    /// line between "asked for" and "running" — then forward that prompt. `ConversationStarted`
    /// already went out when this agent was registered as pending, and `accepts_input` cannot
    /// have changed since — it is the harness's own fact, not the process's.
    ///
    /// **The two harness kinds take their prompt through different doors.** A multi-turn harness
    /// is launched and then written to over its bridge. A one-shot harness has no such door — its
    /// bridge hands out no input sink, so `Conversation::prompt` would no-op into nothing — and
    /// takes the turn in its argv instead. This is also the path a one-shot harness's *second*
    /// turn arrives on, because `finish_one_shot_turn` put it back in `pending_conversations`
    /// with the id its last run resumes from.
    fn launch_pending(&mut self, client: ClientId, agent_id: AgentId, text: String) {
        if !self.drives(client, agent_id) {
            return;
        }
        let Some(pending) = self.pending_conversations.get(&agent_id).cloned() else {
            return;
        };
        let text = match &pending.opening {
            Some(opening) => format!("{text}\n\n{opening}"),
            None => text,
        };
        let one_shot = !self.agents.multi_turn(&pending.agent_type);
        let argv_prompt = one_shot.then(|| text.clone());
        if !self.launch(client, agent_id, pending, argv_prompt) {
            return;
        }
        if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
            pending.opening = None;
        }
        if !one_shot {
            self.drive(client, agent_id, |conversation| conversation.prompt(text));
        }
    }

    /// Start an unloaded (or never-launched) conversation's harness again, with no prompt to
    /// forward. Already live is left alone — resuming twice must not spawn a second pump.
    ///
    /// A one-shot harness has nothing to resume *into*: its process is a turn, and a turn with no
    /// prompt is a process that would answer nothing and exit. Its next prompt is what relaunches
    /// it, so this is deliberately a no-op there rather than a run nobody asked for.
    fn resume_conversation(&mut self, client: ClientId, agent_id: AgentId) {
        if self.conversations.contains_key(&agent_id) {
            return;
        }
        if !self.drives(client, agent_id) {
            return;
        }
        let Some(pending) = self.pending_conversations.get(&agent_id).cloned() else {
            return;
        };
        if !self.agents.multi_turn(&pending.agent_type) {
            tracing::debug!(
                agent = %agent_id,
                harness = %pending.agent_type,
                "a one-shot harness resumes with its next prompt, not on its own"
            );
            return;
        };
        self.launch(client, agent_id, pending, None);
    }

    /// The recipe's MCP servers without `kubiq-remote`: that one belongs to the remote binding,
    /// which adds it.
    fn own_mcps(pending: &PendingConversation) -> Vec<String> {
        pending
            .mcps
            .iter()
            .filter(|mcp| mcp.as_str() != crate::mcp::catalogue::KUBIQ_REMOTE)
            .cloned()
            .collect()
    }

    /// Why this conversation takes no update of its setup. The user consented to a space's agent in
    /// the dialog of the space, and `run_for_space` checked that setup (`D321`).
    fn setup_refusal(&self, agent_id: AgentId) -> Option<String> {
        self.spaces
            .ear(agent_id)
            .is_some()
            .then(|| "A space started this agent. Its settings cannot be changed here.".to_string())
    }

    /// Answer [`Message::AskConversationSetup`]: the recipe, with what the definition adds to it.
    fn send_conversation_setup(&mut self, client: ClientId, agent_id: AgentId) {
        if !self.drives(client, agent_id) {
            return;
        }
        // A session id that arrived since the last poll counts.
        self.remember_sessions();
        let Some(pending) = self.pending_conversations.get(&agent_id).cloned() else {
            return;
        };
        let union = |mut held: Vec<String>, picked: Vec<String>| {
            for name in picked {
                if !held.contains(&name) {
                    held.push(name);
                }
            }
            held
        };
        // A run that names no definition takes the servers and the skills of the one named
        // `default`, and nothing else of it (`Agents::converse`).
        let brings = match pending.definition.as_deref() {
            _ if pending.exact => Default::default(),
            None if pending.bare => Default::default(),
            id => {
                let root = self.projects.root_holding(pending.project_id, &pending.cwd);
                let mut brings = self.agents.definition_brings(
                    id.unwrap_or("default"),
                    pending.project_id,
                    self.project_root(root).as_deref(),
                    self.local_agents(pending.project_id).as_deref(),
                );
                if id.is_none() {
                    brings.extra_rw.clear();
                    brings.policies.clear();
                }
                brings
            }
        };
        let filled = |value: &Option<String>| value.clone().filter(|it| !it.is_empty());
        let setup = RunSetup {
            model: filled(&pending.chosen_model),
            thinking: filled(&pending.chosen_thinking),
            mode: filled(&pending.chosen_mode),
            mcps: union(brings.mcps, Self::own_mcps(&pending)),
            skills: union(brings.skills, pending.skills.clone()),
            grants: union(brings.extra_rw, pending.extra_rw.clone())
                .into_iter()
                .map(|path| kubiq_proto::settings::Grant { path, write: true })
                .collect(),
            policies: union(brings.policies, pending.policies.clone()),
        };
        let resumes = self.session_returns(&pending)
            || conversation_record::prompts(&self.sessions(), agent_id).is_empty();
        self.host.send(
            To::Client(client),
            Message::ConversationSetup {
                agent_id,
                project_id: pending.project_id,
                agent_type: pending.agent_type,
                account: pending.account,
                setup,
                running: self.conversations.contains_key(&agent_id),
                resumes,
                refused: self.setup_refusal(agent_id),
            },
        );
    }

    /// Replace what a conversation launches with, and restart it when it runs.
    ///
    /// An unload, a new recipe and a resume. The harness has no way to take a server, a folder or
    /// a policy while it runs, so the process goes. The recipe keeps the harness's own session id,
    /// so the next process continues the same session, and the window keeps its transcript. A
    /// one-shot harness has no process between turns: its next prompt launches with the new recipe.
    fn update_conversation_setup(&mut self, client: ClientId, agent_id: AgentId, setup: RunSetup) {
        if !self.drives(client, agent_id) {
            return;
        }
        if let Some(why) = self.setup_refusal(agent_id) {
            self.refuse_conversation(client, agent_id, why);
            return;
        }
        if !self.pending_conversations.contains_key(&agent_id) {
            return;
        }
        // Stopping the process loses a session id that no poll has read yet.
        self.remember_sessions();
        let running = self.conversations.contains_key(&agent_id);
        if running {
            self.stop_harness(client, agent_id);
        }
        let returns = self
            .pending_conversations
            .get(&agent_id)
            .is_some_and(|pending| self.session_returns(pending));
        let Some(pending) = self.pending_conversations.get_mut(&agent_id) else {
            return;
        };
        // A session id that the harness cannot load makes each launch fail.
        if running && !returns {
            pending.resume = None;
        }
        pending.chosen_model = setup.model;
        pending.chosen_thinking = setup.thinking;
        pending.chosen_mode = setup.mode;
        // A launch reads the last used level from it where the recipe names none, and here "none"
        // is an answer.
        pending.catalogue = Vec::new();
        pending.mcps = setup.mcps;
        if pending.remote.is_some() {
            pending
                .mcps
                .push(crate::mcp::catalogue::KUBIQ_REMOTE.to_string());
        }
        pending.skills = setup.skills;
        pending.extra_rw = rw_paths(setup.grants);
        pending.policies = setup.policies;
        pending.exact = true;

        // The pickers of the window show the old answers, and a native harness never states them.
        let models = probe_catalogue(
            &pending.agent_type,
            pending.account.as_deref().unwrap_or_default(),
            self.agents.commands(),
            &self.catalogue,
        )
        .unwrap_or_default();
        let (last_model, _) = self
            .catalogue
            .last_used(&pending.agent_type)
            .unwrap_or_default();
        let options = build_config_options(
            &pending.agent_type,
            &models,
            &advertised_model(&models, pending.chosen_model.as_deref(), &last_model),
            pending.chosen_thinking.as_deref().unwrap_or_default(),
            pending.chosen_mode.as_deref().unwrap_or_default(),
        );
        pending.next_seq += 1;
        let seq = pending.next_seq;
        self.host.send(
            To::Client(client),
            Message::ConversationUpdate {
                agent_id,
                seq,
                update: Box::new(ConvUpdate::ConfigOptions(options)),
                raw: None,
            },
        );
        self.remember_conversation(agent_id);
        self.track_conversation(agent_id);
        if running {
            self.resume_conversation(client, agent_id);
        }
        // The same session comes back knowing its subscriptions, so they stay. A run that did not
        // come back, or came back with no memory, has none.
        if !returns || !self.conversations.contains_key(&agent_id) {
            self.forget_doc_delivery(agent_id);
            self.end_space_events(agent_id);
        }
    }

    /// Mark a conversation as one to keep, or stop keeping it.
    ///
    /// The flag lives on the durable row and nowhere else, because what it decides happens after
    /// this process has gone: whether closing a window parks the run directory or deletes it, and
    /// whether the next boot's sweep passes it over. The live `WorkAgent` is updated too, but only
    /// so the glyph redraws — nothing reads persistence off it.
    ///
    /// **Refused for a harness with no relocating config lever.** That is grok, which writes its
    /// sessions to the real `~/.grok` whatever `HOME` says, so nothing Kubiq keeps would bring the
    /// conversation back — marking it would promise a resume that cannot happen. The refusal is a
    /// log line naming the reason rather than a silent no-op.
    fn set_conversation_persistent(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        persistent: bool,
    ) {
        if !self.drives(client, agent_id) {
            return;
        }
        let sessions = self.sessions();
        let Some(mut row) = conversation_record::load(&sessions, agent_id) else {
            tracing::warn!(agent = %agent_id, "no conversation row to mark as persistent");
            return;
        };
        if persistent && !self.agents.forkable(&row.agent_type) {
            tracing::warn!(
                agent = %agent_id,
                harness = %row.agent_type,
                "cannot be kept: it writes its sessions outside the run directory, so nothing \
                 Kubiq keeps would bring it back"
            );
            return;
        }
        row.persistent = persistent;
        conversation_record::save(&sessions, agent_id, &row);

        let Some((_, project_id)) = self.conversation_owners.get(&agent_id).copied() else {
            return;
        };
        let changed = self
            .work
            .lock()
            .live_agent_mut(project_id, agent_id)
            .map(|agent| {
                agent.persistent = persistent;
                Box::new(agent.clone())
            });
        if let Some(agent) = changed {
            self.host
                .send(To::Everyone, Message::AgentChanged { project_id, agent });
        }
    }

    /// Give a conversation a new name, typed by the user over whatever it was called.
    ///
    /// Written to the durable row's `title` — the same field [`Self::name_job`] writes from its
    /// own idea of one — and to the live `WorkAgent::title` through
    /// [`Self::publish_conversation_flags`], the same broadcast [`Self::set_conversation_persistent`]
    /// and its two siblings use. One field, so a rename shows up on every surface that reads a
    /// conversation's name rather than only the one it was typed into, and the MCP identity with it.
    ///
    /// **Counts as named**, the same flag [`Self::name_conversations`] checks before ever running
    /// the naming pass: a title the user just typed is not overwritten the moment the opening
    /// reply lands.
    fn rename_conversation(&mut self, client: ClientId, agent_id: AgentId, name: String) {
        if !self.drives(client, agent_id) {
            return;
        }
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let sessions = self.sessions();
        if let Some(mut row) = conversation_record::load(&sessions, agent_id) {
            row.title = Some(name.clone());
            conversation_record::save(&sessions, agent_id, &row);
        }
        if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
            pending.named = true;
            pending.opening_prompt = None;
        }
        // The title, never the handle: `name` stays the mechanical one it was minted with.
        self.publish_conversation_flags(agent_id, |agent| agent.title = Some(name));
        self.track_conversation(agent_id);
    }

    /// Answer every permission this conversation asks for, or stop.
    ///
    /// **Kubiq's own override, not the harness's permission mode.** The harness stays in whatever
    /// mode it was launched in and goes on asking; what changes is who answers, and where. A mode
    /// is `Message::SetAgentConfig` and reaches the child process; this never does — which is why
    /// it works the same for a harness whose modes offer nothing like it. The short-circuit itself
    /// is in `conversation.rs`'s pump, on the one path every harness's requests come down.
    ///
    /// Refused for nothing: unlike persistence, this asks nothing of the harness.
    fn set_conversation_accept_all(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        accept_all: bool,
    ) {
        if !self.drives(client, agent_id) {
            return;
        }
        let sessions = self.sessions();
        let Some(mut row) = conversation_record::load(&sessions, agent_id) else {
            tracing::warn!(agent = %agent_id, "no conversation row to accept permissions on");
            return;
        };
        row.accept_all = accept_all;
        conversation_record::save(&sessions, agent_id, &row);
        // The live harness, where there is one. A conversation with none takes the flag at its
        // next launch, out of the row that was just written.
        if let Some(conversation) = self.conversations.get(&agent_id) {
            conversation.flags().set_accept_all(accept_all);
        }
        self.publish_conversation_flags(agent_id, |agent| agent.accept_all = accept_all);
    }

    /// Write this conversation's traffic to a file, or stop writing it.
    ///
    /// The capture is the process-wide tape narrowed to one agent: the same line shape, in the
    /// same folder, from the first frame rather than the last five hundred. Opening it is the live
    /// conversation's job — `ConvFlags` owns the file and the thread that writes it — and this
    /// only records the wish and reports where it landed.
    ///
    /// **The path is reported on the record, and it is what the menu row reads as the flag.** An
    /// unloaded conversation has no open file, and answering `None` for one would leave the row
    /// marked on disk and drawn off — the toggle would refuse to flip. So the deterministic name
    /// stands in: it is where the traffic lands at the next launch, which is the honest answer to
    /// "where is it going".
    fn set_conversation_debug_dump(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        debug_dump: bool,
    ) {
        if !self.drives(client, agent_id) {
            return;
        }
        let sessions = self.sessions();
        let Some(mut row) = conversation_record::load(&sessions, agent_id) else {
            tracing::warn!(agent = %agent_id, "no conversation row to dump");
            return;
        };
        row.debug_dump = debug_dump;
        conversation_record::save(&sessions, agent_id, &row);
        let path = match self.conversations.get(&agent_id) {
            // A live harness opens the file here, and answers with the name only if it opened —
            // a capture that was refused must not also claim a path.
            Some(conversation) => conversation.flags().set_debug_dump(debug_dump),
            // No harness to open anything. The name is deterministic, so the window can still say
            // where this conversation's traffic lands the next time it runs — and the row reads
            // as marked, which is what was asked for.
            None => debug_dump.then(|| ConvFlags::dump_path_for(agent_id).display().to_string()),
        };
        if let Some(path) = &path {
            tracing::info!(agent = %agent_id, %path, "conversation capture");
        }
        self.publish_conversation_flags(agent_id, |agent| agent.debug_dump = path);
    }

    /// Mirror a flag onto the live `WorkAgent` and tell every window.
    ///
    /// Shared by the two flags above because the shape is the whole of what they have in common:
    /// the durable row is what any decision reads, and this exists only so the menu that flipped
    /// the flag redraws with it flipped.
    fn publish_conversation_flags(
        &mut self,
        agent_id: AgentId,
        set: impl FnOnce(&mut kubiq_proto::work::WorkAgent),
    ) {
        let Some((_, project_id)) = self.conversation_owners.get(&agent_id).copied() else {
            return;
        };
        publish_live_agent(
            &self.work,
            &self.agents.mcp_agents(),
            &self.host.mailbox(To::Everyone),
            project_id,
            agent_id,
            set,
        );
    }

    /// Put a message the window sent into the capture of the conversation it is about, when that
    /// conversation is recording one.
    ///
    /// **The whole inbound half of a conversation's traffic passes through here**, which is why it
    /// is one call at the top of `dispatch` rather than a line in each handler: a handler that
    /// forgot it would leave a file with answers and no questions. The agent id is lifted out of
    /// the serialised payload the way the tape lifts it, so a message family added later is
    /// captured without this being touched.
    ///
    /// Nothing is serialised unless something is recording, and the terminal families are skipped
    /// outright: a conversation never sends one, and encoding every chunk to find that out is the
    /// stall the bus exists to avoid.
    fn capture_inbound(&self, message: &Message) {
        if matches!(
            message,
            Message::TerminalOutput { .. }
                | Message::TerminalInput { .. }
                | Message::TerminalResize { .. }
        ) {
            return;
        }
        if !self
            .conversations
            .values()
            .any(|conversation| conversation.flags().dumping())
        {
            return;
        }
        let Ok(value) = serde_json::to_value(message) else {
            return;
        };
        let Some(agent_id) = value
            .get("payload")
            .and_then(|payload| payload.get("agent_id"))
            .and_then(serde_json::Value::as_str)
            .and_then(|agent| agent.parse::<AgentId>().ok())
        else {
            return;
        };
        if let Some(conversation) = self.conversations.get(&agent_id) {
            conversation
                .flags()
                .record(kubiq_proto::bus::Direction::Inbound, message);
        }
    }

    /// Bring a conversation back out of a run directory — its own, or a copy of somebody else's.
    ///
    /// `source == agent_id` is a **re-attach**: the same agent, the same kept directory, the same
    /// harness session id. `source != agent_id` is a **fork**: the source's directory is copied and
    /// a second agent resumes the same session inside the copy, so the two share every turn up to
    /// now and diverge from the next one. The source is not touched either way.
    ///
    /// Three things have to be right or the resume silently comes back blank rather than failing:
    ///
    /// - **The directory.** It is the harness's session store, which is why a fork is a copy and
    ///   why `fork_run` refuses a harness that keeps its sessions elsewhere.
    /// - **The cwd.** Claude Code keys its own store by a slug of the working directory, so a
    ///   resume from a different folder finds nothing and starts fresh without saying so. The
    ///   source's `cwd` is turned back into a project-relative path here so it goes through the
    ///   same [`Self::resolve_cwd`] validation a fresh start does.
    /// - **The token.** The harness's own session id, read from the library's `SessionMeta` — the
    ///   one thing [`ConversationRecord`] deliberately does not duplicate.
    ///
    /// A fork does not inherit `persistent`: keeping the original was a decision about the original.
    fn revive_conversation(
        &mut self,
        client: ClientId,
        source: AgentId,
        agent_id: AgentId,
        project_id: ProjectId,
        session_id: SessionId,
        remote: Option<String>,
    ) {
        // The window's binding first — it knows which drone serves the project — then the live
        // recipe's. A row after a restart carries none (`G461`).
        let remote = remote.filter(|id| !id.trim().is_empty()).or_else(|| {
            self.pending_conversations
                .get(&source)
                .and_then(|pending| pending.remote.as_ref())
                .map(|binding| binding.id.clone())
        });
        // The live recipe first, the row second: a conversation still in this process has picks the
        // row may not have caught up with, and a row is what is left after a restart.
        let facts = self
            .pending_conversations
            .get(&source)
            .map(|pending| {
                (
                    pending.agent_type.clone(),
                    pending.cwd.clone(),
                    pending.account.clone(),
                    pending.definition.clone(),
                    pending.chosen_model.clone(),
                    pending.chosen_thinking.clone(),
                    pending.chosen_mode.clone(),
                    pending.system_prompt.clone(),
                    (
                        Self::own_mcps(pending),
                        pending.skills.clone(),
                        pending.extra_rw.clone(),
                        pending.policies.clone(),
                        pending.exact,
                    ),
                )
            })
            .or_else(|| {
                conversation_record::load(&self.sessions(), source).map(|row| {
                    (
                        row.agent_type,
                        row.cwd,
                        row.account,
                        row.definition,
                        row.model,
                        row.thinking,
                        row.mode,
                        row.system_prompt,
                        (row.mcps, row.skills, row.extra_rw, row.policies, row.exact),
                    )
                })
            });
        let Some((
            agent_type,
            cwd,
            account,
            definition,
            model,
            thinking,
            mode,
            system_prompt,
            (mcps, skills, extra_rw, policies, exact),
        )) = facts
        else {
            self.refuse_conversation(
                client,
                agent_id,
                "there is no record of that conversation to bring back".to_string(),
            );
            return;
        };

        let bare = match self.pending_conversations.get(&source) {
            Some(pending) => pending.bare,
            None => conversation_record::load(&self.sessions(), source).is_some_and(|row| row.bare),
        };

        let forking = source != agent_id;
        if forking {
            if !self.agents.forkable(&agent_type) {
                self.refuse_conversation(
                    client,
                    agent_id,
                    format!(
                        "{agent_type} keeps its conversations outside the run directory, so a \
                         fork would share one store"
                    ),
                );
                return;
            }
            // ponytail: "is its harness running" stands in for "is it mid-turn" — a `Conversation`
            // exposes no turn state, and copying a store while the harness appends to it tears the
            // last record. Conservative in the safe direction; narrow it to the turn if forking a
            // live, idle conversation is ever asked for.
            if self.conversations.contains_key(&source) {
                self.refuse_conversation(
                    client,
                    agent_id,
                    "that conversation's harness is still running — unload it before forking, or \
                     the copy would catch its session store mid-write"
                        .to_string(),
                );
                return;
            }
            if let Err(error) = self.agents.fork_run(source, agent_id) {
                self.refuse_conversation(client, agent_id, format!("{error:#}"));
                return;
            }
            // The copied history names the source's figures, so the fork needs its own. A worker
            // copies them, and the fork's first figure waits for it.
            let canvases = self.canvases.clone();
            self.figures.copy(source, agent_id, move |files| {
                canvases.copy(files, source);
            });
        }

        // Back to a project-relative path, so the start below validates the folder exactly as a
        // fresh one does rather than trusting what a row on disk says.
        // A drone-served project's folder is not here, and its agents' scratch folder is not inside
        // it: the start below places the run again from the binding.
        // A conversation comes back in the workspace it ran in, whichever of the project's ids
        // the window names: its folder says which root holds it.
        let project_id = self
            .projects
            .root_holding(self.projects.project_of(project_id), &cwd);
        let rel_path = match self.projects.record(project_id) {
            Some(record) if record.runs_on.is_some() => None,
            Some(record) => match cwd.strip_prefix(&record.path) {
                Ok(rel) if rel.as_os_str().is_empty() => None,
                Ok(rel) => Some(rel.to_string_lossy().into_owned()),
                Err(_) => {
                    self.refuse_conversation(
                        client,
                        agent_id,
                        format!(
                            "{} is not inside this project, and a resume from anywhere else \
                             finds nothing",
                            cwd.display()
                        ),
                    );
                    return;
                }
            },
            None => {
                self.refuse_conversation(client, agent_id, "no such project".to_string());
                return;
            }
        };

        // Read before `agent_type` moves into the start: only an ACP conversation's user turns are
        // drawn back from the saved prompts. A native bridge draws its own history or none: Claude
        // Code's replays its transcript file (`IoBridge::replays_history`), so saved prompts
        // drawn as well would show every user turn twice.
        let acp = self.agents.speaks_acp(&agent_type);
        // A one-shot harness is not launched by a revive at all — its next prompt is — so whether
        // it loads is only known then; it is left to that launch, as before.
        let multi_turn = self.agents.multi_turn(&agent_type);
        self.start_conversation(
            client,
            agent_id,
            project_id,
            session_id,
            rel_path,
            agent_type,
            account,
            definition,
            model,
            thinking,
            mode,
            mcps,
            skills,
            // A relaunch from a stored recipe, not a spawn: who once asked for this agent is not
            // on the row, and re-stamping a parent a reassignment has since cleared would invent
            // a link nobody made.
            None,
            extra_rw,
            policies,
            // The binding is not on the row: the window's, or the live recipe's, above (`G461`).
            remote,
            // The live recipe's, else the row's: the run keeps the prompt it started with.
            system_prompt,
            exact,
        );
        // `start_conversation` refuses on its own terms — an unknown harness, an unreadable folder
        // — and says so; there is nothing here to add if it did.
        if !self.pending_conversations.contains_key(&agent_id) {
            return;
        }

        // What it was called, back onto the live record (T-283's B3): a fresh start mints only
        // the handle, and the row's title is what the conversation was named before. A title on
        // the row also means it has been named, so the naming pass does not run a second time.
        // A fork copies both onto its own row, which `start_conversation` has just written blank.
        let label = conversation_record::load(&self.sessions(), source)
            .map(|row| (row.title, row.summary))
            .filter(|(title, _)| title.is_some());
        if let Some((title, summary)) = label {
            if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
                pending.named = true;
            }
            if forking {
                let sessions = self.sessions();
                if let Some(mut row) = conversation_record::load(&sessions, agent_id) {
                    row.title = title.clone();
                    row.summary = summary.clone();
                    conversation_record::save(&sessions, agent_id, &row);
                }
            }
            self.publish_conversation_flags(agent_id, |agent| {
                agent.title = title;
                agent.summary = summary;
            });
        }

        // The token the library holds for the *source*, which is what both paths resume: a
        // re-attach continues its own session, and a fork continues the same session inside its own
        // copy of the store.
        let resume = agent_manager::session::load(&self.sessions(), &source.to_string())
            .ok()
            .and_then(|meta| meta.harness_session_id);
        if resume.is_none() {
            tracing::warn!(
                agent = %agent_id,
                from = %source,
                "no harness session id was recorded; this conversation comes back empty"
            );
        }
        // An ACP re-attach with no session id to load can only start a fresh session, so its user
        // turns are drawn from the saved prompts now, before the launch, where the pump numbers on
        // after them. One with an id is decided by what the launch does — below.
        let replay = acp && !forking;
        let loading = resume.is_some();
        if replay && !loading {
            self.replay_saved_prompts(agent_id, None);
        }
        if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
            pending.resume = resume;
            // A harness whose conversations live in a shared home (Codex on an account home) has
            // to be told: the copied directory isolates nothing there, and resuming the source's
            // id would put both conversations on one thread. A harness whose store *is* the
            // directory ignores it.
            pending.fork = forking;
            pending.bare = bare;
            // A revived conversation's window holds no transcript, re-attach or fork: the history
            // a bridge replays on loading the session is what draws it.
            pending.redraw = true;
        }
        self.remember_conversation(agent_id);
        if forking {
            let sessions = self.sessions();
            if let Some(mut row) = conversation_record::load(&sessions, agent_id) {
                row.forked_from = Some(source);
                conversation_record::save(&sessions, agent_id, &row);
            }
        }

        // Launch it with nothing to forward — already a no-op for a one-shot harness, whose next
        // prompt is what starts its next process.
        self.resume_conversation(client, agent_id);
        // An ACP bridge opened with a session id either loaded it — `session/load` succeeded and
        // replayed the whole history, user turns included — or refused the handshake, and the
        // launch failed. So a running conversation here is one that loaded, and a second copy
        // would only duplicate it; one that failed draws the saved prompts instead. No pump is
        // running in that case, so their numbering cannot interleave with one.
        if replay && loading && multi_turn && !self.conversations.contains_key(&agent_id) {
            // The launch's own `ConversationError` has gone out already, and any update clears a
            // window's error line — so the closing `TurnEnded` says it again.
            self.replay_saved_prompts(
                agent_id,
                Some(
                    "the session could not be loaded back; the turns above are from Kubiq's own \
                     record"
                        .to_string(),
                ),
            );
        }
    }

    /// Draw a restored conversation's user turns from the prompts written down for it
    /// ([`conversation_record::append_prompt`]), for a harness that will not replay them itself.
    ///
    /// Sent to the owning window as ordinary updates, numbered on from the recipe's sequence while
    /// no pump is running, so a later pump picks the numbering up after them. One block per prompt
    /// — a distinct `message_id` each — and one `TurnEnded` after the last, so the restored
    /// transcript reads as idle rather than as a turn still running; `error` is what that turn end
    /// says, when the restore failed.
    fn replay_saved_prompts(&mut self, agent_id: AgentId, error: Option<String>) {
        let saved = conversation_record::prompts(&self.sessions(), agent_id);
        if saved.is_empty() {
            return;
        }
        let Some((client, _)) = self.conversation_owners.get(&agent_id).copied() else {
            return;
        };
        let Some(pending) = self.pending_conversations.get_mut(&agent_id) else {
            return;
        };
        let updates = saved
            .into_iter()
            .enumerate()
            .map(|(n, prompt)| ConvUpdate::UserChunk {
                content: kubiq_proto::conversation::ConvContent::Text(prompt.text),
                message_id: Some(format!("restored-{n}")),
                // The time the prompt was written down as sent, not the time it is redrawn.
                at: Some(prompt.at),
            })
            .chain(std::iter::once(ConvUpdate::TurnEnded {
                stop_reason: if error.is_some() {
                    StopReason::Failed
                } else {
                    StopReason::EndTurn
                },
                error,
            }));
        for update in updates {
            pending.next_seq += 1;
            self.host.send(
                To::Client(client),
                Message::ConversationUpdate {
                    agent_id,
                    seq: pending.next_seq,
                    update: Box::new(update),
                    raw: None,
                },
            );
        }
        self.remember_conversation(agent_id);
    }

    /// Kill the harness without ending the conversation. The transcript, the run directory and the
    /// `WorkAgent` all stay; only the pump and its `Conversation` go.
    fn unload_conversation(&mut self, client: ClientId, agent_id: AgentId) {
        if !self.drives(client, agent_id) {
            return;
        }
        self.forget_doc_delivery(agent_id);
        self.end_space_events(agent_id);
        self.stop_harness(client, agent_id);
    }

    /// The part of an unload that a restart shares: the process goes, and what waits for the
    /// agent stays.
    fn stop_harness(&mut self, client: ClientId, agent_id: AgentId) {
        let Some(conversation) = self.conversations.remove(&agent_id) else {
            return;
        };
        self.figures.stop_for(agent_id, CHAT_CLOSED);
        self.canvases.stop_for(agent_id, CHAT_CLOSED);
        // The harness is about to go, so nothing can answer what it asked: release the parked
        // calls now rather than leaving a thread waiting out the hour on a dead conversation.
        self.close_asks(agent_id, AskClosed::Gone);
        // `quiet`: the pump skips its own `ConversationEnded` so `ConversationUnloaded`, sent
        // below, is the only lifecycle message this produces.
        let last_seq = conversation.stop(true);
        // One past the last seq actually used, so a relaunched pump's first message continues
        // this conversation's sequence rather than restarting it.
        if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
            pending.next_seq = last_seq + 1;
        }
        self.remember_conversation(agent_id);
        self.track_conversation(agent_id);
        self.host.send(
            To::Client(client),
            Message::ConversationUnloaded { agent_id },
        );
        self.wake_runner_after(agent_id);
    }

    /// Look for an idle conversation every [`IDLE_CHECK_EVERY`].
    fn unload_idle_due(&mut self) {
        if self.idle_checked.elapsed() >= IDLE_CHECK_EVERY {
            self.idle_checked = Instant::now();
            self.unload_idle();
        }
    }

    /// Unload one conversation that has been idle for longer than
    /// [`HostSettings::unload_idle_minutes`](kubiq_proto::settings::HostSettings::unload_idle_minutes).
    /// It is the unload that a window can ask for, so the next prompt starts the harness again.
    ///
    /// **One per pass**, because an unload waits for the harness to stop on this thread.
    fn unload_idle(&mut self) {
        let minutes = self.settings.host().unload_idle_minutes;
        if minutes == 0 {
            return;
        }
        let limit = Duration::from_secs(u64::from(minutes) * 60);
        let idle = self
            .conversations
            .iter()
            .filter(|(_, conversation)| conversation.idle_for().is_some_and(|idle| idle >= limit))
            .map(|(agent_id, _)| *agent_id)
            .find(|agent_id| self.can_unload_idle(*agent_id));
        let Some((agent_id, client)) = idle.and_then(|agent_id| {
            let (client, _) = self.conversation_owners.get(&agent_id)?;
            Some((agent_id, *client))
        }) else {
            return;
        };
        tracing::info!(agent = %agent_id, minutes, "unloading an idle conversation");
        self.unload_conversation(client, agent_id);
    }

    /// Whether the next launch continues the harness's own session. An ACP agent says whether it
    /// can load one. A harness with its own bridge can.
    fn session_returns(&self, pending: &PendingConversation) -> bool {
        pending.resume.is_some()
            && (!self.agents.speaks_acp(&pending.agent_type)
                || self.loads_sessions(&pending.agent_type))
    }

    /// Whether an idle conversation can go and lose nothing: its harness can load the session
    /// again, and nothing outside the harness waits on it.
    fn can_unload_idle(&self, agent_id: AgentId) -> bool {
        let Some(pending) = self.pending_conversations.get(&agent_id) else {
            return false;
        };
        let returns =
            self.session_returns(pending) && self.agents.multi_turn(&pending.agent_type);
        returns
            && !self.armed.waits_for(agent_id)
            && !self.held_answers.contains_key(&agent_id)
            && !self.doc_queue.has(agent_id)
            && !self.crew.members().any(|(id, it)| id == agent_id && !it.inbox.is_empty())
            && !self.spaces.waits_for_events(agent_id)
            && !self.figures.draws_for(agent_id)
            && !self.canvases.works_for(agent_id)
            && !self
                .missions
                .lock()
                .holds_agent(pending.project_id, agent_id)
    }

    /// Wake the runner for a conversation that has just left the pump map, whatever took it.
    fn wake_runner_after(&mut self, agent_id: AgentId) {
        if let Some((_, project_id)) = self.conversation_owners.get(&agent_id).copied() {
            self.wake_runner_for_agent(project_id, agent_id);
        }
    }

    /// Unload, without asking the harness first: its process is killed and then reaped, rather
    /// than asked to exit and waited for. Everything else is an unload, down to the
    /// `ConversationUnloaded` — so this shares the whole of that path and differs in one call.
    ///
    /// A harness that does not act on that ask is what this is for. `unload_conversation`'s wait is
    /// this thread's, and this thread answers every window (`G121`), so the difference is felt by
    /// every pane in the application and not only by the conversation being unloaded.
    fn abort_conversation(&mut self, client: ClientId, agent_id: AgentId) {
        if !self.drives(client, agent_id) {
            return;
        }
        self.forget_doc_delivery(agent_id);
        self.end_space_events(agent_id);
        let Some(conversation) = self.conversations.remove(&agent_id) else {
            return;
        };
        self.figures.stop_for(agent_id, CHAT_CLOSED);
        self.canvases.stop_for(agent_id, CHAT_CLOSED);
        // As in `unload_conversation`: the harness is going, so its questions are closed here.
        self.close_asks(agent_id, AskClosed::Gone);
        // Always quiet, for the reason an unload is: `ConversationUnloaded` below is the one
        // lifecycle message an abort produces.
        let last_seq = conversation.abort();
        if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
            pending.next_seq = last_seq + 1;
        }
        self.remember_conversation(agent_id);
        self.track_conversation(agent_id);
        self.host.send(
            To::Client(client),
            Message::ConversationUnloaded { agent_id },
        );
        self.wake_runner_after(agent_id);
    }

    /// Hand one conversation-family message to the agent it names.
    ///
    /// A window may only drive an agent it started, on the same terms as a pane; and a harness
    /// that takes no input after launch refuses here rather than swallowing the turn, so a
    /// composer that should not have offered to send finds out.
    fn drive(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        act: impl FnOnce(&Conversation) -> anyhow::Result<()>,
    ) {
        if !self.drives(client, agent_id) {
            return;
        }
        let Some(conversation) = self.conversations.get(&agent_id) else {
            return;
        };
        if let Err(error) = act(conversation) {
            tracing::warn!("agent {agent_id}: {error:#}");
            self.host.send(
                To::Client(client),
                Message::ConversationError {
                    agent_id,
                    error: format!("{error:#}"),
                },
            );
        }
    }

    /// Close every question this conversation left waiting, and tell the window that drew them.
    ///
    /// Called wherever a conversation stops being something an answer could reach — ended,
    /// unloaded, or its harness gone. The parked tool call is released first, so the harness gets
    /// its error rather than waiting out the hour, and the owning window is told per ask so a
    /// dialog still on screen stops offering an answer that can no longer land. The owner is read
    /// before it is removed, which is why this runs ahead of the removal at each site.
    /// Close the registered dialogs this conversation has on screen, leaving its parked calls
    /// alone. What a prompt from the window does: the user answered by typing.
    fn close_armed_dialogs(&mut self, agent_id: AgentId) {
        let closed = self.armed.close_for_agent(agent_id);
        // A write waiting on one of those dialogs runs nothing now (`D262`).
        self.sql.writes.forget_agent(agent_id);
        self.store_mcp.writes.forget_agent(agent_id);
        self.crew.forget_pending(agent_id);
        self.tell_asks_closed(agent_id, closed, AskClosed::Gone);
    }

    fn close_asks(&mut self, agent_id: AgentId, why: AskClosed) {
        let mut closed = self.asks.end_for_agent(agent_id, why);
        // The registered dialogs go the same way: there is no call to release, but a dialog on
        // screen must stop offering an answer that would open a turn on a conversation that has
        // gone. A row still armed is simply forgotten — nothing was ever drawn for it.
        closed.extend(self.armed.close_for_agent(agent_id));
        self.sql.writes.forget_agent(agent_id);
        self.store_mcp.writes.forget_agent(agent_id);
        self.crew.forget_pending(agent_id);
        self.tell_asks_closed(agent_id, closed, why);
    }

    /// Tell the owning window that these asks stopped waiting, so a dialog still on screen for one
    /// of them stops offering an answer that can no longer land.
    fn tell_asks_closed(&mut self, agent_id: AgentId, closed: Vec<AskId>, why: AskClosed) {
        if closed.is_empty() {
            return;
        }
        let Some((client, _)) = self.conversation_owners.get(&agent_id).copied() else {
            return;
        };
        for ask_id in closed {
            self.host.send(
                To::Client(client),
                Message::AskEnded {
                    agent_id,
                    ask_id,
                    why,
                },
            );
        }
    }

    /// Whether this window is the one that started the agent.
    fn drives(&self, client: ClientId, agent_id: AgentId) -> bool {
        match self.conversation_owners.get(&agent_id) {
            Some((owner, _)) if *owner == client => true,
            Some(_) => {
                tracing::warn!(
                    "{client} sent a message about agent {agent_id}, which it does not own"
                );
                false
            }
            // The agent has already gone; its last messages are in flight behind it.
            None => false,
        }
    }

    /// Whether `ask_id` is not held for a conversation other than `agent_id`. Every table that can
    /// hold it is asked: the armed rows, the parked calls and the database writes. An id none of
    /// them holds passes, and each table then drops it quietly. A window drives only its own
    /// conversations ([`Self::drives`]), so without this check it could approve another
    /// conversation's database write by naming its id.
    fn ask_belongs(&self, ask_id: AskId, agent_id: AgentId) -> bool {
        let owner = self
            .armed
            .owner(ask_id)
            .or_else(|| self.asks.owner(ask_id))
            .or_else(|| self.crew.owner(ask_id))
            .or_else(|| self.sql.writes.owner(ask_id))
            .or_else(|| self.store_mcp.writes.owner(ask_id));
        match owner {
            Some(owner) if owner != agent_id => {
                tracing::warn!(
                    ask = %ask_id,
                    "an answer for agent {agent_id} named an ask that agent {owner} holds"
                );
                false
            }
            _ => true,
        }
    }

    /// Answer [`Message::ListHarnessHistory`] on a one-off thread.
    ///
    /// The listing reads many files, and an ACP harness may start its agent to answer, so none of
    /// it runs here. This thread only names the stores to ask: every available harness that
    /// converses, in the user's own home and in each account's home. A drone-served project's
    /// folder is on the far machine, so no store here holds its conversations, and the answer
    /// is empty.
    fn history_job(&mut self, client: ClientId, project_id: ProjectId) {
        let mailbox = self.host.mailbox(To::Client(client));
        let root = match self.projects.record(project_id) {
            Some(record) if record.runs_on.is_none() => PathBuf::from(&record.path),
            _ => {
                mailbox.send(Message::HarnessHistory {
                    project_id,
                    entries: Vec::new(),
                });
                return;
            }
        };
        let harnesses: Vec<String> = self
            .agents
            .types()
            .into_iter()
            .filter(|offered| offered.available && offered.chat)
            .map(|offered| offered.id)
            .collect();
        let accounts: Vec<String> = self
            .agents
            .accounts()
            .unwrap_or_default()
            .into_iter()
            .map(|account| account.id)
            .collect();
        let sources = crate::history::sources(&harnesses, &accounts, &self.agents.home_store());
        let tracks = self.history.clone();
        let spawned = thread::Builder::new()
            .name(format!("harness-history-{project_id}"))
            .spawn(move || {
                let entries = crate::history::list(&sources, &root, &tracks.rows(project_id));
                mailbox.send(Message::HarnessHistory {
                    project_id,
                    entries,
                });
            });
        if let Err(error) = spawned {
            tracing::warn!("the harness history thread did not start: {error}");
        }
    }

    /// Start a live agent that continues a harness conversation from the history listing.
    ///
    /// The launch is a [`Self::start_conversation`] with the options Kubiq's track kept for the
    /// original run: definition, model, thinking level, mode, MCP servers, skills, grants and
    /// policies. With no track row, it has no definition and no picks. Then the recipe's `resume`
    /// is set to the harness's own session id and the harness is launched as a revive launches it. The account picks the config home (`run_config`, `D194`), and the cwd is
    /// the project root plus `rel_path`, so the harness finds its own store. An ACP harness loads
    /// the session with `session/load`. The title comes from Kubiq's track when it has one.
    #[allow(clippy::too_many_arguments)]
    fn resume_harness_session(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        project_id: ProjectId,
        session_id: SessionId,
        rel_path: Option<String>,
        agent_type: String,
        account: Option<String>,
        harness_session_id: String,
    ) {
        if harness_session_id.trim().is_empty() {
            self.refuse_conversation(client, agent_id, "no harness session to resume".to_string());
            return;
        }
        let tracked = self
            .history
            .get(project_id, &agent_type, &harness_session_id);
        // The original launch's options, so the resumed run is composed the same way. The
        // account is the message's: the home the session was found in.
        let (definition, model, thinking, mode, mcps, skills, grants, policies, system_prompt) =
            tracked
                .clone()
                .map(|row| {
                    (
                        row.track.definition,
                        row.model.filter(|model| !model.is_empty()),
                        row.track.thinking,
                        row.track.mode,
                        row.track.mcps,
                        row.track.skills,
                        row.grants,
                        row.track.policies,
                        row.track.system_prompt,
                    )
                })
                .unwrap_or_default();
        self.start_conversation(
            client,
            agent_id,
            project_id,
            session_id,
            rel_path,
            agent_type,
            account,
            definition,
            model,
            thinking,
            mode,
            mcps,
            skills,
            None,
            grants,
            policies,
            None,
            system_prompt,
            tracked.as_ref().is_some_and(|row| row.track.exact),
        );
        // `start_conversation` refuses on its own terms and says so.
        if !self.pending_conversations.contains_key(&agent_id) {
            return;
        }
        if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
            pending.resume = Some(harness_session_id);
            pending.fork = false;
            // The window holds none of this transcript: the history the harness replays draws it.
            pending.redraw = true;
        }
        self.remember_conversation(agent_id);
        if let Some(row) = tracked.filter(|row| row.title.is_some()) {
            if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
                pending.named = true;
            }
            let sessions = self.sessions();
            if let Some(mut record) = conversation_record::load(&sessions, agent_id) {
                record.title = row.title.clone();
                record.summary = row.track.summary.clone();
                conversation_record::save(&sessions, agent_id, &record);
            }
            self.publish_conversation_flags(agent_id, |agent| {
                agent.title = row.title;
                agent.summary = row.track.summary;
            });
        }
        self.track_conversation(agent_id);
        // A one-shot harness launches with its next prompt, which carries the resume.
        self.resume_conversation(client, agent_id);
    }

    /// Write one conversation's facts onto Kubiq's harness history track, once its harness has
    /// named its session. Called when the session id arrives, on a rename, on a harness title,
    /// on a resume from the history and when the harness process goes — the moments a title,
    /// summary or model can have changed. The row also keeps the pending recipe's launch options,
    /// which a resume from the history launches with again. The naming thread writes its own
    /// answer.
    fn track_conversation(&self, agent_id: AgentId) {
        let Some(pending) = self.pending_conversations.get(&agent_id) else {
            return;
        };
        let Some(id) = pending.resume.clone() else {
            return;
        };
        let row = conversation_record::load(&self.sessions(), agent_id);
        let live = self
            .work
            .lock()
            .live_agent_mut(pending.project_id, agent_id)
            .map(|agent| {
                (
                    agent.title.clone(),
                    agent.summary.clone(),
                    agent.model.clone(),
                )
            });
        let (live_title, live_summary, live_model) = live.unwrap_or_default();
        let title = live_title.or_else(|| row.as_ref().and_then(|row| row.title.clone()));
        let summary = live_summary.or_else(|| row.as_ref().and_then(|row| row.summary.clone()));
        let chosen = pending.chosen_model.clone();
        let model = Some(live_model)
            .filter(|model| !model.is_empty())
            .or_else(|| chosen.filter(|model| !model.is_empty()));
        // A resume does not restore a remote binding.
        let mcps = Self::own_mcps(pending);
        self.history.update(
            pending.project_id,
            &pending.agent_type,
            &id,
            now_ms(),
            |track| {
                track.account = pending.account.clone();
                track.cwd = pending.cwd.clone();
                track.track.mcps = mcps;
                track.track.skills = pending.skills.clone();
                track.track.policies = pending.policies.clone();
                track.track.exact = pending.exact;
                track.track.system_prompt = pending.system_prompt.clone();
                track.grants = pending.extra_rw.clone();
                if title.is_some() {
                    track.title = title;
                }
                if model.is_some() {
                    track.model = model;
                }
                track.track.agent_id = Some(agent_id);
                track.track.definition = pending.definition.clone();
                if summary.is_some() {
                    track.track.summary = summary;
                }
                track.track.thinking = pending.chosen_thinking.clone();
                track.track.mode = pending.chosen_mode.clone();
            },
        );
    }

    /// Where the durable conversation rows live.
    ///
    /// Composed from the same config root [`Agents`] was built with, because it composes the same
    /// path privately (`Agents::sessions_dir`). **The two must agree**: the row written here is the
    /// one `Agents::is_persistent` reads when the boot sweep decides whether a run directory is
    /// parked or deleted, and a row written somewhere else would have the sweep delete every
    /// conversation the user asked to keep.
    fn sessions(&self) -> PathBuf {
        self.root.path.join("sessions")
    }

    /// Whether `agent_type`'s agent said it can load a past session by id — ACP's
    /// `agentCapabilities.loadSession`, as the last handshake on that harness recorded it. What
    /// makes a conversation [`WorkAgent::restorable`]. `false` for every harness on a wire of its
    /// own, and for an ACP one nothing has conversed with yet.
    fn loads_sessions(&self, agent_type: &str) -> bool {
        self.catalogue
            .acp_capabilities(agent_type)
            .is_some_and(|record| {
                record
                    .groups
                    .iter()
                    .flat_map(|group| &group.entries)
                    .any(|entry| entry.id == "loadSession" && entry.supported)
            })
    }

    /// Write down one conversation's launch recipe, as it stands now.
    ///
    /// Called from every site that changes what a relaunch would do — the start, a `SetAgentConfig`
    /// pick, and each place `next_seq` moves on — rather than only at teardown, because a `kill -9`
    /// is exactly the case the row exists to survive. One helper rather than a construction at each
    /// site: a field added to [`ConversationRecord`] and filled in four places out of five is a row
    /// that quietly disagrees with itself depending on what happened last.
    ///
    /// Three fields are *not* the coordinator's recipe and are carried over from the row already on
    /// disk rather than rebuilt: `title` and `summary`, written by the naming thread, a rename or
    /// the harness's own title; `persistent`, written by the
    /// user through [`Message::SetConversationPersistent`]; and `forked_from`, stamped once by a
    /// revive. A sequence bump must not reset any of them.
    fn remember_conversation(&self, agent_id: AgentId) {
        let Some(pending) = self.pending_conversations.get(&agent_id) else {
            return;
        };
        let sessions = self.sessions();
        let held = conversation_record::load(&sessions, agent_id);
        let record = ConversationRecord {
            project_id: pending.project_id,
            agent_type: pending.agent_type.clone(),
            cwd: pending.cwd.clone(),
            account: pending.account.clone(),
            definition: pending.definition.clone(),
            bare: pending.bare,
            model: pending.chosen_model.clone(),
            thinking: pending.chosen_thinking.clone(),
            mode: pending.chosen_mode.clone(),
            next_seq: pending.next_seq,
            title: held.as_ref().and_then(|row| row.title.clone()),
            summary: held.as_ref().and_then(|row| row.summary.clone()),
            persistent: held.as_ref().is_some_and(|row| row.persistent),
            accept_all: held.as_ref().is_some_and(|row| row.accept_all),
            // Recomputed rather than carried: the harness's own answer, which a first launch is
            // what discovers — `launch` writes the row again once it has.
            restorable: self.loads_sessions(&pending.agent_type) && !self.spaces.headless(agent_id),
            debug_dump: held.as_ref().is_some_and(|row| row.debug_dump),
            forked_from: held.and_then(|row| row.forked_from),
            // What the run was composed under, read from the settings rather than from `Agents`.
            // **The two must agree**: `Agents::set_policy` was handed this same field, and is given
            // it again whenever a `SetSettings` changes it, so a row that named the other one would
            // claim a run answered from a different machine's worth of state than it did.
            agent_home: self.settings.host().agent_home.clone(),
            extra_rw: pending.extra_rw.clone(),
            policies: pending.policies.clone(),
            mcps: Self::own_mcps(pending),
            skills: pending.skills.clone(),
            exact: pending.exact,
            system_prompt: pending.system_prompt.clone(),
        };
        conversation_record::save(&sessions, agent_id, &record);
    }

    /// Write down each live conversation's harness session id the moment it names one.
    ///
    /// The id is the whole of what a resume needs, and nothing else writes it before teardown —
    /// which makes a `kill -9` the case that loses it, and a crash is precisely when a user wants
    /// their conversation back. So it is recorded here, on the same poll as the naming pass, rather
    /// than at the end.
    ///
    /// This makes [`Self::finish_one_shot_turn`]'s own assignment to `pending.resume` redundant: the
    /// poll that reaps a finished one-shot turn runs this first. It is left in place because it
    /// costs nothing and keeps that method readable on its own.
    /// Every [`TASK_SYNC_EVERY`], re-read each loaded project's `tasks.toml` and tell every
    /// window when the disk has moved on.
    fn sync_tasks_due(&mut self) {
        if self.tasks_synced.elapsed() < TASK_SYNC_EVERY {
            return;
        }
        self.tasks_synced = Instant::now();
        for reply in self.work.lock().sync_from_disk() {
            self.host.send(To::Everyone, reply.into_message());
        }
        // The sync worker has no catalogue of its own — `Projects` never leaves this thread — so
        // the project list is handed over on the tick that already exists for the task files.
        self.tasksrc
            .watch(self.projects.records().iter().map(|held| held.id).collect());
    }

    fn remember_sessions(&mut self) {
        let learned: Vec<(AgentId, String)> = self
            .conversations
            .iter()
            .filter_map(|(agent_id, conversation)| {
                let id = conversation.session_id()?;
                let pending = self.pending_conversations.get(agent_id)?;
                (pending.resume.as_deref() != Some(id.as_str())).then_some((*agent_id, id))
            })
            .collect();
        for (agent_id, id) in learned {
            tracing::debug!(agent = %agent_id, session = %id, "the harness named its session");
            self.agents.remember_session(agent_id, &id);
            if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
                pending.resume = Some(id);
                pending.fork = false;
            }
            self.track_conversation(agent_id);
        }
    }

    /// Name every conversation whose agent has now answered its opening prompt.
    ///
    /// **Called from the run loop immediately before [`Self::reap_conversations`], and the order
    /// is the whole of why this works for a one-shot harness.** Such a harness publishes its
    /// first reply and exits in the same breath, so the poll that would reap it is the same poll
    /// that has to take the naming — reaping first would drop the `Conversation` holding the
    /// reply before anything had read it.
    ///
    /// The setting is re-read here rather than cached, the same way every other host setting is:
    /// a user who switches naming off mid-conversation has switched it off.
    fn name_conversations(&mut self) {
        if !self.settings.host().auto_name_conversations {
            return;
        }
        let ready: Vec<(AgentId, String, String)> = self
            .conversations
            .iter()
            .filter_map(|(agent_id, conversation)| {
                let pending = self.pending_conversations.get(agent_id)?;
                if pending.named {
                    return None;
                }
                let asked = pending.opening_prompt.clone()?;
                let answered = conversation.first_reply()?;
                Some((*agent_id, asked, answered))
            })
            .collect();

        for (agent_id, asked, answered) in ready {
            // Marked before the job runs, not after it answers: this is what makes the naming
            // once-per-conversation, and it has to hold for a job that fails as much as for one
            // that succeeds.
            if let Some(pending) = self.pending_conversations.get_mut(&agent_id) {
                pending.named = true;
                pending.opening_prompt = None;
            }
            self.name_job(agent_id, asked, answered);
        }
    }

    /// Put each title a harness named itself with (`ConvUpdate::Title`) on the live `WorkAgent`
    /// and the durable row, so it survives the next `AgentChanged` and a revive.
    ///
    /// **Never over a rename or a generated title.** A harness title is adopted only while the
    /// agent has no title, or still wears the last one the harness gave it — the precedence
    /// T-283 sets: the user's rename, then whichever naming came first, then the harness's later
    /// retitles of its own.
    fn adopt_harness_titles(&mut self) {
        let arrived: Vec<(AgentId, String)> = self
            .conversations
            .iter()
            .filter_map(|(agent_id, conversation)| {
                Some((*agent_id, conversation.take_harness_title()?))
            })
            .collect();
        for (agent_id, title) in arrived {
            let Some((_, project_id)) = self.conversation_owners.get(&agent_id).copied() else {
                continue;
            };
            let Some(pending) = self.pending_conversations.get_mut(&agent_id) else {
                continue;
            };
            let current = self
                .work
                .lock()
                .live_agent_mut(project_id, agent_id)
                .and_then(|agent| agent.title.clone());
            let ours = current.is_none() || current == pending.harness_title;
            if !ours || current.as_deref() == Some(title.as_str()) {
                continue;
            }
            pending.harness_title = Some(title.clone());
            let sessions = self.sessions();
            if let Some(mut row) = conversation_record::load(&sessions, agent_id) {
                row.title = Some(title.clone());
                conversation_record::save(&sessions, agent_id, &row);
            }
            self.publish_conversation_flags(agent_id, |agent| agent.title = Some(title));
            self.track_conversation(agent_id);
        }
    }

    /// Ask the selected provider for a title and a five-word summary of one conversation.
    ///
    /// **A failure is a log line and nothing else.** Every other suggestion is something a user
    /// asked for and is owed an answer about; this one is Kubiq's own idea, and the mechanical
    /// name is still on the record either way — so an unreachable provider leaves a conversation
    /// called `claude 2` rather than putting an error where nobody asked a question.
    ///
    /// On its own thread because generation blocks and the coordinator answers every window from
    /// one. It needs no deadline of its own, unlike [`Self::suggest_job`]: nothing is waiting on
    /// this, so a slow model costs a parked thread rather than a spinner that never stops.
    fn name_job(&mut self, agent_id: AgentId, asked: String, answered: String) {
        let backend = self.assist.clone();
        if let Some(unavailable) = backend.availability() {
            tracing::debug!(
                agent = %agent_id,
                reason = unavailable.reason.code(),
                "not naming this conversation",
            );
            return;
        }
        // The project the conversation lives in. The naming goes to every window as an
        // `AgentChanged` (T-283): it is the record's title now, not a fact about one tab.
        let Some((_, project_id)) = self.conversation_owners.get(&agent_id).copied() else {
            return;
        };
        // What lands the naming on the live record from this thread — see `publish_live_agent`.
        let everyone = self.host.mailbox(To::Everyone);
        let work = self.work.clone();
        let registry = self.agents.mcp_agents();
        // The title lands on this thread and nowhere else — nothing sends it back to the
        // coordinator — so this is where it reaches the durable row. Read-modify-write rather than
        // a rebuild: everything else on the row is the coordinator's, and this thread has none of
        // it. [`Self::remember_conversation`] carries the title over for the same reason.
        let sessions = self.sessions();
        // The harness history row the naming lands on too, when the harness has named its session.
        let tracks = self.history.clone();
        let track_key = self
            .pending_conversations
            .get(&agent_id)
            .and_then(|pending| {
                Some((
                    pending.project_id,
                    pending.agent_type.clone(),
                    pending.resume.clone()?,
                ))
            });

        let spawned = thread::Builder::new()
            .name(format!("name-{agent_id}"))
            .spawn(move || {
                let request =
                    assist::subject::conversation_title(&asked, &answered, &backend.limits());
                match backend.generate(request) {
                    Ok(answer) => match assist::subject::naming(&answer) {
                        Some((title, summary)) => {
                            tracing::debug!(agent = %agent_id, %title, "named a conversation");
                            if let Some(mut row) = conversation_record::load(&sessions, agent_id) {
                                row.title = Some(title.clone());
                                row.summary = summary.clone();
                                conversation_record::save(&sessions, agent_id, &row);
                            }
                            if let Some((project, agent_type, id)) = &track_key {
                                tracks.update(*project, agent_type, id, now_ms(), |row| {
                                    row.title = Some(title.clone());
                                    row.track.summary = summary.clone();
                                });
                            }
                            publish_live_agent(
                                &work,
                                &registry,
                                &everyone,
                                project_id,
                                agent_id,
                                |agent| {
                                    agent.title = Some(title.clone());
                                    agent.summary = summary;
                                },
                            );
                        }
                        None => tracing::debug!(
                            agent = %agent_id,
                            "the naming answered nothing a title could be read out of",
                        ),
                    },
                    Err(error) => {
                        tracing::debug!(agent = %agent_id, %error, "a naming failed");
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(agent = %agent_id, %error, "could not start a naming thread");
        }
    }

    /// Reap conversations whose harness ended on its own — a one-shot harness finishing its turn,
    /// or any harness's process exiting unasked — rather than by an explicit `EndConversation`.
    ///
    /// Without this, a harness that exits leaks its
    /// `conversations`/`conversation_owners`/`work.live` rows and its run directory — credentials
    /// included — until the window closes. The same shape `active_searches` already uses: a flag
    /// the worker sets on its way out, polled here rather than raced against.
    ///
    /// **Neither kind is ended; both are parked** (`finish_one_shot_turn`). For a one-shot harness
    /// an exit is a turn over (`G95`); for a multi-turn one it is a crash or error, and ending it
    /// would drop the owner so the window's Unload, Resume and Close all vanished (`T-296`).
    fn reap_conversations(&mut self) {
        let ended: Vec<AgentId> = self
            .conversations
            .iter()
            .filter(|(_, conversation)| conversation.ended())
            .map(|(agent_id, _)| *agent_id)
            .collect();
        for agent_id in ended {
            // **Both kinds are put back, never ended.** A multi-turn harness that exits unasked —
            // a crash, an auth or API error — used to be ended here, which dropped the owner and
            // the pending row: the window still held a conversation, but every Unload, Resume and
            // Close it then sent hit `drives` and vanished (`T-296`). Parked like an unload
            // instead, the same three controls work from the errored state, and the transcript
            // (with the pump's own `ConversationEnded`, already sent) stays readable.
            self.finish_one_shot_turn(agent_id);
        }
    }

    /// A one-shot harness answered and exited. Put the conversation back where the *next* prompt
    /// can relaunch it, rather than ending it.
    ///
    /// This is [`Self::unload_conversation`] with nobody having asked: the same three things
    /// happen — the `Conversation` goes, the transcript's sequence is carried forward on the
    /// pending row, and the window is told `ConversationUnloaded` — plus the one thing that makes
    /// the next launch a *continuation*: the harness's own session id, which the next
    /// `PromptAgent` hands back as the run's resume. The pump was started `quiet`, so no
    /// `ConversationEnded` raced this.
    ///
    /// A harness that named no session id is still put back: it will answer the next prompt with
    /// no memory of this one, which is the honest limit of what a harness that reports no
    /// resumable id can do, and better than a conversation that refuses to take another turn.
    fn finish_one_shot_turn(&mut self, agent_id: AgentId) {
        self.forget_doc_delivery(agent_id);
        let Some(conversation) = self.conversations.remove(&agent_id) else {
            return;
        };
        let session_id = conversation.session_id();
        // `true` matches what the pump was already started with; a `Conversation::stop` that
        // cleared it would let a pump still on its way out speak after all.
        let last_seq = conversation.stop(true);
        let Some(pending) = self.pending_conversations.get_mut(&agent_id) else {
            return;
        };
        // One past the last seq actually used, so the next process's first message continues this
        // transcript's sequence rather than restarting it — a restarted sequence reads as a gap
        // and the window draws it as one.
        pending.next_seq = last_seq + 1;
        // Only ever overwritten by a newer id: a run that reported none must not erase the one
        // that lets the conversation continue. Redundant since `remember_sessions` — the same poll
        // runs that first — and kept because it costs nothing and says here what a resume needs.
        if session_id.is_some() {
            pending.resume = session_id;
            pending.fork = false;
        }
        tracing::debug!(
            agent = %agent_id,
            harness = %pending.agent_type,
            resume = ?pending.resume,
            "a one-shot harness finished its turn; the conversation stays"
        );
        self.remember_conversation(agent_id);
        self.track_conversation(agent_id);
        // The harness behind the parked call has gone, so nothing can answer it now.
        self.close_asks(agent_id, AskClosed::Gone);
        if let Some((client, _)) = self.conversation_owners.get(&agent_id).copied() {
            self.host.send(
                To::Client(client),
                Message::ConversationUnloaded { agent_id },
            );
        }
        self.wake_runner_after(agent_id);
    }

    /// Stop an agent and let go of everything the process owned.
    ///
    /// The pump answers its own `ConversationEnded` on the way out, so nothing is said here: two
    /// endings for one agent would leave a window unsure which it was.
    ///
    /// **This is not a delete.** Both ways in are a conversation that may come back —
    /// [`Self::client_gone`] closing a window, and [`Self::reap_conversations`] seeing a harness
    /// exit on its own — so a conversation the user marked persistent is *parked*: its run
    /// directory stays, its login is scrubbed, and its row is left on disk for a
    /// [`Message::ReviveConversation`] to read. Only [`Message::EndConversation`] means gone, and
    /// that arm retires and forgets explicitly on top of this.
    fn end_conversation(&mut self, agent_id: AgentId, reason: StopReason) {
        self.forget_doc_delivery(agent_id);
        self.end_space_events(agent_id);
        if let Some(conversation) = self.conversations.remove(&agent_id) {
            tracing::info!("agent {agent_id} ending: {reason:?}");
            conversation.stop(false);
        }
        self.figures.stop_for(agent_id, CHAT_CLOSED);
        self.canvases.stop_for(agent_id, CHAT_CLOSED);
        // The last facts onto the harness history track, which outlives this conversation.
        self.track_conversation(agent_id);
        // A pending agent has no `Conversation` and no run directory yet — closed here, this
        // already covers "closed before it ever launched" without a second path.
        self.pending_conversations.remove(&agent_id);
        // What it spent last still counts for the agents over it.
        self.count_spend();
        self.digests.remove(&agent_id);
        self.crew.closed(agent_id);
        self.close_asks(agent_id, AskClosed::Gone);
        if let Some((_, project_id)) = self.conversation_owners.remove(&agent_id) {
            self.work.lock().remove_live_agent(project_id, agent_id);
            // **An agent that ends is the runner's business**: a worker gone with its task still
            // in progress reads as *Worker gone*, and its slot is free on this same pass.
            self.wake_runner_for_agent(project_id, agent_id);
        }
        // The run directory *is* the harness's session store — Claude's `projects/<slug>/*.jsonl`,
        // Codex's rollouts, opencode's data dir — so keeping it is the whole of what lets this
        // conversation be resumed later. A conversation the user marked persistent keeps it, minus
        // the login it was seeded with; one nobody asked to keep is deleted as it always was, and
        // the credentials seeded into it go with it.
        // A restorable one is kept the same way: a window closing — a quit among them — is not
        // the user deleting it, and the next start may bring it back.
        if conversation_record::is_kept_at(&self.sessions(), &agent_id.to_string()) {
            self.agents.park_agent(agent_id);
        } else {
            self.agents.retire_agent(agent_id);
        }
    }

    /// Tell the window that asked that its agent never started.
    fn refuse_conversation(&self, client: ClientId, agent_id: AgentId, error: String) {
        self.host.send(
            To::Client(client),
            Message::ConversationError { agent_id, error },
        );
    }

    /// A run composed with a stale catalog reference still launches — see
    /// [`crate::agent::Composed::problems`] — but the person who set up that definition still gets
    /// to hear about the entry that was dropped, as a dismissable notification rather than a run
    /// that silently came up short. `harness` and `actor` name what the bell attributes it to;
    /// several problems on one run collapse into one notification rather than one per line, so a
    /// definition with three stale ids does not flash the bell three times for a single launch.
    fn report_run_problems(&mut self, client: ClientId, harness: &str, problems: &[String]) {
        if problems.is_empty() {
            return;
        }
        let text = if problems.len() == 1 {
            format!("{harness}: {}", problems[0])
        } else {
            format!(
                "{harness}: {} entries in this definition were dropped — {}",
                problems.len(),
                problems.join("; ")
            )
        };
        let replies = self.notifications.raise(
            NotificationRequest::warning(Family::Agents, text)
                .with_actor(harness)
                .with_category("agent-definition"),
        );
        self.answer(client, replies);
    }

    /// Tell `client` which of a project's own settings this machine does not trust (`D230`) —
    /// always the project's whole list, read fresh, because the window replaces what it holds.
    fn send_untrusted(&self, client: ClientId, project_id: ProjectId) {
        let local = self.local_agents(project_id);
        let items = crate::trust::untrusted(&self.root.path, project_id, local.as_deref());
        self.host.send(
            To::Client(client),
            Message::UntrustedProjectSettings { project_id, items },
        );
    }

    /// A launch refused because a project definition is not trusted: the window is sent the
    /// project's list beside the refusal itself, so it can offer to approve.
    fn report_refused_by_trust(&self, client: ClientId, error: &anyhow::Error) {
        if let Some(refused) = error.downcast_ref::<crate::trust::Refused>() {
            self.send_untrusted(client, refused.project);
        }
    }

    /// Hand one work-family message to the work.
    ///
    /// The only thing this decides is whether the project exists, and it is not a formality: a task
    /// file written for an id the catalogue does not hold would be collected as an orphan at the
    /// next boot, so the write must never happen. The record is a lookup in memory, so this costs
    /// no syscall — the same as `file_job`.
    fn work_job(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        change: impl FnOnce(&mut Work) -> Vec<Reply>,
    ) {
        if self.projects.record(project_id).is_none() {
            self.host.send(
                To::Client(client),
                Message::WorkError {
                    project_id,
                    task_id: None,
                    error: "no such project".to_string(),
                },
            );
            return;
        }
        let replies = change(&mut self.work.lock());
        self.answer(client, replies);
    }

    /// One work message aimed at a named board (`T-360`). The default board's envelope is the bare
    /// message. Only the task-editing variants are a board's; everything else — missions, agents,
    /// plans, task sync — is the default board's alone, and is refused here, in the envelope, so
    /// the window hears which board said no.
    fn board_job(&mut self, client: ClientId, board: kubiq_proto::work::BoardId, message: Message) {
        if board.is_default() {
            self.dispatch(client, message);
            return;
        }
        let Some(project_id) = message.project_id() else {
            tracing::warn!("a board envelope around a message naming no project: {message:?}");
            return;
        };
        let refuse = |error: &str| Message::OnBoard {
            board: board.clone(),
            message: Box::new(Message::WorkError {
                project_id,
                task_id: None,
                error: error.to_string(),
            }),
        };
        if self.projects.record(project_id).is_none() {
            self.host
                .send(To::Client(client), refuse("no such project"));
            return;
        }
        type Run = Box<dyn FnOnce(&mut Work) -> Vec<Reply>>;
        let run: Run = match message {
            Message::ListWork { .. } => Box::new(move |work| work.list(project_id)),
            Message::CreateTask { title, session, .. } => {
                Box::new(move |work| work.create(project_id, title, session))
            }
            Message::UpdateTask {
                task_id,
                title,
                description,
                priority,
                ..
            } => {
                Box::new(move |work| work.update(project_id, task_id, title, description, priority))
            }
            // A level is what makes a task a mission, and missions live on the default board.
            Message::SetTaskField {
                field: TaskField::Level(Some(_)),
                ..
            } => {
                self.host.send(
                    To::Client(client),
                    refuse("a task on a named board cannot be given a level"),
                );
                return;
            }
            Message::SetTaskField { task_id, field, .. } => {
                Box::new(move |work| work.set_field(project_id, task_id, field))
            }
            Message::MoveTask {
                task_id,
                status,
                before,
                ..
            } => Box::new(move |work| work.move_task(project_id, task_id, status, before)),
            Message::AssignTask {
                task_id, session, ..
            } => Box::new(move |work| work.assign(project_id, task_id, session)),
            Message::DeleteTask { task_id, .. } => {
                Box::new(move |work| work.delete(project_id, task_id))
            }
            Message::ArchiveTasks { .. } => Box::new(move |work| work.archive(project_id)),
            Message::AddStep { task_id, title, .. } => {
                Box::new(move |work| work.add_step(project_id, task_id, title))
            }
            Message::RenameStep {
                task_id,
                step_id,
                title,
                ..
            } => Box::new(move |work| work.rename_step(project_id, task_id, step_id, title)),
            Message::RemoveStep {
                task_id, step_id, ..
            } => Box::new(move |work| work.remove_step(project_id, task_id, step_id)),
            Message::MoveStep {
                task_id,
                step_id,
                to,
                ..
            } => Box::new(move |work| work.move_step(project_id, task_id, step_id, to)),
            Message::ToggleStep {
                task_id, step_id, ..
            } => Box::new(move |work| work.toggle_step(project_id, task_id, step_id)),
            Message::AddComment {
                task_id,
                text,
                plugin,
                ..
            } => Box::new(move |work| work.add_window_comment(project_id, task_id, plugin, text)),
            other => {
                tracing::warn!("refused on board {board}: {other:?}");
                self.host.send(
                    To::Client(client),
                    refuse("only the default board takes that"),
                );
                return;
            }
        };
        let replies = self
            .work
            .lock()
            .on_board(project_id, &board, |work| run(work));
        self.answer(client, replies);
    }

    /// Which mission an agent is in: the mission of the task it is assigned to — the parent
    /// itself (the planner, the final reviewer) or one of its children (a worker). Called at
    /// launch and again on every `AssignAgent`, so the `kubiq-mission` tools resolve it from the
    /// URL identity alone.
    fn settle_mission(
        &mut self,
        project_id: ProjectId,
        agent_id: AgentId,
    ) -> Option<kubiq_proto::ids::TaskId> {
        // The board's lock is taken and released before the missions' is: `Missions` takes the
        // board's itself, and holding both in this order would be the one place they deadlock.
        let task = {
            let (_, agents) = self.work.lock().agents(project_id);
            agents.iter().find(|agent| agent.id == agent_id)?.task
        }?;
        self.missions.lock().mission_of_task(project_id, task)
    }

    /// The agents the runner counts as live: a conversation in the pump map that takes input —
    /// the doc queue's own reading (`doc_state != NotRunning`), not `WorkAgent::activity`.
    fn live_set(&self) -> HashSet<AgentId> {
        self.conversations
            .iter()
            .filter(|(_, conversation)| conversation.accepts_input())
            .map(|(agent, _)| *agent)
            .collect()
    }

    /// The window a mission's launches go to: the one that last spoke for it, else the owner of
    /// any agent the mission launched. `None` launches nothing (contract §3.3, 1).
    fn mission_client(
        &self,
        project_id: ProjectId,
        mission: kubiq_proto::ids::TaskId,
    ) -> Option<ClientId> {
        let missions = self.missions.lock();
        missions.client_of(project_id, mission).or_else(|| {
            missions
                .agents_of(project_id, mission)
                .iter()
                .find_map(|agent| self.conversation_owners.get(agent).map(|(owner, _)| *owner))
        })
    }

    /// Carry out what a mission operation decided: replies to whom they are for, each
    /// message to an inbox, each launch for its window, each unload through the agent's owner.
    fn apply_effects(&mut self, client: Option<ClientId>, effects: crate::mission::Effects) {
        for reply in effects.replies {
            match (reply.is_broadcast(), client) {
                (false, Some(client)) => self.host.send(To::Client(client), reply.into_message()),
                (false, None) => {}
                (true, _) => self.host.send(To::Everyone, reply.into_message()),
            }
        }
        for (old, new) in effects.handovers {
            self.hand_over(old, new);
        }
        for agent in effects.forget {
            self.forget_mail(agent);
        }
        for agent in effects.unload {
            self.forget_mail(agent);
            if let Some((owner, _)) = self.conversation_owners.get(&agent).copied() {
                self.unload_conversation(owner, agent);
            }
        }
        // Before the launches: an agent that comes back reads what it missed and its brief as one
        // turn.
        for notice in effects.mail {
            self.mission_mail(notice);
        }
        for (client, launch) in effects.launches {
            self.launch_mission_agent(client, launch);
        }
        for provision in effects.provisions {
            self.provision(provision);
        }
    }

    /// Run the runner of whatever mission `task_id` belongs to (contract §3.1). Called on every
    /// event the runner decides on; a task in no mission costs a lookup.
    fn wake_runner(&mut self, project_id: ProjectId, task_id: kubiq_proto::ids::TaskId) {
        if self.projects.record(project_id).is_none() {
            return;
        }
        let Some(mission) = self.missions.lock().mission_of_task(project_id, task_id) else {
            return;
        };
        let live = self.live_set();
        let ctx = crate::mission::Ctx {
            live: &|a| live.contains(&a),
            client: self.mission_client(project_id, mission),
        };
        let effects = self.missions.lock().run(project_id, mission, &ctx);
        self.apply_effects(None, effects);
        self.steps_changed(project_id, mission);
    }

    /// The steps of a mission can be child items at a project provider.
    fn steps_changed(&self, project_id: ProjectId, mission: kubiq_proto::ids::TaskId) {
        let voice = kubiq_proto::bus::HOST_VOICE;
        let (asker, everyone) = self.sinks(voice);
        self.project_providers.mission_changed(
            project_id,
            mission,
            crate::tasksrc::projects::Sinks {
                client: voice,
                asker,
                everyone,
            },
        );
    }

    /// The same, for a conversation that has just left the pump map: every mission the agent
    /// planned, worked or reviewed for.
    fn wake_runner_for_agent(&mut self, project_id: ProjectId, agent_id: AgentId) {
        if self.projects.record(project_id).is_none() {
            return;
        }
        let missions = self.missions.lock().missions_of_agent(project_id, agent_id);
        for mission in missions {
            self.wake_runner(project_id, mission);
        }
    }

    /// Hand one mission message to the missions, [`Self::work_job`]'s own shape and for its
    /// reason: a project the catalogue does not hold gets nothing written under it. `mission`,
    /// when known, notes the asker as the window that mission's launches go to.
    fn mission_job(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        mission: Option<kubiq_proto::ids::TaskId>,
        change: impl FnOnce(
            &mut crate::mission::Missions,
            &crate::mission::Ctx,
        ) -> crate::mission::Effects,
    ) {
        if self.projects.record(project_id).is_none() {
            self.host.send(
                To::Client(client),
                Message::MissionError {
                    project_id,
                    task_id: None,
                    error: "no such project".to_string(),
                },
            );
            return;
        }
        if let Some(mission) = mission {
            self.missions
                .lock()
                .note_client(project_id, mission, client);
        }
        let live = self.live_set();
        let addressed = if client.is_host_voice() {
            mission.and_then(|mission| self.mission_client(project_id, mission))
        } else {
            Some(client)
        };
        let ctx = crate::mission::Ctx {
            live: &|a| live.contains(&a),
            client: addressed,
        };
        let effects = change(&mut self.missions.lock(), &ctx);
        self.apply_effects(Some(client), effects);
        if let Some(mission) = mission {
            self.steps_changed(project_id, mission);
        }
    }

    /// A batch of armed dialogs is complete (`G362`): prompt the agent with what was said.
    ///
    /// **A batch with a database write in it is settled off this thread** (`D262`). The writes the
    /// user applied run on a thread of their own, in the order their dialogs were raised, because
    /// a write waits on a server. That thread then prompts the agent once, through the host's own
    /// voice, with the answers and every write's outcome. A batch with no write is the plain
    /// answer, as before.
    fn settle_batch(
        &mut self,
        client: ClientId,
        agent_id: AgentId,
        settled: crate::armed::Settled,
    ) {
        let (done, calls) = self.settle_actions(client, agent_id, &settled.rows);
        let said = match (done, crate::armed::prose(&settled)) {
            (Some(done), Some(said)) => Some(format!("{said}\n\n{done}")),
            (done, said) => done.or(said),
        };
        let writes = self.sql.writes.take(&settled.rows);
        // An object-store change is settled on the same thread, after the database writes.
        let changes = self.store_mcp.writes.take(&settled.rows);
        if writes.is_empty() && changes.is_empty() && calls.is_empty() {
            if let Some(text) = said {
                self.answer_as_turn(client, agent_id, text);
            }
            return;
        }
        let reach = self.sql.clone();
        let store = self.store_mcp.clone();
        let reach_of_calls = self.cross.clone();
        let voice = self.host.voice();
        let done = self.settled_writes.0.clone();
        let spawned = std::thread::Builder::new()
            .name("kubiq-sql-confirm".to_string())
            .spawn(move || {
                let mut reports = Vec::new();
                if !writes.is_empty() {
                    reports.push(crate::mcp::sql::confirm::settle(writes, |write| {
                        crate::mcp::sql::run_confirmed(&reach, write)
                    }));
                }
                if !changes.is_empty() {
                    reports.push(crate::mcp::store::confirm::settle(changes, |change| {
                        crate::mcp::store::run_confirmed(&store, change)
                    }));
                }
                if !calls.is_empty() {
                    reports.push(cross::run_accepted(&reach_of_calls, calls));
                }
                let report = reports.join("\n");
                let text = match said {
                    Some(said) => format!("{said}\n{report}"),
                    None => report,
                };
                // Back to the run loop, which delivers it as an answer (held while a turn runs,
                // `D234`). The ping only wakes the loop.
                if done.send((agent_id, text)).is_ok() {
                    voice.say(Message::Ping { nonce: 0 });
                }
            });
        if let Err(error) = spawned {
            tracing::error!(
                "accepted writes could not be run on a thread of their own: {error}"
            );
        }
    }

    /// Deliver the outcome reports of confirmed database writes, each to the window that owns its
    /// conversation now, as [`Self::answer_as_turn`] delivers an answer. A conversation that has
    /// gone drops its report.
    fn collect_settled_writes(&mut self) {
        while let Ok((agent_id, text)) = self.settled_writes.1.try_recv() {
            let Some((client, _)) = self.conversation_owners.get(&agent_id).copied() else {
                tracing::info!("a database write's outcome found its conversation gone");
                continue;
            };
            self.answer_as_turn(client, agent_id, text);
        }
    }

    /// An answered ask's prose, as the turn it opens (`D175`) — now where the conversation can take
    /// it, held in [`Self::held_answers`] while a turn that cannot be steered is running
    /// (`D234`): sent into it, the prompt would be refused and the answer lost.
    fn answer_as_turn(&mut self, client: ClientId, agent_id: AgentId, text: String) {
        let holds = self
            .conversations
            .get(&agent_id)
            .is_some_and(Conversation::holds_prompts);
        if holds && self.drives(client, agent_id) {
            self.held_answers
                .entry(agent_id)
                .or_insert_with(|| (client, Vec::new()))
                .1
                .push(text);
            return;
        }
        self.drive(client, agent_id, |conversation| conversation.prompt(text));
    }

    /// The run loop's delivery of [`Self::held_answers`]: each conversation whose turn has ended
    /// gets its held answers as one turn; one that has gone drops them.
    fn flush_held_answers(&mut self) {
        if self.held_answers.is_empty() {
            return;
        }
        let ready: Vec<AgentId> = self
            .held_answers
            .keys()
            .copied()
            .filter(|agent| {
                !self
                    .conversations
                    .get(agent)
                    .is_some_and(Conversation::holds_prompts)
            })
            .collect();
        for agent in ready {
            let Some((client, answers)) = self.held_answers.remove(&agent) else {
                continue;
            };
            if self.conversations.contains_key(&agent) {
                let text = answers.join("\n\n");
                self.drive(client, agent, |conversation| conversation.prompt(text));
            }
        }
    }

    /// The coordinator's servers an agent was not started with, named for a refusal, or `None`
    /// when it carries them all. An agent this host never started carries none.
    fn missing_coordinator_tools(&self, agent: AgentId) -> Option<String> {
        use crate::mcp::catalogue::{KUBIQ_MISSION, MANAGE_KUBIQ_TASKS};
        let held = self
            .pending_conversations
            .get(&agent)
            .map(|pending| pending.mcps.as_slice())
            .unwrap_or_default();
        let missing: Vec<&str> = [KUBIQ_MISSION, MANAGE_KUBIQ_TASKS]
            .into_iter()
            .filter(|server| !held.iter().any(|m| m == server))
            .collect();
        (!missing.is_empty()).then(|| missing.join(" and "))
    }

    /// The initial plan a new mission names by file, read here because only this thread knows
    /// the project's folder and its knowledge-base sources (closes G342): a project-relative
    /// markdown path contained in the project, or `kb:{source}:{path}` through the same reader
    /// `read_kb_document` uses.
    fn read_initial_plan(&self, project_id: ProjectId, target: &str) -> Result<String, String> {
        let attachment = kubiq_proto::work::Attachment {
            target: target.trim().to_string(),
            label: None,
        };
        let project_path = self.kb_project_path(project_id);
        let (base, rel_path) = match attachment.kb_address() {
            Some((source, path)) => {
                let source_id: KbSourceId = source
                    .parse()
                    .map_err(|_| "not a knowledge-base source".to_string())?;
                let source = self
                    .kb
                    .find(project_id, source_id)
                    .ok_or_else(|| "no such knowledge-base source".to_string())?;
                if source.is_protected() {
                    return Err("a protected wiki cannot be read here".to_string());
                }
                (
                    self.kb.base_path(project_id, &source, &project_path),
                    path.to_string(),
                )
            }
            None => {
                if !attachment.target.to_ascii_lowercase().ends_with(".md") {
                    return Err("the initial plan must be a markdown file".to_string());
                }
                (project_path, attachment.target.clone())
            }
        };
        let contents =
            files::contents(&base, &rel_path, None).map_err(|error| format!("{error:?}"))?;
        if contents.is_binary {
            return Err("not a text document".to_string());
        }
        String::from_utf8(contents.bytes).map_err(|_| "not valid UTF-8 text".to_string())
    }

    /// Hand one annotated-document message to the plans, [`Self::work_job`]'s own shape: a project
    /// the catalogue does not hold gets no file written under it, plan included.
    ///
    /// **This is where a [`kubiq_proto::plan::DocumentHandle`] becomes a [`crate::plan::Target`]**
    /// — the one place a project-relative path is resolved and contained, so nothing below ever
    /// sees one. A path that leaves the project, or names something that is not markdown, is
    /// refused here and nothing is read or written.
    fn plan_job(
        &mut self,
        client: ClientId,
        doc: &kubiq_proto::plan::DocumentHandle,
        change: impl FnOnce(&mut crate::plan::Plans, &crate::plan::Target) -> Vec<Reply>,
    ) {
        let project_id = doc.project_id();
        let Some(record) = self.projects.record(project_id) else {
            self.host.send(
                To::Client(client),
                Message::PlanError {
                    project_id,
                    doc: None,
                    error: "no such project".to_string(),
                },
            );
            return;
        };
        let root = PathBuf::from(&record.path);
        let target = match crate::plan::Target::resolve(doc, &root) {
            Ok(target) => target,
            Err(error) => {
                self.host.send(
                    To::Client(client),
                    Message::PlanError {
                        project_id,
                        doc: Some(doc.clone()),
                        error,
                    },
                );
                return;
            }
        };
        let replies = change(&mut self.plans.lock(), &target);
        self.answer(client, replies);
    }

    /// Queue a user's comment for the agent it goes to, after the mutation succeeded (`D207`).
    ///
    /// **A bound document goes to its agent only with auto-send on**; with it off every thread
    /// waits on the document, addressed or not, for the user's `AskDocAgent`. An unbound plan or
    /// mission document keeps the older rule for an addressed comment: the mission's planner,
    /// else the task's assignee. Anything else — an unbound file document — goes nowhere, and the
    /// comment and its `Agent` mark stand on the thread.
    fn deliver_to_agent(
        &mut self,
        doc: &kubiq_proto::plan::DocumentHandle,
        found: Option<(kubiq_proto::plan::DocBinding, crate::plan::queue::QueuedRef)>,
        to: Option<kubiq_proto::work::Addressee>,
    ) {
        let Some((binding, queued)) = found else {
            return;
        };
        let project = doc.project_id();
        let addressed = to == Some(kubiq_proto::work::Addressee::Agent);
        let agent = match binding.agent {
            // Auto-send off: the thread waits on the document, addressed or not, until the
            // user's Ask agent (`AskDocAgent`) sends everything waiting in one prompt.
            Some(agent) => binding.auto_send.then_some(agent),
            None if addressed => doc.task_id().and_then(|task| {
                let planner = self.missions.lock().planner_of(project, task);
                let (_, tasks) = self.work.lock().tasks(project);
                let assigned = tasks
                    .iter()
                    .find(|record| record.id == task)
                    .and_then(|record| record.assigned_to.clone());
                crate::plan::choose_agent(planner, assigned.as_deref())
            }),
            None => None,
        };
        let Some(agent) = agent else {
            tracing::debug!("comment on {doc:?}: nobody to deliver to");
            return;
        };
        self.doc_queue.push(agent, queued);
        self.deliver_doc_queue(agent, project);
    }

    /// Deliver the agent's pending doc prompt if it can take one now — a live conversation that
    /// takes input and is between turns, and not backing off a refused send — and tell the windows
    /// where its queue stands either way. `project` is where to report when nothing is left
    /// queued to say it.
    ///
    /// The prompt is composed from the sidecars as they read now (`Plans::thread_view`), goes in
    /// front of the model *and* into the agent's thread row, as `Missions::tell_agent` does. An
    /// agent that is not running is started first ([`Self::autostart_doc_agent`]) — the user
    /// bound it and asked; one that cannot be started keeps its entry until it runs.
    fn deliver_doc_queue(&mut self, agent: AgentId, project: ProjectId) {
        use crate::plan::queue::Delivery;
        use kubiq_proto::plan::DocDelivery;
        // A script does not start an agent again that the user stopped, or that has no budget left
        // (`D330`, `D334`). Its events wait.
        if self.doc_queue.only_space_events(agent)
            && (self.crew.member(agent).held || self.crew.over_budget(agent).is_some())
        {
            return;
        }
        let project = self.doc_queue.project_of(agent).unwrap_or(project);
        self.autostart_doc_agent(agent);
        let backing_off = self
            .doc_backoff
            .get(&agent)
            .is_some_and(|(until, _)| Instant::now() < *until);
        let mut state = self.doc_state(agent);
        let delivery = match self.conversations.get(&agent) {
            Some(conversation) if state == DocDelivery::Delivered && !backing_off => {
                let projects = &self.projects;
                let mut plans = self.plans.lock();
                self.doc_queue.deliver(
                    agent,
                    |queued| {
                        // Only a file document resolves against the project's root.
                        let root = projects
                            .record(queued.doc.project_id())
                            .map(|record| PathBuf::from(&record.path))
                            .unwrap_or_default();
                        let target = crate::plan::Target::resolve(&queued.doc, &root).ok()?;
                        plans.thread_view(&target, queued)
                    },
                    |text| conversation.prompt(text.to_string()),
                )
            }
            _ => Delivery::Nothing,
        };
        match delivery {
            Delivery::Sent(text) => {
                self.doc_backoff.remove(&agent);
                if let Some((_, owner_project)) = self.conversation_owners.get(&agent).copied() {
                    let replies = self.work.lock().send_to_agent(owner_project, agent, text);
                    for reply in replies {
                        self.host.send(To::Everyone, reply.into_message());
                    }
                }
            }
            Delivery::Failed(error) => {
                // The entry stays queued (`DocQueue::deliver`); the next try waits, doubling.
                let wait = self
                    .doc_backoff
                    .get(&agent)
                    .map_or(DOC_RETRY_FIRST, |(_, wait)| (*wait * 2).min(DOC_RETRY_MAX));
                self.doc_backoff
                    .insert(agent, (Instant::now() + wait, wait));
                tracing::warn!(
                    "agent {agent}: the doc prompt was not delivered, retrying in {wait:?}: \
                     {error:#}"
                );
                state = DocDelivery::NotRunning;
            }
            // Nothing went out. An idle agent with nothing left queued (every thread resolved or
            // gone) stays `Delivered` — nothing is held back; one backing off is not taking input.
            Delivery::Nothing if backing_off && state == DocDelivery::Delivered => {
                state = DocDelivery::NotRunning;
            }
            Delivery::Nothing => {}
        }
        self.host.send(
            To::Everyone,
            Message::DocAgentQueue {
                project_id: project,
                agent_id: agent,
                pending: self.doc_queue.pending(agent),
                state,
            },
        );
    }

    /// Start the bound agent when its doc queue has something for it and it is not running —
    /// exactly what the owning window's `ResumeConversation` does, on that window's behalf, so the
    /// one launcher stays the host's and two windows showing the document cannot both start it.
    /// An agent no window owns, or never set up here, stays `NotRunning`; a one-shot harness is
    /// left alone (`resume_conversation`'s own rule). After the launch the conversation is idle,
    /// so the delivery that follows goes out at once.
    fn autostart_doc_agent(&mut self, agent: AgentId) {
        if self.conversations.contains_key(&agent) || !self.doc_queue.has(agent) {
            return;
        }
        let Some((owner, _)) = self.conversation_owners.get(&agent).copied() else {
            return;
        };
        tracing::debug!(agent = %agent, "starting the agent its doc queue is waiting on");
        self.resume_conversation(owner, agent);
    }

    /// The conversation is going: its next one has been sent no document yet, and a refused send
    /// against this one says nothing about the next.
    /// A cell document's armed run gate was answered: hand the decision to that document's worker.
    /// For a runbook, Allow runs only commands whose hash is still the one asked about
    /// (`Service::decide_gate`); the agent hears what happened through its doc queue.
    /// The options are the gate's own three; anything else (an "Other" note, Chat) declines.
    fn decide_cell_gate(
        &mut self,
        (project_id, agent_id, doc, server, run): (ProjectId, AgentId, String, String, String),
        outcome: &kubiq_proto::ask::AskOutcome,
    ) {
        let chosen = match outcome {
            kubiq_proto::ask::AskOutcome::Answered(answers) => answers
                .first()
                .and_then(|a| a.chosen.first().cloned())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let (allow, session) = match chosen.as_str() {
            crate::notebook::GATE_SESSION => (true, true),
            crate::notebook::GATE_ALLOW => (true, false),
            _ => (false, false),
        };
        if server == crate::mcp::catalogue::KUBIQ_NOTEBOOK
            && let Ok(run) = run.parse()
        {
            self.notebooks.submit(crate::notebook::Job::Decide {
                project_id,
                run,
                allow,
                session,
            });
        }
        if server == crate::runbook::SERVER
            && let Ok(request) = run.parse::<u64>()
            && let Some(record) = self.projects.record(project_id)
            && let Ok(doc_ref) = self
                .runbooks
                .doc(project_id, &PathBuf::from(&record.path), &doc)
        {
            use kubiq_runbook::service::GateDecided;
            let said = match self.runbooks.service().decide_gate(
                &doc_ref,
                request,
                allow,
                "local-user",
            ) {
                Ok(GateDecided::Ran(report)) if report.refused.is_empty() => {
                    format!("the user allowed request {request}; the cells are running")
                }
                Ok(GateDecided::Ran(report)) => format!(
                    "the user allowed request {request}; refused: {}",
                    report
                        .refused
                        .iter()
                        .map(|(cell, why)| format!("{cell} ({why})"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Ok(GateDecided::Changed(cells)) => format!(
                    "the user allowed request {request}, but nothing ran: {} changed since you asked; ask again",
                    cells.join(", ")
                ),
                Ok(GateDecided::Skipped) => format!("the user skipped request {request}"),
                Ok(GateDecided::Gone) => return,
                Err(error) => format!("request {request} could not be decided: {error}"),
            };
            self.doc_queue.push_event(
                agent_id,
                project_id,
                kubiq_cells::DocEvent {
                    doc,
                    server: server.clone(),
                    text: said,
                },
            );
            self.deliver_doc_queue(agent_id, project_id);
        }
    }

    fn forget_doc_delivery(&mut self, agent: AgentId) {
        self.doc_queue.forget(agent);
        self.doc_backoff.remove(&agent);
    }

    /// The conversation is going, and its subscriptions to spaces with it (`D339`). An event of a
    /// space starts no harness, so what waits goes too.
    fn end_space_events(&mut self, agent: AgentId) {
        self.doc_queue.drop_space_events(agent, None);
        self.spaces.agent_gone(&agent.to_string());
    }

    /// The conversation `agent`, when it runs in this project and takes a text between two turns. A
    /// one-shot harness ends with its turn, so an event would find nobody.
    fn hears_spaces(&self, project: ProjectId, agent: AgentId) -> bool {
        let owner = self.projects.project_of(project);
        let own = self.conversation_owners.get(&agent);
        let pending = self.pending_conversations.get(&agent);
        let runs = self.conversations.get(&agent);
        own.is_some_and(|(_, of)| *of == owner)
            && runs.is_some_and(Conversation::accepts_input)
            && pending.is_some_and(|p| self.agents.multi_turn(&p.agent_type))
    }

    /// Where the agent stands for the doc queue: `Delivered` means it could take a prompt now.
    fn doc_state(&self, agent: AgentId) -> kubiq_proto::plan::DocDelivery {
        use kubiq_proto::plan::DocDelivery;
        match self.conversations.get(&agent) {
            None => DocDelivery::NotRunning,
            Some(conversation) if !conversation.accepts_input() => DocDelivery::NotRunning,
            Some(conversation) if conversation.busy() => DocDelivery::Waiting,
            Some(_) => DocDelivery::Delivered,
        }
    }

    /// The run loop's half of the doc queue: an agent whose turn has ended since its entry was
    /// queued — or whose conversation has since come up, or whose back-off has run out — gets it
    /// now. Polled, because the turn end is seen by the pump thread, which counts it and says
    /// nothing to this one; the loop wakes every `CONVERSATION_POLL` while a conversation is live.
    fn flush_doc_queue(&mut self) {
        let now = Instant::now();
        for agent in self.doc_queue.waiting() {
            let ready = self.doc_state(agent) == kubiq_proto::plan::DocDelivery::Delivered
                && self
                    .doc_backoff
                    .get(&agent)
                    .is_none_or(|(until, _)| now >= *until);
            if ready && let Some(project) = self.doc_queue.project_of(agent) {
                self.deliver_doc_queue(agent, project);
            }
        }
    }

    /// Write a copy of a task's plan into the project's own working tree, at `rel_path`.
    ///
    /// An explicit, one-shot action — never a continuous mirror — so it happens synchronously on
    /// this thread rather than through [`Self::files`]'s worker: the body is already in hand from
    /// [`crate::plan::Plans`] (itself an in-process read, the same footing [`Self::work_job`]'s
    /// direct calls into `Work` stand on), and one small write costs nothing the coordinator's own
    /// stores do not already pay on every save. `resolve_for_create` both contains the path inside
    /// the project and creates the folders it names, because the export is what brings the file
    /// into being — [`crate::files::path::resolve_for_create`]'s own reasoning for a save-as.
    fn export_plan(
        &mut self,
        client: ClientId,
        doc: &kubiq_proto::plan::DocumentHandle,
        rel_path: String,
    ) {
        let project_id = doc.project_id();
        let error = |error: String| Message::PlanError {
            project_id,
            doc: Some(doc.clone()),
            error,
        };

        let Some(record) = self.projects.record(project_id) else {
            self.host
                .send(To::Client(client), error("no such project".to_string()));
            return;
        };
        let root = PathBuf::from(&record.path);
        let target = match crate::plan::Target::resolve(doc, &root) {
            Ok(target) => target,
            Err(message) => {
                self.host.send(To::Client(client), error(message));
                return;
            }
        };

        let body = match self.plans.lock().body(&target) {
            Ok(body) => body,
            Err(message) => {
                self.host.send(To::Client(client), error(message));
                return;
            }
        };

        let dest = match files::path::resolve_for_create(&root, &rel_path) {
            Ok(dest) => dest,
            Err(file_error) => {
                self.host
                    .send(To::Client(client), error(file_error.to_string()));
                return;
            }
        };

        match crate::store::plan::export_to(&dest, &body) {
            Ok(()) => self.host.send(
                To::Client(client),
                Message::PlanExported {
                    doc: doc.clone(),
                    rel_path,
                },
            ),
            Err(store_error) => self
                .host
                .send(To::Client(client), error(store_error.to_string())),
        }
    }

    /// Hand one file-family request to the worker.
    ///
    /// The only thing this decides is which folder the request is against; a project the catalogue
    /// does not hold is refused here rather than reaching a thread that could not answer it.
    /// The project root and annotation target for `rel_path`, when it names a markdown file that
    /// carries a sidecar — the files whose tab saves go through the plans lock (`D208`).
    fn annotated_file(
        &self,
        project_id: ProjectId,
        rel_path: &str,
    ) -> Option<(PathBuf, crate::plan::Target)> {
        if !rel_path.to_ascii_lowercase().ends_with(".md") {
            return None;
        }
        let root = PathBuf::from(&self.projects.record(project_id)?.path);
        let doc = kubiq_proto::plan::DocumentHandle::File {
            project_id,
            rel_path: rel_path.to_string(),
        };
        let target = crate::plan::Target::resolve(&doc, &root).ok()?;
        self.plans
            .lock()
            .is_annotated(&target)
            .then_some((root, target))
    }

    fn file_job(
        &self,
        client: ClientId,
        project_id: ProjectId,
        rel_path: &str,
        request: files::Request,
    ) {
        let Some(record) = self.projects.record(project_id) else {
            self.host.send(
                To::Client(client),
                files::file_error(
                    project_id,
                    rel_path,
                    FileError::Refused("no such project".to_string()),
                ),
            );
            return;
        };

        self.files.submit(files::Job {
            kind: files::JobKind::File {
                project_id,
                root: PathBuf::from(&record.path),
                request,
            },
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Tell every window which publishes stopped.
    fn say_publishes_stopped(&self, stopped: Vec<(ProjectId, kubiq_proto::ids::PublishId)>) {
        for (project_id, publish_id) in stopped {
            self.host.send(
                To::Everyone,
                Message::PublishStopped {
                    project_id,
                    publish_id,
                },
            );
        }
    }

    /// Tell every window which shares were deleted.
    fn say_shares_deleted(&self, deleted: Vec<(ProjectId, kubiq_proto::ids::ShareId)>) {
        for (project_id, share_id) in deleted {
            self.host.send(
                To::Everyone,
                Message::ShareDeleted {
                    project_id,
                    share_id,
                },
            );
        }
    }

    /// The folder a share of this project reads from. A project that runs on a remote host is
    /// refused: its folder is on the drone, and this host would read whatever is at the same
    /// path here.
    fn share_root(&self, project_id: ProjectId) -> Result<PathBuf, String> {
        let remote = self
            .projects
            .record(project_id)
            .is_some_and(|record| record.runs_on.is_some());
        match self.project_root(project_id) {
            Some(_) if remote => {
                Err("a project that runs on a remote host cannot be shared".to_string())
            }
            Some(root) => Ok(root),
            None => Err("no such project".to_string()),
        }
    }

    /// A project's own folder, which a per-project setting's in-project paths are stored relative
    /// to. `None` for a project the catalogue does not hold.
    fn project_root(&self, project_id: ProjectId) -> Option<PathBuf> {
        self.projects
            .record(project_id)
            .map(|record| PathBuf::from(&record.path))
    }

    /// A project's own folder, for the knowledge base: a folder source saved relative to it is
    /// resolved against it, and `KbOrigin::Git { store: KbStore::Project, .. }` clones inside it.
    /// A project id with no catalogue record has no sources either, so the empty path this falls
    /// back to resolves nothing — `project_dir::resolve_in` leaves a path as written against it.
    fn kb_project_path(&self, project_id: ProjectId) -> PathBuf {
        self.project_root(project_id).unwrap_or_default()
    }

    /// The linked workspace a database message came from, for the bindings `{workspace}` and
    /// `{branch}` (§11). `None` for the main workspace: a dial then binds the project's folder.
    fn db_workspace(&self, root: ProjectId) -> Option<crate::db::Workspace> {
        if !self.projects.is_workspace(root) {
            return None;
        }
        let ws = self
            .projects
            .owner_record(root)?
            .workspaces
            .iter()
            .find(|ws| ws.id == root)?;
        Some(crate::db::Workspace {
            name: ws.name.clone(),
            folder: PathBuf::from(&ws.path),
            branch: ws.branch.clone(),
        })
    }

    /// Hand one knowledge-base request to the worker.
    ///
    /// The only thing this decides is which source the request resolves against; a project with
    /// no such source — never written, or written without this id — is refused here rather than
    /// reaching a thread that could not answer it, on [`Self::file_job`]'s own reasoning.
    fn kb_job(
        &self,
        client: ClientId,
        project_id: ProjectId,
        source_id: KbSourceId,
        rel_path: &str,
        request: files::Request,
    ) {
        let Some(source) = self.kb.find(project_id, source_id) else {
            self.host.send(
                To::Client(client),
                files::kb_error(
                    project_id,
                    source_id,
                    rel_path,
                    FileError::Refused("no such knowledge-base source".to_string()),
                ),
            );
            return;
        };

        let key = match self.kb.vault_key(project_id, &source) {
            Ok(key) => key,
            Err(error) => {
                self.host.send(
                    To::Client(client),
                    files::kb_error(project_id, source_id, rel_path, error),
                );
                return;
            }
        };
        let project_path = self.kb_project_path(project_id);
        let base = self.kb.base_path(project_id, &source, &project_path);
        self.files.submit(files::Job {
            kind: files::JobKind::Kb {
                project_id,
                source,
                base,
                request,
                key,
            },
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Resolve a knowledge-base source and its base path, for one of the six mutating arms above.
    /// `Kb::find` and `Kb::base_path`, exactly as [`Self::kb_job`] resolves them for a read — the
    /// two never diverge, because a write against a source a read could not find would be a
    /// contract nobody could reason about.
    fn kb_resolve(
        &self,
        project_id: ProjectId,
        source_id: KbSourceId,
    ) -> Result<KbResolved, FileError> {
        let Some(source) = self.kb.find(project_id, source_id) else {
            return Err(FileError::Refused(
                "no such knowledge-base source".to_string(),
            ));
        };
        let key = self.kb.vault_key(project_id, &source)?;
        let project_path = self.kb_project_path(project_id);
        let base = self.kb.base_path(project_id, &source, &project_path);
        Ok((source, base, key))
    }

    /// Answer an unlock or a password change to the window that asked, and on success tell every
    /// window the wiki is open.
    fn kb_password_answer(
        &self,
        client: ClientId,
        project_id: ProjectId,
        source: KbSourceId,
        result: Result<(), String>,
    ) {
        let error = result.err();
        if error.is_none() {
            self.host.send(
                To::Everyone,
                Message::KbSourceChanged {
                    project_id,
                    source,
                    state: kubiq_proto::kb::KbSourceState::Ready,
                },
            );
        }
        self.host.send(
            To::Client(client),
            Message::KbPasswordAnswer {
                project_id,
                source,
                error,
            },
        );
    }

    /// Say a directory in one knowledge-base source changed, naming `rel_path`'s own parent — the
    /// folder whoever is drawing it has to re-list, on [`Message::KbChanged`]'s own reasoning.
    fn kb_changed(
        &self,
        client: ClientId,
        project_id: ProjectId,
        source: KbSourceId,
        rel_path: &str,
    ) {
        self.host.send(
            To::Client(client),
            Message::KbChanged {
                project_id,
                source,
                rel_path: kb::ops::parent_of(rel_path),
            },
        );
    }

    /// One path's failure in one knowledge-base source, on [`files::kb_error`]'s own reasoning.
    fn kb_failed(
        &self,
        client: ClientId,
        project_id: ProjectId,
        source: KbSourceId,
        rel_path: &str,
        error: FileError,
    ) {
        self.host.send(
            To::Client(client),
            files::kb_error(project_id, source, rel_path, error),
        );
    }

    /// Hand one host-browse request to the worker.
    ///
    /// No project to look up first: unlike [`Self::file_job`], the whole point of this family is
    /// browsing before a project's record exists.
    fn browse_job(&self, client: ClientId, path: Option<String>) {
        self.files.submit(files::Job {
            kind: files::JobKind::Browse { path },
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Hand one host-file write to the worker, on [`Self::browse_job`]'s own reasoning: no
    /// project to look up, so nothing to refuse here before it reaches the thread that answers it.
    fn host_write_job(
        &self,
        client: ClientId,
        path: String,
        bytes: Vec<u8>,
        expected: FileVersion,
    ) {
        self.files.submit(files::Job {
            kind: files::JobKind::HostWrite {
                path,
                bytes,
                expected,
            },
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Answer how much of an account's plan is left: from the cache where that is honest, from
    /// the provider where it is not.
    ///
    /// Three answers, in order. A harness whose provider states nothing is refused in place,
    /// because a probe would be a network call that can only fail. A reading already held is the
    /// answer unless `fresh` asks for another one — the endpoint behind a probe is unofficial and
    /// rate-limits, so asking again is what a user's own refresh means and not what a panel
    /// opening means. Otherwise the worker asks, and [`Message::QuotaRead`] arrives when it has.
    fn query_quota(&self, client: ClientId, account: String, harness: String, fresh: bool) {
        let refusal = match self.agents.quota_source(&harness) {
            None => Some(format!("'{harness}' is not an agent type Kubiq knows")),
            Some(source) if !source.reports() => {
                Some(format!("{harness} states no limit anybody can read"))
            }
            Some(_) => None,
        };
        if let Some(error) = refusal {
            self.host.send(
                To::Client(client),
                Message::QuotaRead {
                    account,
                    harness,
                    snapshot: None,
                    error: Some(error),
                },
            );
            return;
        }

        if !fresh && let Some(snapshot) = self.quotas.get(&account, &harness) {
            self.host.send(
                To::Client(client),
                Message::QuotaRead {
                    account,
                    harness,
                    snapshot: Some(snapshot.clone()),
                    error: None,
                },
            );
            return;
        }

        self.quota.submit(crate::quota::Job {
            account,
            harness,
            commands: self.agents.commands().clone(),
            reply_to: self.host.mailbox(To::Client(client)),
            voice: self.host.voice(),
        });
    }

    /// Drop what was read about a login that has changed: signed in, signed out, renamed or
    /// deleted. The next ask reaches the provider, also within a minute of the last one.
    fn forget_quota(&mut self, agent_type: &str, account: &str) {
        self.quotas.forget(account, agent_type);
        self.quota.forget(account, agent_type);
    }

    /// Try a typed command line on its own thread, so a hung or slow binary cannot stall the
    /// coordinator — the same reason [`Self::suggest_job`] runs a backend off this thread.
    /// Answered only to the client that asked; nothing here is persisted or fed back into
    /// `self.agents`, which only ever learns an override through `SetSettings`.
    fn check_agent_command_job(&self, client: ClientId, agent_type: String, command: String) {
        let mailbox = self.host.mailbox(To::Client(client));
        thread::Builder::new()
            .name(format!("check-agent-{agent_type}"))
            .spawn(move || {
                let (ok, detail) = crate::agent::check_command(&command);
                mailbox.send(Message::AgentCommandChecked {
                    agent_type,
                    ok,
                    detail,
                });
            })
            .ok();
    }

    /// Check the ACP registry — or, with `install`, install that agent's adapter and re-check —
    /// on a thread of its own: a fetch, a login-shell probe and a package install are all slow.
    /// Answered only to the asker. The added agents are re-offered afterwards on the coordinator,
    /// through the host's voice, from the settings as they stand then — never from a copy taken
    /// here, which a settings write during the check would make stale.
    fn acp_registry_job(&self, client: ClientId, install: Option<(String, bool)>) {
        let mailbox = self.host.mailbox(To::Client(client));
        let voice = self.host.voice();
        let root = self.root.path.clone();
        let commands = self.settings.host().agent_commands;
        thread::Builder::new()
            .name("acp-registry".to_string())
            .spawn(move || {
                // The local copy answers at once; a stale one is refreshed afterwards, and the
                // answer is sent again when the fetched copy landed. With no local copy the first
                // answer waits for the fetch, so the asker keeps showing that a check runs.
                let replies = match install {
                    Some((id, allow)) => crate::acp::install(&root, &id, allow, &commands),
                    None if crate::acp::has_copy(&root) => {
                        vec![crate::acp::check(&root, &commands)]
                    }
                    None => Vec::new(),
                };
                let answered = !replies.is_empty();
                voice.say(Message::ListAgentTypes);
                for reply in replies {
                    mailbox.send(reply);
                }
                match crate::acp::refresh_if_stale(&root) {
                    crate::acp::Refresh::NotDue if answered => {}
                    // Another check fetched the copy in the meantime.
                    crate::acp::Refresh::NotDue => {
                        mailbox.send(crate::acp::check(&root, &commands));
                    }
                    crate::acp::Refresh::Landed => {
                        voice.say(Message::ListAgentTypes);
                        mailbox.send(crate::acp::check(&root, &commands));
                    }
                    crate::acp::Refresh::Failed => {
                        mailbox.send(crate::acp::check_refresh_failed(&root, &commands));
                    }
                }
            })
            .ok();
    }

    /// Answer [`Message::ListHarnessCatalogue`] on a one-off thread — same shape as the
    /// discovery thread inside [`Self::start_conversation`], because the same probe backs both:
    /// probing shells out and the coordinator must keep answering every other window while it
    /// runs. A probe failure sends its `error` with an empty `models` list rather than nothing: an
    /// unanswerable harness offers "whatever it defaults to" and says why.
    fn list_harness_catalogue_job(
        &self,
        client: ClientId,
        agent_type: String,
        account: Option<String>,
    ) {
        let mailbox = self.host.mailbox(To::Client(client));
        let cache = self.catalogue.clone();
        let commands = self.agents.commands().clone();
        thread::Builder::new()
            .name(format!("harness-catalogue-{agent_type}"))
            .spawn(move || {
                let account_key = account.clone().unwrap_or_default();
                let (models, error) = probe_harness(&agent_type, &account_key, &commands, &cache);
                if let Some(error) = &error {
                    tracing::warn!(
                        harness = %agent_type,
                        path = %std::env::var("PATH").unwrap_or_default(),
                        "harness probe failed: {error}"
                    );
                }
                let (last_model, last_thinking) = cache.last_used(&agent_type).unwrap_or_default();
                let models = models
                    .into_iter()
                    .map(|model| CatalogueModel {
                        id: model.id,
                        description: model.description,
                        default: model.default,
                        levels: model
                            .levels
                            .into_iter()
                            .map(|level| ConfigChoice {
                                value: level.value,
                                name: level.label,
                                description: level.description,
                                group: None,
                            })
                            .collect(),
                        default_level: model.default_level,
                    })
                    .collect();
                mailbox.send(Message::HarnessCatalogue {
                    agent_type,
                    account,
                    models,
                    last_model,
                    last_thinking,
                    error,
                });
            })
            .ok();
    }

    /// Whether a catalog scope names a layer that exists: the application's, or a project the
    /// catalogue holds. A layer for a project nobody knows would be a directory nothing can
    /// forget.
    fn catalog_scope_known(&self, scope: Option<ProjectId>) -> bool {
        scope.is_none_or(|project| self.projects.record(project).is_some())
    }

    /// Apply one catalog mutation, then tell **every** window the layer as it now stands — or
    /// tell the asker why not.
    ///
    /// `background` puts the work on a thread of its own, for the one mutation that fetches over
    /// the network (`AddSkill::Remote`); the answer goes out from there through mailboxes, so the
    /// coordinator never waits on a clone.
    fn catalog_change(
        &self,
        client: ClientId,
        scope: Option<ProjectId>,
        background: bool,
        work: impl FnOnce(&Catalog) -> anyhow::Result<()> + Send + 'static,
    ) {
        if !self.catalog_scope_known(scope) {
            self.host.send(
                To::Client(client),
                Message::CatalogError {
                    error: "no such project".to_string(),
                },
            );
            return;
        }
        let catalog = Catalog::new(self.root.path.clone());
        let asker = self.host.mailbox(To::Client(client));
        let everyone = self.host.mailbox(To::Everyone);
        let grants = self.mcp_grants.clone();
        let run = move || match work(&catalog).and_then(|()| catalog.snapshot(scope)) {
            Ok(layer) => {
                everyone.send(layer);
                // A server added or changed may need a sign-in, or have one (`D248`).
                crate::mcp::auth::announce(grants, catalog, vec![scope], everyone);
            }
            Err(error) => {
                asker.send(Message::CatalogError {
                    error: format!("{error:#}"),
                });
            }
        };
        if background {
            thread::Builder::new()
                .name("catalog-install".to_string())
                .spawn(run)
                .ok();
        } else {
            run();
        }
    }

    /// Answer the asker with what `work` produces, on a thread of its own: a search that clones a
    /// repository or calls a registry.
    fn catalog_answer(
        &self,
        client: ClientId,
        name: &str,
        work: impl FnOnce() -> Message + Send + 'static,
    ) {
        let asker = self.host.mailbox(To::Client(client));
        thread::Builder::new()
            .name(format!("catalog-{name}"))
            .spawn(move || asker.send(work()))
            .ok();
    }

    /// Hand one git-family request to the worker.
    ///
    /// The only thing this decides is which folder the request is against; a project the catalogue
    /// does not hold is refused here rather than reaching a thread that could not answer it.
    fn git_job(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        repo: String,
        request: git::Request,
    ) {
        let Some(record) = self.projects.record(project_id) else {
            self.host.send(
                To::Client(client),
                git::git_error(project_id, &repo, kubiq_proto::git::GitError::NotFound),
            );
            return;
        };

        // A job for a project no window shows (an agent, a tool, a mission) may reopen what a
        // release closed. The release is armed again, so the handles do not stay open for good.
        if !self.is_watched(project_id) {
            self.git_releases.arm(project_id, Instant::now());
        }
        self.git.submit(git::Job {
            project_id,
            root: PathBuf::from(&record.path),
            managed_repos: record.managed_repos.clone(),
            repo,
            request,
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Panes and conversations running in one root: a pane spawned with its id, a conversation
    /// whose folder is inside it. The main root counts only what is not in a linked workspace.
    fn live_in(&self, root: ProjectId) -> u32 {
        let panes = self
            .pane_projects
            .values()
            .filter(|held| **held == root)
            .count();
        let owner = self.projects.project_of(root);
        let conversations = self
            .conversation_owners
            .iter()
            .filter(|(_, (_, project))| *project == owner)
            .filter_map(|(agent, _)| self.pending_conversations.get(agent))
            .filter(|pending| self.projects.root_holding(owner, &pending.cwd) == root)
            .count();
        (panes + conversations) as u32
    }

    /// Tell the asker a workspace operation was refused.
    fn workspace_refused(
        &self,
        client: ClientId,
        project_id: ProjectId,
        agent_id: Option<AgentId>,
        error: kubiq_proto::workspace::WorkspaceRefusal,
    ) {
        self.host.send(
            To::Client(client),
            Message::WorkspaceError {
                project_id,
                agent_id,
                error,
            },
        );
    }

    /// What the git thread needs to know of a local project, or the refusal for a project that is
    /// gone or drone-served.
    fn worktree_context(
        &self,
        owner: ProjectId,
    ) -> Result<git::worktree::Context, kubiq_proto::workspace::WorkspaceRefusal> {
        let Some(record) = self.projects.record(owner) else {
            return Err(kubiq_proto::workspace::WorkspaceRefusal::NoSuchWorkspace);
        };
        // A drone-served project's folder is on the far machine: workspaces are local for now.
        if record.runs_on.is_some() {
            return Err(kubiq_proto::workspace::WorkspaceRefusal::Remote);
        }
        let mut live: HashMap<ProjectId, u32> = HashMap::new();
        live.insert(owner, self.live_in(owner));
        for ws in &record.workspaces {
            live.insert(ws.id, self.live_in(ws.id));
        }
        Ok(git::worktree::Context {
            project_id: owner,
            project_name: record.name.clone(),
            main: PathBuf::from(&record.path),
            records: record.workspaces.clone(),
            live,
        })
    }

    /// The linked workspace of `owner` bound to `binding`, if one is recorded and usable. A record
    /// with a remove queued, or whose folder is not a directory, is skipped, so the asker makes a
    /// fresh one.
    fn bound_workspace(
        &self,
        owner: ProjectId,
        binding: kubiq_proto::workspace::WorkspaceBinding,
    ) -> Option<&kubiq_proto::workspace::WorkspaceRecord> {
        self.projects.record(owner)?.workspaces.iter().find(|ws| {
            ws.binding == Some(binding)
                && !self.removing.contains(&ws.id)
                && std::path::Path::new(&ws.path).is_dir()
        })
    }

    /// Hand one workspace operation to the git thread, with what it needs to know of the project.
    /// `then` says what follows a create: tell the window, start a conversation in the new root
    /// (D252), send the mission launches that wait for it (D252), or answer an agent's tool (D252).
    ///
    /// A create bound to a task or a mission that has a workspace makes no second worktree. It
    /// answers the bound one as if it were just made.
    fn workspace_job(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        op: git::worktree::Op,
        then: git::worktree::Then,
    ) {
        let owner = self.projects.project_of(project_id);
        let ctx = match self.worktree_context(owner) {
            Ok(ctx) => ctx,
            Err(error) => {
                self.workspace_failed(client, owner, then, error);
                return;
            }
        };
        if let git::worktree::Op::Create(spec) | git::worktree::Op::Provision(spec) = &op
            && let Some(binding) = spec.binding
            && let Some(bound) = self.bound_workspace(owner, binding)
        {
            let bound = bound.id;
            self.workspace_ready(client, owner, bound, then);
            return;
        }
        let root = ctx.main.clone();
        let removing = match &op {
            git::worktree::Op::Remove { workspace, .. } => Some(workspace.id),
            _ => None,
        };
        let reply = git::worktree::Reply {
            asker: self.host.mailbox(To::Client(client)),
            everyone: self.host.mailbox(To::Everyone),
            done: self.workspace_done.0.clone(),
            wake: self.host.voice(),
            asked: git::worktree::Asked {
                client,
                then,
                removing,
            },
        };
        if let Some(workspace) = removing {
            self.removing.insert(workspace);
        }
        self.git.submit(git::Job {
            project_id: owner,
            root,
            managed_repos: Vec::new(),
            repo: String::new(),
            request: git::Request::Workspace(Box::new((ctx, op, reply))),
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Say the project's workspaces again to every window, after a change.
    fn broadcast_workspaces(&self, client: ClientId, project_id: ProjectId) {
        let Ok(ctx) = self.worktree_context(project_id) else {
            return;
        };
        let root = ctx.main.clone();
        let everyone = self.host.mailbox(To::Everyone);
        let reply = git::worktree::Reply {
            asker: everyone.clone(),
            everyone: everyone.clone(),
            done: self.workspace_done.0.clone(),
            wake: self.host.voice(),
            asked: git::worktree::Asked {
                client,
                then: git::worktree::Then::Answer,
                removing: None,
            },
        };
        self.git.submit(git::Job {
            project_id,
            root,
            managed_repos: Vec::new(),
            repo: String::new(),
            request: git::Request::Workspace(Box::new((ctx, git::worktree::Op::List, reply))),
            reply_to: everyone,
        });
    }

    /// Drop a workspace's record and everything this host holds for its root: the git handle,
    /// the watches, the index. Its folder is git's business.
    fn workspace_gone(&mut self, client: ClientId, owner: ProjectId, workspace: ProjectId) {
        let replies = self.projects.drop_workspace(owner, workspace);
        self.answer(client, replies);
        self.git_forget(client, workspace);
        self.watchers
            .retain(|(_, watched), _| *watched != workspace);
        self.index.submit(crate::index::Job::Drop(workspace));
        self.host.send(
            To::Everyone,
            Message::WorkspaceRemoved {
                project_id: owner,
                workspace,
            },
        );
        self.broadcast_workspaces(client, owner);
    }

    /// Apply the outcomes the git thread left: record a new workspace, drop a removed one, or say
    /// the refusal.
    fn collect_workspaces(&mut self) {
        while let Ok(done) = self.workspace_done.1.try_recv() {
            let git::worktree::Done {
                project_id,
                asked,
                result,
            } = done;
            let git::worktree::Asked {
                client,
                then,
                removing,
            } = asked;
            if let Some(workspace) = removing {
                self.removing.remove(&workspace);
            }
            match result {
                Err(error) => self.workspace_failed(client, project_id, then, error),
                Ok(git::worktree::Change::Removed(workspace)) => {
                    self.workspace_gone(client, project_id, workspace);
                    if let git::worktree::Then::Removed(answer) = then {
                        let _ = answer.send(Ok(()));
                    }
                }
                Ok(git::worktree::Change::Created(record)) => {
                    // An adopt of a folder already recorded answers the record that is there.
                    let held = self
                        .projects
                        .record(project_id)
                        .is_some_and(|owner| owner.workspace(record.id).is_some());
                    let workspace = record.id;
                    if !held {
                        let replies = self.projects.add_workspace(project_id, record);
                        let refused = replies
                            .iter()
                            .any(|reply| matches!(reply.message(), Message::ProjectError { .. }));
                        self.answer(client, replies);
                        if refused {
                            // The window was told by the catalogue. A launch or a tool waits.
                            if matches!(
                                then,
                                git::worktree::Then::Launch(_) | git::worktree::Then::Tool(_)
                            ) {
                                self.workspace_failed(
                                    client,
                                    project_id,
                                    then,
                                    kubiq_proto::workspace::WorkspaceRefusal::Git(
                                        "the workspace could not be recorded".to_string(),
                                    ),
                                );
                            }
                            continue;
                        }
                    }
                    self.broadcast_workspaces(client, project_id);
                    self.workspace_ready(client, project_id, workspace, then);
                }
            }
        }
    }

    /// A workspace exists for what `then` waits on: tell the window, start the conversation in
    /// its root (D252), send the mission launches with it as their root (D252), or answer the tool
    /// (D252).
    fn workspace_ready(
        &mut self,
        client: ClientId,
        owner: ProjectId,
        workspace: ProjectId,
        then: git::worktree::Then,
    ) {
        match then {
            git::worktree::Then::Answer => self.host.send(
                To::Client(client),
                Message::WorkspaceCreated {
                    project_id: owner,
                    workspace,
                },
            ),
            git::worktree::Then::Start(start) => {
                self.host.send(
                    To::Client(client),
                    Message::WorkspaceCreated {
                        project_id: owner,
                        workspace,
                    },
                );
                let mut start = *start;
                if let Message::StartConversation { project_id, .. } = &mut start {
                    *project_id = workspace;
                }
                self.dispatch(client, start);
            }
            git::worktree::Then::Launch(binding) => {
                for waiter in self
                    .provisioning
                    .remove(&(owner, binding))
                    .unwrap_or_default()
                {
                    match waiter {
                        BoundWaiter::Launch(provision) => {
                            self.start_provisioned(*provision, workspace);
                        }
                        BoundWaiter::Tool(answer) => self.answer_tool(owner, workspace, answer),
                    }
                }
            }
            git::worktree::Then::Tool(answer) => self.answer_tool(owner, workspace, answer),
            // Only a remove carries it, and a remove makes no workspace.
            git::worktree::Then::Removed(_) => {}
        }
    }

    /// Answer an agent's `create_workspace` call with the record of `workspace` (D252).
    fn answer_tool(
        &self,
        owner: ProjectId,
        workspace: ProjectId,
        answer: flume::Sender<Result<kubiq_proto::workspace::WorkspaceRecord, String>>,
    ) {
        let record = self
            .projects
            .record(owner)
            .and_then(|record| record.workspace(workspace))
            .cloned()
            .ok_or_else(|| kubiq_proto::workspace::WorkspaceRefusal::NoSuchWorkspace.to_string());
        let _ = answer.send(record);
    }

    /// A workspace operation was refused: tell the window, or fail the launches or the tool call
    /// that waited for it.
    fn workspace_failed(
        &mut self,
        client: ClientId,
        owner: ProjectId,
        then: git::worktree::Then,
        error: kubiq_proto::workspace::WorkspaceRefusal,
    ) {
        match then {
            git::worktree::Then::Answer => self.workspace_refused(client, owner, None, error),
            git::worktree::Then::Start(start) => {
                let agent_id = match *start {
                    Message::StartConversation { agent_id, .. } => Some(agent_id),
                    _ => None,
                };
                self.workspace_refused(client, owner, agent_id, error);
            }
            git::worktree::Then::Launch(binding) => {
                for waiter in self
                    .provisioning
                    .remove(&(owner, binding))
                    .unwrap_or_default()
                {
                    match waiter {
                        BoundWaiter::Launch(provision) => {
                            self.provision_failed(*provision, error.to_string());
                        }
                        BoundWaiter::Tool(answer) => {
                            let _ = answer.send(Err(error.to_string()));
                        }
                    }
                }
            }
            git::worktree::Then::Tool(answer) => {
                let _ = answer.send(Err(error.to_string()));
            }
            git::worktree::Then::Removed(answer) => {
                let _ = answer.send(Err(error));
            }
        }
    }

    /// Place a mission launch in its workspace (D252): the one bound to the launch's binding, or a
    /// new one on its branch. Launches that need the same workspace while it is being made wait
    /// together, so one worktree is made, and an agent's bound `create_workspace` waits with them.
    /// A task's workspace branches from the mission's branch when the mission has a workspace,
    /// else from the main workspace's branch. A branch that exists is checked out, not refused
    /// ([`git::worktree::provision`]).
    fn provision(&mut self, provision: crate::mission::Provision) {
        let owner = self.projects.project_of(provision.launch.project);
        let binding = provision.binding;
        if let Some(bound) = self.bound_workspace(owner, binding) {
            let bound = bound.id;
            self.start_provisioned(provision, bound);
            return;
        }
        if let Some(waiting) = self.provisioning.get_mut(&(owner, binding)) {
            waiting.push(BoundWaiter::Launch(Box::new(provision)));
            return;
        }
        let base = match binding {
            kubiq_proto::workspace::WorkspaceBinding::Task(_) => self
                .bound_workspace(
                    owner,
                    kubiq_proto::workspace::WorkspaceBinding::Mission(provision.launch.mission),
                )
                .and_then(|ws| ws.branch.clone()),
            kubiq_proto::workspace::WorkspaceBinding::Mission(_) => None,
        };
        let spec = kubiq_proto::workspace::NewWorkspace {
            branch: kubiq_proto::workspace::BranchSpec::New {
                name: provision.branch.clone(),
                base,
            },
            binding: Some(binding),
            item: None,
        };
        let client = provision.client;
        self.provisioning.insert(
            (owner, binding),
            vec![BoundWaiter::Launch(Box::new(provision))],
        );
        self.workspace_job(
            client,
            owner,
            git::worktree::Op::Provision(spec),
            git::worktree::Then::Launch(binding),
        );
    }

    /// Start a mission's agent in its workspace. A launch the mission no longer waits for
    /// (abandoned, or its window gone) is dropped. The workspace stays.
    fn start_provisioned(&mut self, provision: crate::mission::Provision, root: ProjectId) {
        let mut launch = provision.launch;
        if !self.missions.lock().launch_pending(launch.id) {
            tracing::info!(launch = ?launch.id, "a provisioned launch is no longer wanted");
            return;
        }
        launch.root = Some(root);
        self.launch_mission_agent(provision.client, launch);
    }

    /// A mission launch whose workspace could not be made: the mission hears it as a failed
    /// launch.
    fn provision_failed(&mut self, provision: crate::mission::Provision, reason: String) {
        let live = self.live_set();
        let ctx = crate::mission::Ctx {
            live: &|a| live.contains(&a),
            client: Some(provision.client),
        };
        let effects = self.missions.lock().provision_failed(
            provision.launch.project,
            provision.launch.mission,
            provision.launch.id,
            reason,
            &ctx,
        );
        self.apply_effects(None, effects);
    }

    /// Whether a window holds this project, or this workspace's project.
    fn is_held(&self, project: ProjectId) -> bool {
        let owner = self.projects.project_of(project);
        self.held_projects
            .values()
            .flatten()
            .any(|held| self.projects.project_of(*held) == owner)
    }

    /// Answer the `kubiq-agents` calls the MCP listener left: what the host holds about each agent
    /// in the caller's scope. The caller's thread reads the processes and git, and applies the
    /// reach inside a project.
    fn collect_agents_asks(&mut self) {
        while let Ok(ask) = self.agents_asks.1.try_recv() {
            match ask {
                crate::mcp::AgentsAsk::Rows {
                    caller,
                    project,
                    everywhere,
                    answer,
                } => {
                    let rows = self.agent_rows(project, everywhere);
                    let can_start = caller.map(|it| self.can_start(it)).unwrap_or_default();
                    let _ = answer.send(crate::mcp::agents::Listing { rows, can_start });
                }
                crate::mcp::AgentsAsk::Act {
                    caller,
                    act,
                    answer,
                } => {
                    let _ = answer.send(self.agent_act(caller, act));
                }
                crate::mcp::AgentsAsk::Enter {
                    caller,
                    named,
                    answer,
                } => {
                    let _ = answer.send(self.enter_project(caller, named));
                }
                crate::mcp::AgentsAsk::Projects { answer } => {
                    let _ = answer.send(self.project_rows());
                }
            }
        }
    }

    /// Every agent of `project`, and with `everywhere` those of each other project that a window
    /// holds. A pane that runs a harness is one.
    fn agent_rows(&self, project: ProjectId, everywhere: bool) -> Vec<crate::mcp::AgentRow> {
        use crate::mcp::agents::{AgentRow, Kind};
        let home = self.projects.project_of(project);
        let in_scope = |id: ProjectId| {
            let owner = self.projects.project_of(id);
            owner == home || (everywhere && self.is_held(owner))
        };
        let project_name = |id: ProjectId| {
            self.projects
                .owner_record(id)
                .map(|record| record.name.clone())
                .unwrap_or_default()
        };
        let mut work = self.work.lock();
        let mut tasks: HashMap<ProjectId, Vec<kubiq_proto::work::TaskRecord>> = HashMap::new();
        let mut rows = Vec::new();
        for (agent_id, (_, project_id)) in &self.conversation_owners {
            if !in_scope(*project_id) {
                continue;
            }
            let Some(agent) = work.live_agent_mut(*project_id, *agent_id).cloned() else {
                continue;
            };
            let task = agent.task.and_then(|id| {
                tasks
                    .entry(*project_id)
                    .or_insert_with(|| work.tasks(*project_id).1)
                    .iter()
                    .find(|task| task.id == id)
                    .map(|task| (task.id, task.title.clone(), task.status))
            });
            let pending = self.pending_conversations.get(agent_id);
            let live = self.conversations.get(agent_id);
            let facts = self.agents.mcp_agents().facts(&agent_id.to_string());
            rows.push(AgentRow {
                id: agent_id.to_string(),
                kind: Kind::Chat,
                handle: agent.name,
                title: agent.title,
                summary: agent.summary,
                project: self.projects.project_of(*project_id),
                project_name: project_name(*project_id),
                parent: agent.parent.map(|parent| parent.to_string()),
                task,
                mission: facts.as_ref().and_then(|facts| facts.mission),
                definition: agent.definition,
                harness: agent.harness,
                account: Some(agent.account).filter(|account| !account.is_empty()),
                model: pending.and_then(|row| row.chosen_model.clone()),
                thinking: pending.and_then(|row| row.chosen_thinking.clone()),
                mode: pending.and_then(|row| row.chosen_mode.clone()),
                mcps: pending.map(|row| row.mcps.clone()).unwrap_or_default(),
                skills: pending.map(|row| row.skills.clone()).unwrap_or_default(),
                policies: pending.map(|row| row.policies.clone()).unwrap_or_default(),
                cwd: pending
                    .map(|row| row.cwd.display().to_string())
                    .unwrap_or_default(),
                workspace: facts.map(|facts| facts.project.workspace),
                session: live
                    .and_then(|it| it.session_id())
                    .or_else(|| pending.and_then(|row| row.resume.clone())),
                live: live.is_some_and(|it| !it.ended()),
                busy: live.is_some_and(|it| it.busy()),
                needs_permission: live.is_some_and(|it| it.needs_permission()),
                asks: self.asks.waits_for(*agent_id),
                // A dialog registered inside a turn is not on screen until the turn ends.
                armed: self.armed.waits_for(*agent_id),
                pid: live.filter(|it| !it.ended()).and_then(|it| it.pid()),
                digest: self.digests.get(agent_id).cloned(),
            });
        }
        drop(work);
        for (pane_id, handle) in &self.pane_handles {
            let Some(root) = self.pane_projects.get(pane_id).copied() else {
                continue;
            };
            if !in_scope(root) {
                continue;
            }
            let Some(facts) = self.agents.mcp_agents().facts(&pane_id.to_string()) else {
                continue;
            };
            let pane = self.panes.get(pane_id);
            rows.push(AgentRow {
                id: pane_id.to_string(),
                kind: Kind::Terminal,
                handle: handle.clone(),
                title: None,
                summary: None,
                project: self.projects.project_of(root),
                project_name: project_name(root),
                parent: None,
                task: None,
                mission: facts.mission,
                definition: None,
                harness: facts.harness,
                account: facts.account,
                model: facts.model,
                thinking: None,
                mode: facts.mode,
                mcps: Vec::new(),
                skills: Vec::new(),
                policies: Vec::new(),
                cwd: facts.cwd,
                workspace: Some(facts.project.workspace),
                session: facts.session,
                live: pane.is_some(),
                busy: false,
                needs_permission: false,
                asks: false,
                armed: false,
                pid: pane.and_then(|pane| pane.pid()),
                digest: None,
            });
        }
        rows.sort_by(|a, b| (&a.project_name, &a.handle).cmp(&(&b.project_name, &b.handle)));
        rows
    }

    /// Answer the agents' workspace tools (D252) the MCP listener left: a listing gets what the
    /// git read needs and runs on the caller's thread, and a create runs as a window's does.
    fn collect_workspace_asks(&mut self) {
        while let Ok(ask) = self.workspace_asks.1.try_recv() {
            match ask {
                crate::mcp::WorkspaceAsk::List { project, answer } => {
                    let owner = self.projects.project_of(project);
                    let _ = answer.send(
                        self.worktree_context(owner)
                            .map_err(|error| error.to_string()),
                    );
                }
                crate::mcp::WorkspaceAsk::Create {
                    project,
                    spec,
                    answer,
                } => {
                    let owner = self.projects.project_of(project);
                    if let Some(
                        kubiq_proto::workspace::WorkspaceBinding::Task(task)
                        | kubiq_proto::workspace::WorkspaceBinding::Mission(task),
                    ) = spec.binding
                    {
                        let (_, tasks) = self.work.lock().tasks(owner);
                        if !tasks.iter().any(|t| t.id == task) {
                            let _ = answer
                                .send(Err(format!("there is no task {task} in this project")));
                            continue;
                        }
                    }
                    // A bound create waits with the mission launches for the same binding, so the
                    // tool and a provision make one worktree between them.
                    let Some(binding) = spec.binding else {
                        self.workspace_job(
                            kubiq_proto::bus::HOST_VOICE,
                            owner,
                            git::worktree::Op::Create(spec),
                            git::worktree::Then::Tool(answer),
                        );
                        continue;
                    };
                    if let Some(bound) = self.bound_workspace(owner, binding) {
                        let bound = bound.id;
                        self.answer_tool(owner, bound, answer);
                        continue;
                    }
                    if let Some(waiting) = self.provisioning.get_mut(&(owner, binding)) {
                        waiting.push(BoundWaiter::Tool(answer));
                        continue;
                    }
                    self.provisioning
                        .insert((owner, binding), vec![BoundWaiter::Tool(answer)]);
                    self.workspace_job(
                        kubiq_proto::bus::HOST_VOICE,
                        owner,
                        git::worktree::Op::Create(spec),
                        git::worktree::Then::Launch(binding),
                    );
                }
            }
        }
    }

    /// Answer the verbs of the project providers ([`crate::tasksrc::projects`]): what they need of
    /// the catalogue, the git worker and the missions.
    fn collect_provider_asks(&mut self) {
        use crate::tasksrc::projects::asks::Ask;
        use kubiq_proto::workspace::WorkspaceRefusal;
        while let Ok(ask) = self.provider_asks.1.try_recv() {
            match ask {
                Ask::Bind {
                    project,
                    workspace,
                    binding,
                    item,
                    answer,
                } => {
                    let _ = answer.send(self.bind_workspace(project, workspace, binding, item));
                }
                Ask::Remove {
                    project,
                    workspace,
                    branch,
                    answer,
                } => {
                    let owner = self.projects.project_of(project);
                    let live = self.live_in(workspace);
                    let record = self
                        .projects
                        .record(owner)
                        .and_then(|record| record.workspace(workspace))
                        .cloned();
                    let refusal = match record {
                        None => WorkspaceRefusal::NoSuchWorkspace,
                        Some(_) if live > 0 => WorkspaceRefusal::Live(live),
                        Some(record) => {
                            self.workspace_job(
                                kubiq_proto::bus::HOST_VOICE,
                                owner,
                                git::worktree::Op::Remove {
                                    workspace: record,
                                    branch,
                                    discard_changes: false,
                                },
                                git::worktree::Then::Removed(answer),
                            );
                            continue;
                        }
                    };
                    let _ = answer.send(Err(refusal));
                }
                Ask::Mission {
                    client,
                    project,
                    mission,
                    plan,
                    workspace,
                    answer,
                } => {
                    let live = self.live_set();
                    let ctx = crate::mission::Ctx {
                        live: &|a| live.contains(&a),
                        // The planner starts in the window that asked. With no window, none does.
                        client: plan.then_some(client),
                    };
                    let mut effects = self.missions.lock().create(project, *mission, None, &ctx);
                    if !plan {
                        // The complaint about the planner that nobody wanted.
                        effects.replies.retain(|reply| {
                            !matches!(reply.message(), Message::MissionError { .. })
                        });
                    }
                    let made = effects
                        .replies
                        .iter()
                        .find_map(|reply| match reply.message() {
                            Message::TaskCreated { task, .. } => Some(task.id),
                            _ => None,
                        });
                    // Before the launches go out: a launch that needs the mission's workspace
                    // finds this one and makes no other.
                    if let (Some(mission), Some(workspace)) = (made, workspace)
                        && let Err(why) = self.bind_mission(project, workspace, mission)
                    {
                        tracing::warn!("a new mission did not get its workspace: {why}");
                    }
                    self.apply_effects(Some(client), effects);
                    if let Some(mission) = made {
                        self.missions.lock().note_client(project, mission, client);
                    }
                    let _ = answer.send(made.ok_or_else(|| "the mission was refused".to_string()));
                }
                Ask::Complete {
                    client,
                    project,
                    mission,
                    answer,
                } => {
                    self.mission_job(client, project, Some(mission), |missions, ctx| {
                        missions.control(
                            project,
                            mission,
                            kubiq_proto::mission::MissionAction::Complete,
                            ctx,
                        )
                    });
                    let done = self.work.lock().tasks(project).1.iter().any(|task| {
                        task.id == mission && task.status == kubiq_proto::work::Status::Done
                    });
                    let _ = answer.send(if done {
                        Ok(())
                    } else {
                        Err("the mission cannot be completed now".to_string())
                    });
                }
            }
        }
    }

    /// Write on a linked workspace which item it is for, and which mission when there is one.
    fn bind_workspace(
        &mut self,
        project: ProjectId,
        workspace: ProjectId,
        binding: Option<kubiq_proto::workspace::WorkspaceBinding>,
        item: kubiq_proto::providers::ItemRef,
    ) -> Result<(), String> {
        self.change_workspace(project, workspace, |record| {
            record.binding = binding.or(record.binding);
            record.item = Some(item);
        })
    }

    fn bind_mission(
        &mut self,
        project: ProjectId,
        workspace: ProjectId,
        mission: kubiq_proto::ids::TaskId,
    ) -> Result<(), String> {
        self.change_workspace(project, workspace, |record| {
            record.binding = Some(kubiq_proto::workspace::WorkspaceBinding::Mission(mission));
        })
    }

    fn change_workspace(
        &mut self,
        project: ProjectId,
        workspace: ProjectId,
        change: impl FnOnce(&mut kubiq_proto::workspace::WorkspaceRecord),
    ) -> Result<(), String> {
        let owner = self.projects.project_of(project);
        let mut record = self
            .projects
            .record(owner)
            .and_then(|record| record.workspace(workspace))
            .cloned()
            .ok_or_else(|| kubiq_proto::workspace::WorkspaceRefusal::NoSuchWorkspace.to_string())?;
        let before = record.clone();
        change(&mut record);
        if record == before {
            return Ok(());
        }
        let replies = self.projects.add_workspace(owner, record);
        let refused = replies.iter().find_map(|reply| match reply.message() {
            Message::ProjectError { error, .. } => Some(error.clone()),
            _ => None,
        });
        self.answer(kubiq_proto::bus::HOST_VOICE, replies);
        self.broadcast_workspaces(kubiq_proto::bus::HOST_VOICE, owner);
        refused.map_or(Ok(()), Err)
    }

    /// Whether any window watches this project.
    fn is_watched(&self, project_id: ProjectId) -> bool {
        self.watchers
            .keys()
            .any(|(_, watched)| *watched == project_id)
    }

    /// Release the git handles of every project whose grace period has ended and that is still
    /// unwatched. Runs every turn of the run loop and only queues a job, so it never blocks.
    fn release_idle_git(&mut self) {
        for project_id in self.git_releases.take_due(Instant::now()) {
            if self.is_watched(project_id) {
                continue;
            }
            self.git.submit(git::Job {
                project_id,
                root: PathBuf::new(),
                managed_repos: Vec::new(),
                repo: String::new(),
                request: git::Request::Release,
                reply_to: self.host.mailbox(To::Client(kubiq_proto::bus::HOST_VOICE)),
            });
        }
    }

    fn git_forget(&mut self, client: ClientId, project_id: ProjectId) {
        // Forgetting is the immediate release, so no later one is wanted.
        self.git_releases.cancel(project_id);
        self.git.submit(git::Job {
            project_id,
            root: PathBuf::new(),
            // Forgetting drops a cached handle and reads nothing, so there is no set to carry.
            managed_repos: Vec::new(),
            repo: String::new(),
            request: git::Request::Forget,
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// Start watching a project a window just opened, replacing whatever that window watched
    /// before. A watch that will not start is logged and nothing else: the project is simply not
    /// live, and every other answer still works.
    fn watch_project(&mut self, client: ClientId, project_id: ProjectId) {
        // Opening a project is the moment its runner targets are worth knowing, so the first ask
        // for its tools already has them.
        self.scan_runners(project_id);
        // A window shows one project at a time and there is no `CloseProject`, so opening the next
        // one is the only signal that the previous watch is unwanted.
        let left: Vec<ProjectId> = self
            .watchers
            .keys()
            .filter(|(owner, watched)| *owner == client && *watched != project_id)
            .map(|(_, watched)| *watched)
            .collect();
        self.watchers
            .retain(|(owner, watched), _| *owner != client || *watched == project_id);
        // What this window left may now be watched by nobody. Its git handles go after a grace
        // period, so switching back and forth does not close and reopen them.
        for gone in left {
            if !self.is_watched(gone) {
                self.git_releases.arm(gone, Instant::now());
            }
        }
        self.git_releases.cancel(project_id);
        if self.watchers.contains_key(&(client, project_id)) {
            return;
        }

        let Some(record) = self.projects.record(project_id) else {
            return;
        };
        let mut excludes = self.settings.host().search_excludes;
        excludes.extend(record.search_excludes.iter().cloned());
        let root = PathBuf::from(&record.path);

        // The index is built when a project opens, not at boot: an index for a project nobody
        // has open is work nobody asked for. A second open finds it already there, and a level of
        // `none` builds nothing — the watch below still runs, because what a level decides is
        // what is kept and not what is noticed.
        let level = self.index_level(project_id);
        if level.keeps_text() {
            self.index.submit(crate::index::Job::Build {
                project_id,
                root: root.clone(),
                home: self.projects.index_dir(project_id),
                excludes: excludes.clone(),
                symbols: level.keeps_symbols(),
            });
        }

        match watch::start(watch::Job {
            project_id,
            root,
            excludes,
            // The watcher's own batches reach the index directly. The push to the interface goes
            // out on the mailbox below and the coordinator never sees it, so it cannot forward
            // what it is not given.
            index: Some(self.index.sender()),
            reply_to: self.host.mailbox(To::Client(client)),
        }) {
            Ok(watcher) => {
                self.watchers.insert((client, project_id), watcher);
            }
            Err(error) => {
                tracing::warn!(project = %project_id, %error, "no filesystem watch for this project");
            }
        }
    }

    /// The indexing level this project actually gets: its own override, or the application-wide
    /// default when it has none.
    ///
    /// The one place the question is answered, so what the settings dialog promises and what the
    /// index thread does can never come apart.
    fn index_level(&self, project_id: ProjectId) -> IndexLevel {
        self.projects
            .record(project_id)
            .and_then(|record| record.index)
            .unwrap_or_else(|| self.settings.host().index_level)
    }

    /// Make this project's index match its level, now.
    ///
    /// Called when a level could have moved — the project's own override changed, or the
    /// application default did. Building an index that already exists is a no-op on the index
    /// thread, and dropping one that was never built is too, so this is safe to call whenever the
    /// answer might have changed rather than only when it did.
    fn settle_index(&mut self, project_id: ProjectId) {
        let level = self.index_level(project_id);
        if !level.keeps_text() {
            self.index.submit(crate::index::Job::Drop(project_id));
            return;
        }
        let Some(record) = self.projects.record(project_id) else {
            return;
        };
        let mut excludes = self.settings.host().search_excludes;
        excludes.extend(record.search_excludes.iter().cloned());
        self.index.submit(crate::index::Job::Build {
            project_id,
            root: PathBuf::from(&record.path),
            home: self.projects.index_dir(project_id),
            excludes,
            symbols: level.keeps_symbols(),
        });
    }

    /// File an SSH profile's passphrase or password, and stamp the flag that says there is one.
    ///
    /// Refused rather than filed for a profile that is not there or whose auth method reads no
    /// secret: material stored against a profile that will never ask for it is a leak with no
    /// user-visible way back to it. The flag and the secret move together, so a row on screen
    /// never claims a secret the store does not hold.
    fn set_ssh_secret(&self, profile_id: SshProfileId, secret: Secret) -> Vec<Reply> {
        // What the record says is checked before whether the keychain works, so the refusal names
        // the specific thing that is wrong: a profile that holds no secret is refused the same way
        // on a machine with no secret service as on one with.
        if let Err(reason) = self.ssh_profile_takes_secret(profile_id) {
            return vec![settings_error(reason)];
        }
        if secret.expose().trim().is_empty() {
            return vec![settings_error("that secret is blank".to_string())];
        }
        let store = self.connectors.store();
        if let Err(reason) = store.usable() {
            return vec![settings_error(reason)];
        }
        if let Err(reason) = store.set_ssh_secret(profile_id, secret.expose()) {
            return vec![settings_error(reason)];
        }
        self.stamp_ssh_flag(profile_id, true)
    }

    /// Forget an SSH profile's stored secret, leaving the profile itself alone.
    fn clear_ssh_secret(&self, profile_id: SshProfileId) -> Vec<Reply> {
        if let Err(reason) = self.ssh_profile_takes_secret(profile_id) {
            return vec![settings_error(reason)];
        }
        let store = self.connectors.store();
        if let Err(reason) = store.usable() {
            return vec![settings_error(reason)];
        }
        if let Err(reason) = store.clear_ssh_secret(profile_id) {
            return vec![settings_error(reason)];
        }
        self.stamp_ssh_flag(profile_id, false)
    }

    /// That the profile exists and can hold a secret at all.
    fn ssh_profile_takes_secret(&self, profile_id: SshProfileId) -> Result<(), String> {
        match self
            .settings
            .host()
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
        {
            None => Err("no such ssh profile".to_string()),
            Some(profile) if !profile.auth.takes_secret() => {
                Err("that profile's auth method holds no secret".to_string())
            }
            Some(_) => Ok(()),
        }
    }

    /// Write one profile's host-derived flag, and answer with the whole record — the interface
    /// draws the flag and is never sent the material it stands for.
    fn stamp_ssh_flag(&self, profile_id: SshProfileId, filed: bool) -> Vec<Reply> {
        match self.settings.update_host(|host| {
            if let Some(profile) = host
                .ssh_profiles
                .iter_mut()
                .find(|profile| profile.id == profile_id)
            {
                profile.auth.set_has_secret(filed);
            }
        }) {
            Err(reason) => vec![settings_error(reason)],
            Ok(host) => vec![host_settings(&host)],
        }
    }

    /// Reconcile the ssh profiles the interface just wrote against what the secret store holds.
    ///
    /// Two directions, and the interface is authoritative for neither: material nothing names any
    /// more is deleted, and every remaining flag is re-stamped from the store rather than believed
    /// from the blob. Answers nothing when nothing moved — the common case is a settings write
    /// that never touched a profile.
    fn reconcile_ssh_secrets(&self, before: &[SshProfile]) -> Vec<Reply> {
        let store = self.connectors.store();
        let host = self.settings.host();
        for profile_id in crate::settings::stale_ssh_secrets(before, &host.ssh_profiles) {
            if store.has_ssh_secret(profile_id)
                && let Err(reason) = store.clear_ssh_secret(profile_id)
            {
                tracing::warn!("an ssh profile's secret was not deleted: {reason}");
            }
        }
        let restamp: Vec<(SshProfileId, bool)> = host
            .ssh_profiles
            .iter()
            .filter_map(|profile| {
                let filed = store.has_ssh_secret(profile.id);
                (profile.auth.has_secret() != filed).then_some((profile.id, filed))
            })
            .collect();
        if restamp.is_empty() {
            return Vec::new();
        }
        match self.settings.update_host(|host| {
            for profile in &mut host.ssh_profiles {
                if let Some((_, filed)) = restamp.iter().find(|(id, _)| *id == profile.id) {
                    profile.auth.set_has_secret(*filed);
                }
            }
        }) {
            Err(reason) => vec![settings_error(reason)],
            Ok(host) => vec![host_settings(&host)],
        }
    }

    /// Rebuild the held backend from what is now on disk.
    ///
    /// Called after every write to the provider records, because each of them changes what the
    /// selected provider *is*: an edit moves its model, its endpoint or its key, and a delete
    /// switches assistance off, since a setting cannot point at a record that is gone.
    /// Unconditional, unlike the `SetSettings` path that compares first — a provider write is a
    /// deliberate act on the exact thing the backend was built from.
    fn resettle_assist(&mut self) {
        let host = self.settings.host();
        self.assist = assist::select(&host.assist, &host.ai_providers, &self.ai_providers);
    }

    /// Answer one [`Message::Suggest`].
    ///
    /// Generation blocks — an FFI hop into a model, or an HTTP round trip — so it happens on a
    /// one-off named thread holding a mailbox, the same shape model discovery uses: the
    /// coordinator must keep answering every other window while a model writes a sentence. The
    /// repository read happens there too, for the reason the whole git family has its own thread:
    /// a status walk is seconds on a large tree, and seconds here stall every pane's keystrokes.
    ///
    /// The text is forwarded as it arrives, as [`Message::SuggestChunk`], and then whole as the
    /// [`Message::Suggestion`] that ends the id. A backend that cannot stream sends one chunk and
    /// then the same text, so the interface reads one shape either way.
    fn suggest_job(&mut self, client: ClientId, suggest_id: SuggestId, subject: SuggestSubject) {
        // Reap suggestions that are over — the flag means both "cancelled" and "finished", set by
        // the worker on its way out. This is the one place `active_suggests` gains an entry, so it
        // is the one place that drops stale ones.
        self.active_suggests
            .retain(|_, over| !over.load(Ordering::Relaxed));

        let mailbox = self.host.mailbox(To::Client(client));
        let fail = |error: String| {
            mailbox.send(Message::SuggestError { suggest_id, error });
        };

        // Which backend answers, and what it reads. Both are settled here because the catalogue
        // and the settings live on this thread; the material itself is gathered by the worker.
        //
        // A check is the one subject that names its own backend instead of using the held one: a
        // user checking a key they have just typed is asking about *that* provider, not about
        // whichever one the setting points at. It is built for this one request and dropped with
        // it, which is why `self.assist` is left alone.
        let (backend, root, held) = match &subject {
            SuggestSubject::CommitMessage { project_id } => {
                match self.projects.record(*project_id) {
                    Some(record) => (self.assist.clone(), Some(PathBuf::from(&record.path)), None),
                    None => return fail("that project is not in the catalogue".to_string()),
                }
            }
            SuggestSubject::ProviderCheck { provider_id, .. } => {
                let host = self.settings.host();
                let named = AssistProvider::Api {
                    provider_id: *provider_id,
                };
                (
                    assist::select(&named, &host.ai_providers, &self.ai_providers),
                    None,
                    None,
                )
            }
            // The material is a task's description, which is in the work store on this thread —
            // so it is read here and carried, rather than handing the worker the store's lock.
            SuggestSubject::TaskTitle {
                project_id,
                task_id,
            } => {
                if self.projects.record(*project_id).is_none() {
                    return fail("that project is not in the catalogue".to_string());
                }
                let (_, tasks) = self.work.lock().tasks(*project_id);
                let Some(task) = tasks.into_iter().find(|task| task.id == *task_id) else {
                    return fail("no such task".to_string());
                };
                (self.assist.clone(), None, Some(task.description))
            }
        };

        if let Some(unavailable) = backend.availability() {
            return fail(assist::unavailable_message(&unavailable));
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.active_suggests.insert(suggest_id, cancel.clone());

        thread::Builder::new()
            .name(format!("suggest-{suggest_id}"))
            .spawn(move || {
                let chunks = mailbox.clone();
                let answer =
                    gather(&subject, root.as_deref(), held, &*backend).and_then(|request| {
                        // A deadline, because nothing below can be interrupted from here: a model
                        // that hangs would otherwise leave the window waiting forever, and a
                        // mechanical name is better than a control that never comes back. The
                        // generation itself runs on one more thread only so this one can stop waiting
                        // for it — and it holds the mailbox, so chunks reach the window while this
                        // thread is still inside `recv_timeout`.
                        let (done, waiting) = std::sync::mpsc::channel();
                        let stop = cancel.clone();
                        thread::Builder::new()
                            .name(format!("suggest-run-{suggest_id}"))
                            .spawn(move || {
                                let mut sink = |text: &str| {
                                    // Two reasons to stop, and both mean the same thing to a
                                    // backend: the suggestion was given up on, or the window that
                                    // asked for it has gone and `send` says so.
                                    if stop.load(Ordering::Relaxed) {
                                        return false;
                                    }
                                    chunks.send(Message::SuggestChunk {
                                        suggest_id,
                                        text: text.to_string(),
                                    })
                                };
                                let _ = done.send(backend.stream(request, &mut sink));
                            })
                            .map_err(|error| format!("assist thread: {error}"))?;
                        waiting
                            .recv_timeout(SUGGEST_DEADLINE)
                            .unwrap_or_else(|_| Err("the model did not answer in time".to_string()))
                    });

                // Cancelled: the answer is dropped rather than forwarded. Setting the flag here
                // as well is what marks this suggestion over, for the reaping above.
                if !cancel.swap(true, Ordering::Relaxed) {
                    mailbox.send(match answer {
                        Ok(text) => Message::Suggestion {
                            suggest_id,
                            text: text.trim().to_string(),
                        },
                        Err(error) => Message::SuggestError { suggest_id, error },
                    });
                }
            })
            .ok();
    }

    fn search_job(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        search_id: SearchId,
        query: kubiq_proto::search::Query,
        filter: kubiq_proto::search::Filter,
    ) {
        // Reap searches that have finished — the flag also means "this search is over", set by
        // the worker itself. This is the one place `active_searches` gains an entry, so it is the
        // one place that needs to drop stale ones.
        self.active_searches
            .retain(|_, (_, over)| !over.load(Ordering::Relaxed));

        let Some(record) = self.projects.record(project_id) else {
            self.host.send(
                To::Client(client),
                Message::SearchError {
                    project_id,
                    search_id,
                    error: kubiq_proto::search::SearchError::Root,
                },
            );
            return;
        };

        // The application-wide excludes and this project's own, merged here because this is the
        // one place holding both `Settings` and the project record.
        let host_settings = self.settings.host();
        let mut excludes = host_settings.search_excludes;
        excludes.extend(record.search_excludes.iter().cloned());

        // Cancel any active search for this project.
        if let Some((superseded, cancel)) = self.active_searches.remove(&project_id) {
            cancel.store(true, Ordering::Relaxed);
            tracing::info!(
                search = %superseded,
                by = %search_id,
                project = %project_id,
                "search superseded"
            );
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.active_searches
            .insert(project_id, (search_id, cancel.clone()));

        self.search.submit(search::Job {
            project_id,
            search_id,
            root: PathBuf::from(&record.path),
            query,
            filter,
            excludes,
            fallbacks: host_settings.search_fallbacks,
            // Absent until the project's index has been built, and absent for good when its
            // level says to keep none. Either way the worker walks.
            index: self.index.reader(project_id),
            cancel,
            reply_to: self.host.mailbox(To::Client(client)),
        });
    }

    /// What a nav request about `project_id` reads: its folder, the application-wide excludes
    /// merged with its own, and its index and symbol table when it keeps them. `None` for a
    /// project the catalogue does not hold. The window's requests and the agents' `kubiq-nav`
    /// calls both resolve it here.
    fn nav_scope(&self, project_id: ProjectId) -> Option<crate::nav::Scope> {
        let record = self.projects.record(project_id)?;
        // From memory: the settings file is not read and parsed per request.
        let mut excludes = self.settings.host_shared().search_excludes.clone();
        excludes.extend(record.search_excludes.iter().cloned());
        Some(crate::nav::Scope {
            root: PathBuf::from(&record.path),
            excludes,
            index: self.index.reader(project_id),
            table: self.index.symbols(project_id),
        })
    }

    /// Drop the nav requests that are over. The worker sets the flag when it finishes, so this
    /// runs every turn of the run loop and an entry goes away at the next turn after its answer.
    fn reap_navs(&mut self) {
        self.active_navs
            .retain(|_, nav| !nav.cancel.load(Ordering::Relaxed));
    }

    /// Answer what the spaces ask of the catalogue. Nothing here waits for them.
    fn collect_spaces_asks(&mut self) {
        use crate::spaces::{Place, SpacesAsk};
        while let Ok(ask) = self.spaces_asks.try_recv() {
            match ask {
                SpacesAsk::Projects(answer) => {
                    let _ = answer.send(self.projects.list());
                }
                SpacesAsk::Place {
                    project,
                    cwd,
                    key,
                    answer,
                } => {
                    let owner = self.projects.project_of(project);
                    let root = match cwd {
                        Some(cwd) => self
                            .projects
                            .root_holding(owner, std::path::Path::new(&cwd)),
                        None => project,
                    };
                    let window = key.and_then(|key| self.window_of(&key));
                    let place = self.projects.record(root).map(|record| Place {
                        window,
                        owner,
                        root,
                        // The folder of a project on a drone is not on this machine.
                        folder: (record.runs_on.is_none()).then(|| PathBuf::from(&record.path)),
                    });
                    let _ = answer.send(place);
                }
                SpacesAsk::Facts { project, answer } => {
                    let _ = answer.send(self.project_facts(project));
                }
                SpacesAsk::Show {
                    key,
                    path,
                    project,
                    answer,
                } => {
                    let client = self.window_of(&key);
                    if let Some(client) = client {
                        let show = kubiq_proto::spaces::SpacesEvent::Show { path, project };
                        self.host
                            .send(To::Client(client), Message::SpacesEvent(show));
                    }
                    let _ = answer.send(client.is_some());
                }
                SpacesAsk::OfferSetup {
                    project,
                    open,
                    start,
                    answer,
                } => {
                    let offer = self.space_root(project, &open).and_then(|_| {
                        let fallback = self.settings.host().default_agent.map(|it| it.agent_type);
                        let owner = self.projects.project_of(project);
                        let local = self.local_agents(owner);
                        let known = self.agents.space_definitions(owner, local.as_deref());
                        self.agents.offer_for_space(owner, &known, &start, fallback)
                    });
                    let _ = answer.send(offer);
                }
                SpacesAsk::MarkSetup {
                    project,
                    start,
                    setup,
                    answer,
                } => {
                    let run = self.space_run(project, &start, &setup);
                    let _ = answer.send(run.map(|run| run.mark));
                }
                SpacesAsk::StartAgent(new, answer) => {
                    let _ = answer.send(self.start_space_agent(*new));
                }
                SpacesAsk::TellAgent {
                    project,
                    agent,
                    text,
                    answer,
                } => {
                    let _ = answer.send(self.tell_agent(project, agent, text));
                }
                SpacesAsk::Conversation {
                    project,
                    key,
                    answer,
                } => {
                    let agent = key.parse::<AgentId>().ok();
                    let _ = answer.send(agent.filter(|id| self.hears_spaces(project, *id)));
                }
                SpacesAsk::DropEvents { agent, path } => {
                    self.doc_queue.drop_space_events(agent, Some(&path));
                }
                SpacesAsk::EndAgents(agents) => {
                    for agent in agents {
                        self.end_space_agent(agent);
                    }
                }
            }
        }
    }

    /// The window that shows the agent with this key (`AgentFacts::key`).
    fn window_of(&self, key: &str) -> Option<ClientId> {
        let agent = key.parse::<AgentId>().ok();
        let pane = key.parse::<PaneId>().ok();
        agent
            .and_then(|id| self.conversation_owners.get(&id).map(|o| o.0))
            .or_else(|| self.owners.get(&pane?).copied())
    }

    /// The root of `project` that the window holds in front, on this machine.
    fn space_root(&self, project: ProjectId, open: &[ProjectId]) -> Result<ProjectId, String> {
        let owner = self.projects.project_of(project);
        let held = open.iter().copied();
        let root = held
            .filter(|root| self.projects.project_of(*root) == owner)
            .find_map(|root| self.projects.record(root).map(|it| (root, it)));
        let (root, record) = root.ok_or("the window does not show this project.")?;
        match record.runs_on.is_some() {
            true => Err("the project is on another machine.".into()),
            false => Ok(root),
        }
    }

    /// How an agent of a space runs with what the user selected.
    fn space_run(
        &self,
        project: ProjectId,
        start: &kubiq_spaces::agent_runs::Start,
        setup: &kubiq_spaces::proto::Setup,
    ) -> Result<crate::agent::SpaceRun, String> {
        let owner = self.projects.project_of(project);
        let local = self.local_agents(owner);
        let known = self.agents.space_definitions(owner, local.as_deref());
        self.agents.answer_for_space(owner, &known, start, setup)
    }

    /// Start an agent for a space, as the window that shows the space would do it. The error is a
    /// sentence for the script, so it holds nothing out of the harness.
    fn start_space_agent(
        &mut self,
        new: crate::spaces::agent_runs::NewAgent,
    ) -> Result<(), String> {
        let (client, agent_id) = (new.client, new.agent);
        // Its last words can come after its end.
        if !self.spaces.serves(client) {
            return Err("the window closed.".into());
        }
        let root = self.space_root(new.project, &new.open)?;
        let run = self.space_run(new.project, &new.start, &new.setup)?;
        let bare = new.setup.definition.is_none();
        if run.mark != new.mark {
            return Err("the agent definition changed.".into());
        }
        let headless = new.ear.headless;
        self.spaces.shared().ears.lock().insert(agent_id, new.ear);
        // First, so the window knows what to do with the agent when it hears of it.
        let event = kubiq_proto::spaces::SpacesEvent::Agent {
            agent: agent_id,
            headless,
        };
        self.host
            .send(To::Client(client), Message::SpacesEvent(event));
        self.dispatch(
            client,
            Message::StartConversation {
                agent_id,
                project_id: root,
                session_id: new.session,
                rel_path: None,
                agent_type: run.agent_type,
                account: run.account,
                definition: new.setup.definition,
                model: run.model,
                thinking: run.thinking,
                mode: run.mode,
                mcps: new.setup.mcps,
                skills: Vec::new(),
                spawned_by: None,
                grants: Vec::new(),
                policies: Vec::new(),
                remote: None,
                workspace: None,
                system_prompt: None,
            },
        );
        // `reap_space_agents` cleans up after a start that failed.
        let failed = "the agent did not start. Kubiq shows why.";
        let Some(pending) = self.pending_conversations.get_mut(&agent_id) else {
            return Err(failed.into());
        };
        // The user saw no definition, so none adds something.
        pending.bare = bare;
        self.remember_conversation(agent_id);
        self.rename_conversation(client, agent_id, new.title);
        let text = new.text;
        self.dispatch(client, Message::PromptAgent { agent_id, text });
        match self.conversations.contains_key(&agent_id) {
            true => Ok(()),
            false => Err(failed.into()),
        }
    }

    /// Give a running agent a text of a space, or stop its turn. It starts no harness, and it closes
    /// no dialog that waits for the user.
    fn tell_agent(
        &mut self,
        project: ProjectId,
        agent_id: AgentId,
        text: Option<String>,
    ) -> Result<(), String> {
        /// The texts that wait for the end of a turn.
        const WAITING: usize = 8;
        let project = self.projects.project_of(project);
        let runs = self
            .conversations
            .get(&agent_id)
            .is_some_and(Conversation::accepts_input);
        let owner = self.conversation_owners.get(&agent_id).copied();
        let Some((client, _)) = owner.filter(|(_, of)| runs && *of == project) else {
            return Err("the agent does not run.".into());
        };
        let Some(text) = text else {
            self.drive(client, agent_id, |conversation| conversation.cancel());
            return Ok(());
        };
        // Only the user starts an agent again that the user stopped (`D334`).
        if self.crew.member(agent_id).held {
            return Err("the user stopped the agent.".into());
        }
        let waiting = self.held_answers.get(&agent_id);
        if waiting.is_some_and(|(_, texts)| texts.len() >= WAITING) {
            return Err(format!(
                "the agent is busy, and {WAITING} texts wait for it. Send this one later."
            ));
        }
        conversation_record::append_prompt(&self.sessions(), agent_id, now_ms(), &text);
        self.answer_as_turn(client, agent_id, text);
        Ok(())
    }

    /// End an agent that a space started. A chat keeps its transcript, which is the user's.
    fn end_space_agent(&mut self, agent_id: AgentId) {
        let Some(ear) = self.spaces.ear(agent_id) else {
            return;
        };
        ear.close();
        if let Some((client, _)) = self.conversation_owners.get(&agent_id).copied() {
            match ear.headless {
                true => self.dispatch(client, Message::EndConversation { agent_id }),
                false => self.unload_conversation(client, agent_id),
            }
        }
        self.spaces.shared().ears.lock().remove(&agent_id);
    }

    /// The agents of spaces whose harness is gone, whoever ended it. The space hears it, and
    /// nothing stays of a headless one.
    fn reap_space_agents(&mut self) {
        let gone: Vec<AgentId> = {
            let ears = self.spaces.shared().ears.lock();
            let ended = |id: &&AgentId| !self.conversations.contains_key(id);
            ears.keys().filter(ended).copied().collect()
        };
        for agent_id in gone {
            self.end_space_agent(agent_id);
        }
    }

    /// Answer the agents' `kubiq-nav` calls the MCP listener left: each gets its root's
    /// [`crate::nav::Scope`] and runs the lookup on its own thread.
    fn collect_code_asks(&mut self) {
        while let Ok(ask) = self.code_asks.1.try_recv() {
            let owner = self.projects.project_of(ask.project);
            let root = self
                .projects
                .root_holding(owner, std::path::Path::new(&ask.cwd));
            let scope = match self.projects.owner_record(root) {
                None => Err("this agent's project is not in the catalogue".to_string()),
                Some(record) if record.runs_on.is_some() => Err(
                    "this project is served by a drone: code navigation reads only local folders"
                        .to_string(),
                ),
                Some(_) => self
                    .nav_scope(root)
                    .ok_or_else(|| "this agent's project is not in the catalogue".to_string()),
            };
            let _ = ask.answer.send(scope);
        }
    }

    /// Hand one nav request to its thread, with the project's index and symbol table when it keeps
    /// them. The reply goes to the window that asked.
    fn nav_job(
        &mut self,
        client: ClientId,
        pane_id: PaneId,
        nav_id: NavId,
        project_id: ProjectId,
        request: crate::nav::Request,
    ) {
        let symbols = matches!(request, crate::nav::Request::Symbols { .. });
        // A symbol list is typed into: each keystroke supersedes the list the same window asked
        // for before, so a queue of stale lists never runs ahead of the one the user is reading.
        // The worker drops a cancelled job it has not started.
        self.active_navs.retain(|_, nav| {
            if symbols && nav.symbols && nav.client == client {
                nav.cancel.store(true, Ordering::Relaxed);
            }
            !nav.cancel.load(Ordering::Relaxed)
        });
        let Some(scope) = self.nav_scope(project_id) else {
            self.host.send(
                To::Client(client),
                crate::nav::empty_answer(pane_id, nav_id, &request),
            );
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_navs.insert(
            nav_id,
            ActiveNav {
                client,
                symbols,
                cancel: cancel.clone(),
            },
        );
        self.nav.submit(scope.job(
            pane_id,
            nav_id,
            cancel,
            self.host.mailbox(To::Client(client)),
            request,
        ));
    }

    // One argument per field of `Message::SpawnWorkspace` plus `client`, the same shape
    // `start_conversation`'s own mirror of its message takes.
    #[allow(clippy::too_many_arguments)]
    fn spawn_workspace(
        &mut self,
        client: ClientId,
        session_id: SessionId,
        project_id: ProjectId,
        rel_path: Option<String>,
        agent_type: Option<String>,
        args: Vec<String>,
        picks: AgentPicks,
    ) {
        // A pane runs in a project's folder, so everything about that folder is settled before a
        // pseudo-terminal exists. A spawn that fails here leaves nothing on screen to close.
        if self.removing.contains(&project_id) {
            self.refuse_spawn(
                client,
                project_id,
                "this workspace is being removed".to_string(),
                false,
            );
            return;
        }
        let cwd = match self.resolve_cwd(client, project_id, rel_path.as_deref()) {
            Some(cwd) => cwd,
            None => return,
        };

        let pane_id = PaneId::generate();
        let agent_type = agent_type.unwrap_or_else(shells::default_program);

        // Kept past the move below, for the MCP row registered once compose succeeds — that
        // wants the picked model and mode too, and `options` does not outlive the `compose` call.
        let picked_model = picks.model.clone();
        let picked_mode = picks.mode.clone();
        // `prompt` and `resume` stay `None`: a terminal harness is prompted by the user typing
        // into it, not by an argv-carried first turn, and resuming one is not part of this
        // change.
        let options = ConverseOptions {
            account: picks.account,
            model: picks.model,
            thinking: picks.thinking,
            mode: picks.mode,
            definition: picks.definition,
            bare: false,
            // A terminal pane runs in a project's folder, so a definition scoped to that project
            // resolves here exactly as it does for a conversation. A linked workspace's pane
            // reads its project's definitions, and its grants resolve against its own folder.
            project: Some(self.projects.project_of(project_id)),
            project_root: self.project_root(project_id),
            local_agents: self.local_agents(self.projects.project_of(project_id)),
            mcps: picks.mcps,
            skills: picks.skills,
            extra_rw: rw_paths(picks.grants),
            policies: picks.policies,
            exact: false,
            prompt: None,
            resume: None,
            fork: false,
            instructions: None,
            system_prompt: None,
            only: None,
        };
        // An agent type the library knows is composed — its skills, its throwaway configuration
        // and the policy it runs under all come from there. Anything else is a program name,
        // which is what a shell is.
        let composed = if self.agents.is_agent_type(&agent_type) {
            match self
                .agents
                .compose(pane_id, &agent_type, &cwd, args.clone(), options)
            {
                Ok(composed) => Some(composed),
                Err(error) => {
                    tracing::error!("pane {pane_id}: composing {agent_type} failed: {error:#}");
                    self.report_refused_by_trust(client, &error);
                    self.refuse_pane(client, pane_id, format!("{error:#}"));
                    return;
                }
            }
        } else {
            None
        };
        // Same rule `launch` follows for a conversation: a stale definition reference does not stop
        // this pane from opening, but the person who set that definition up still gets to hear
        // about the entry that was dropped.
        if let Some(composed) = &composed {
            self.report_run_problems(client, &agent_type, &composed.problems);
            if !composed.untrusted.is_empty() {
                self.send_untrusted(client, self.projects.project_of(project_id));
            }
        }

        // Tell the MCP listener who this pane is, before the harness exists to ask — the same
        // reason `launch` registers a conversation before its own composed run spawns. Its `name`
        // is the pane's handle, minted from the harness's command over the same namespace a
        // conversation's is (T-291), so `claude 2` means one thing whichever kind holds it;
        // `account` is what the run actually resolved to, not merely what was picked.
        let handle = composed.as_ref().map(|_| {
            let base = self
                .agents
                .command_of(&agent_type)
                .unwrap_or_else(|| agent_type.clone());
            unique_name(
                &base,
                &self.taken_names(self.projects.project_of(project_id)),
            )
        });
        if let (Some(composed), Some(handle)) = (&composed, &handle) {
            let project = self.project_facts(project_id);
            self.agents.mcp_agents().register(crate::mcp::AgentFacts {
                key: pane_id.to_string(),
                name: handle.clone(),
                harness: agent_type.clone(),
                account: composed.account().map(str::to_string),
                model: picked_model.clone(),
                mode: picked_mode.clone(),
                cwd: cwd.display().to_string(),
                // A fresh pane resumes nothing.
                session: None,
                project,
                // A pane is not an agent card: it has no `WorkAgent`, so nothing can assign it to
                // a task and it is never in a mission.
                mission: None,
                // Nor is it ever bound to a remote: only a conversation is (`D226`).
                remote: None,
                may_create_workspace: false,
                reach: Default::default(),
                visits: false,
                space_user: None,
            });
        }

        let program = match &composed {
            Some(composed) => match composed.exec() {
                Ok(launch) => pty::Program {
                    program: launch.program,
                    args: launch.args,
                    env: launch.env,
                    env_remove: launch.env_remove,
                    env_clear: launch.env_clear,
                },
                Err(error) => {
                    tracing::error!("pane {pane_id}: confining {agent_type} failed: {error:#}");
                    self.agents.retire(pane_id);
                    self.refuse_pane(client, pane_id, format!("{error:#}"));
                    return;
                }
            },
            None => pty::Program::plain(&agent_type, args),
        };

        let spawned = pty::spawn(&program, Some(cwd.as_path()), INITIAL_COLS, INITIAL_ROWS);
        let (pane, mut child) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                self.agents.retire(pane_id);
                tracing::error!("pane {pane_id}: starting {agent_type} failed: {error:#}");
                self.host.send(
                    To::Client(client),
                    Message::PaneError {
                        pane_id,
                        error: error.to_string(),
                    },
                );
                return;
            }
        };
        let confined = composed
            .as_ref()
            .is_some_and(|composed| composed.is_confined());
        tracing::info!(
            "pane {pane_id}: started {agent_type}{} in session {session_id} for {client}",
            if confined { " (confined)" } else { "" }
        );

        // The owner is recorded before the pane is announced, so nothing can arrive about a pane
        // the routing table has never heard of.
        self.owners.insert(pane_id, client);
        // Re-addressable, because this pane's project may move to another window and the reader
        // below outlives that. See `Coordinator::adopt_project`.
        let (mailbox, address) = self.host.moving_mailbox(To::Client(client));

        if let Err(error) = pane.forward_output(pane_id, mailbox.clone(), false) {
            self.owners.remove(&pane_id);
            // The reader never started, so nothing else will ever wait on this child.
            let _ = child.kill();
            let _ = child.wait();
            mailbox.send(Message::PaneError {
                pane_id,
                error: error.to_string(),
            });
            return;
        }
        pty::reap(&pane, pane_id, child, mailbox.clone());
        self.panes.insert(pane_id, pane);

        self.pane_addresses.insert(pane_id, address);

        // The picker's terminal count, and the confirmation it puts in front of a close, are only
        // real because of this.
        self.pane_projects.insert(pane_id, project_id);
        self.pane_sessions.insert(pane_id, session_id);
        if let Some(handle) = &handle {
            self.pane_handles.insert(pane_id, handle.clone());
        }
        let replies = self.projects.pane_opened(project_id);
        self.answer(client, replies);

        mailbox.send(Message::WorkspaceSpawned {
            workspace: WorkspaceInfo {
                id: pane_id,
                session_id,
                agent_type,
                project_id,
                rel_path,
                cols: INITIAL_COLS,
                rows: INITIAL_ROWS,
                running: true,
                wait_on_exit: false,
                wait_on_error: false,
                tool: None,
                handle,
            },
        });
    }

    /// The machine-wide tools as the run menu offers them, stamped with whether each
    /// runs on this host's own platform.
    fn system_tools(&self) -> Vec<ListedTool> {
        let os = std::env::consts::OS;
        self.settings
            .host()
            .tools
            .into_iter()
            .map(|tool| {
                let applicable = tool.applies(os);
                ListedTool {
                    scope: Scope::Interface,
                    tool,
                    applicable,
                    origin: ToolOrigin::Defined,
                }
            })
            .collect()
    }

    /// One project's own tools, or nothing when no project was named or it is unknown: the rows
    /// the user wrote, then the runner targets the last scan found.
    fn project_tools(&self, project_id: Option<ProjectId>) -> Vec<ListedTool> {
        let os = std::env::consts::OS;
        let Some(record) = project_id.and_then(|id| self.projects.record(id)) else {
            return Vec::new();
        };
        let defined = record.tools.iter().cloned().map(|tool| {
            let applicable = tool.applies(os);
            ListedTool {
                scope: Scope::Project(record.id),
                tool,
                applicable,
                origin: ToolOrigin::Defined,
            }
        });
        let discovered = self
            .discovered
            .get(&record.id)
            .into_iter()
            .flat_map(|found| found.tools.iter())
            .map(|(runner, tool)| ListedTool {
                scope: Scope::Project(record.id),
                applicable: tool.applies(os),
                tool: tool.clone(),
                origin: ToolOrigin::Discovered {
                    runner: runner.clone(),
                },
            });
        defined.chain(discovered).collect()
    }

    /// Answer a window's ask for the run menu's tools, from what is held.
    fn send_tools(&self, client: ClientId, project_id: Option<ProjectId>) {
        self.host.send(
            To::Client(client),
            Message::ToolsListed {
                system: self.system_tools(),
                project: self.project_tools(project_id),
            },
        );
    }

    /// Start a scan of this project's runner files unless one is running or the last is fresh.
    ///
    /// The scan runs `just` or `mise` and takes however long they do, so it is a thread of its own;
    /// it leaves its answer in [`Self::scans`] and wakes the loop with a message from the host's
    /// voice, and [`Self::collect_scans`] takes it from there.
    fn scan_runners(&mut self, project_id: ProjectId) {
        if self.runners.is_empty() || self.scanning.contains(&project_id) {
            return;
        }
        if self
            .discovered
            .get(&project_id)
            .is_some_and(|found| found.at.elapsed() < RUNNER_FRESH)
        {
            return;
        }
        let Some(record) = self.projects.record(project_id) else {
            return;
        };
        let root = PathBuf::from(&record.path);
        let runners = self.runners.clone();
        let done = self.scans.0.clone();
        let voice = self.host.voice();
        let started = thread::Builder::new()
            .name("kubiq-runners".to_string())
            .spawn(move || {
                let tools = runners.discover(&root);
                let _ = done.send(Scanned { project_id, tools });
                voice.say(Message::ListTools {
                    project_id: Some(project_id),
                });
            });
        match started {
            Ok(_) => {
                self.scanning.insert(project_id);
            }
            Err(error) => tracing::warn!(project = %project_id, %error, "no runner scan thread"),
        }
    }

    /// Take the finished runner scans into the cache, and say the new list again to the windows
    /// looking at that project when it differs from the one they were last given.
    fn collect_scans(&mut self) {
        while let Ok(done) = self.scans.1.try_recv() {
            self.scanning.remove(&done.project_id);
            // A project forgotten while its scan ran leaves nothing behind.
            if self.projects.record(done.project_id).is_none() {
                self.discovered.remove(&done.project_id);
                continue;
            }
            let changed = match self.discovered.get(&done.project_id) {
                Some(held) => held.tools != done.tools,
                None => !done.tools.is_empty(),
            };
            self.discovered.insert(
                done.project_id,
                Discovered {
                    tools: done.tools,
                    at: Instant::now(),
                },
            );
            if changed {
                let askers: Vec<ClientId> = self
                    .tool_askers
                    .iter()
                    .filter(|(_, asked)| **asked == done.project_id)
                    .map(|(client, _)| *client)
                    .collect();
                for client in askers {
                    self.send_tools(client, Some(done.project_id));
                }
            }
        }
    }

    /// The tool a run names, from whichever list holds it.
    fn find_tool(&self, scope: &Scope, id: &ToolId) -> Option<ToolDef> {
        match scope {
            Scope::Interface => self
                .settings
                .host()
                .tools
                .into_iter()
                .find(|tool| &tool.id == id),
            Scope::Project(project_id) => self
                .projects
                .record(*project_id)
                .map(|record| record.tools.clone())
                .unwrap_or_default()
                .into_iter()
                .find(|tool| &tool.id == id)
                // A discovered target is not in the record; the last scan holds it.
                .or_else(|| {
                    self.discovered
                        .get(project_id)?
                        .tools
                        .iter()
                        .find(|(_, tool)| &tool.id == id)
                        .map(|(_, tool)| tool.clone())
                }),
        }
    }

    /// Tell the window that asked that its tool never started. Like [`Self::refuse_pane`],
    /// the interface was never told of a pane, so this answers `ToolError` rather than
    /// `PaneError`: there is nothing on screen to mark stopped.
    fn tool_error(&self, client: ClientId, project_id: Option<ProjectId>, error: String) {
        self.host
            .send(To::Client(client), Message::ToolError { project_id, error });
    }

    /// Run a configured tool: a named command in the project's folder, with its environment.
    ///
    /// Straight where [`Self::spawn_workspace`] branches: a tool is never composed and never
    /// confined — it is a program name with arguments, which is what a shell is, plus the
    /// environment its row carries. The answer names the tool rather than the program, which
    /// is what puts the tool's own title on the tab.
    fn run_tool(
        &mut self,
        client: ClientId,
        session_id: SessionId,
        project_id: ProjectId,
        scope: Scope,
        id: ToolId,
    ) {
        let tool = match self.find_tool(&scope, &id) {
            Some(tool) => tool,
            None => {
                self.tool_error(client, Some(project_id), "no such tool".to_string());
                return;
            }
        };
        if !tool.applies(std::env::consts::OS) {
            self.tool_error(
                client,
                Some(project_id),
                format!("{} is not for {}", tool.name, std::env::consts::OS),
            );
            return;
        }
        // One run at a time, when the row says so. The check is here rather than in the window
        // because only the host knows every pane: two windows on the same project would each
        // think theirs was the only one.
        // A discovered id is derived from the runner and the target alone, so `just build` in two
        // projects share one — a project-scope run is therefore one-at-a-time per project.
        let running = self.pane_tools.iter().any(|(pane, held)| {
            *held == id
                && (matches!(scope, Scope::Interface)
                    || self.pane_projects.get(pane) == Some(&project_id))
        });
        if tool.single_instance && running {
            self.tool_error(
                client,
                Some(project_id),
                format!("{} is already running", tool.name),
            );
            return;
        }
        let words = crate::agent::split_command(&format!("{} {}", tool.command, tool.args));
        if words.is_empty() {
            self.tool_error(
                client,
                Some(project_id),
                format!("{} has nothing to run", tool.name),
            );
            return;
        }
        let (terminal_env, tools_shell) = self
            .projects
            .record(project_id)
            .map(|record| (record.tools_terminal_env, record.tools_shell.clone()))
            .unwrap_or((true, None));
        let (program_name, words) = shells::tool_argv(words, terminal_env, tools_shell.as_deref());
        let program_name = crate::agent::resolve_bare(&program_name);

        // A pane runs in a project's folder, so everything about that folder is settled before
        // a pseudo-terminal exists — the same gate a shell spawn walks through, which refuses
        // with `ProjectError` itself when the folder is gone. A row's own `starting_folder`
        // overrides that resolution outright, unset leaves it exactly as it always was.
        let cwd = match self.resolve_tool_cwd(client, project_id, &tool) {
            Some(cwd) => cwd,
            None => return,
        };

        let pane_id = PaneId::generate();
        let name = tool.name.clone();
        let program = pty::Program {
            program: program_name,
            args: words,
            env: tool
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            ..Default::default()
        };

        let spawned = pty::spawn(&program, Some(cwd.as_path()), INITIAL_COLS, INITIAL_ROWS);
        let (pane, mut child) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                tracing::error!("pane {pane_id}: starting tool {name} failed: {error:#}");
                self.refuse_pane(client, pane_id, error.to_string());
                return;
            }
        };
        tracing::info!("pane {pane_id}: started tool {name} in session {session_id} for {client}");

        self.owners.insert(pane_id, client);
        // Re-addressable for the same reason a harness pane's is: a tool runs in a project, and a
        // project moves between windows with everything running in it.
        let (mailbox, address) = self.host.moving_mailbox(To::Client(client));

        if let Err(error) = pane.forward_output(pane_id, mailbox.clone(), false) {
            self.owners.remove(&pane_id);
            let _ = child.kill();
            let _ = child.wait();
            mailbox.send(Message::PaneError {
                pane_id,
                error: error.to_string(),
            });
            return;
        }
        pty::reap(&pane, pane_id, child, mailbox.clone());
        self.panes.insert(pane_id, pane);

        self.pane_addresses.insert(pane_id, address);
        self.pane_projects.insert(pane_id, project_id);
        self.pane_sessions.insert(pane_id, session_id);
        self.pane_tools.insert(pane_id, id);
        let replies = self.projects.pane_opened(project_id);
        self.answer(client, replies);

        mailbox.send(Message::WorkspaceSpawned {
            workspace: WorkspaceInfo {
                id: pane_id,
                session_id,
                agent_type: name,
                project_id,
                rel_path: None,
                cols: INITIAL_COLS,
                rows: INITIAL_ROWS,
                running: true,
                wait_on_exit: tool.wait_on_exit,
                wait_on_error: tool.wait_on_error,
                // What started it, so a stopped pane can be restarted with the same two values
                // this call was addressed with.
                tool: Some(ToolRun { scope, id }),
                // A tool pane is named by the interface, after the tool.
                handle: None,
            },
        });
    }

    /// Tell one window which accounts exist. References only — an id — because a credential
    /// has no business on the bus the log sink listens to.
    fn send_accounts(&mut self, client: ClientId) {
        match self.agents.accounts() {
            Ok(accounts) => self
                .host
                .send(To::Client(client), Message::Accounts { accounts }),
            Err(error) => {
                // A store that cannot be read is a real problem, but not one a window can act
                // on, and an empty list is what the screen would draw anyway.
                tracing::warn!("the accounts could not be read: {error:#}");
                self.host.send(
                    To::Client(client),
                    Message::Accounts {
                        accounts: Vec::new(),
                    },
                );
            }
        }
    }

    /// Tell every window which accounts exist, for the one thing that changes the set rather
    /// than reads it: a sign-in that made a new identity (`D194`). An account belongs to the
    /// machine, not to the window that happened to sign it in, so a second window's list would
    /// otherwise be missing it until something asked again.
    fn broadcast_accounts(&mut self) {
        match self.agents.accounts() {
            Ok(accounts) => self.host.send(To::Everyone, Message::Accounts { accounts }),
            // Nothing to broadcast and nothing a window can do about it: every list already on
            // screen is the one from before, which is better than emptying them all.
            Err(error) => tracing::warn!("the accounts could not be read: {error:#}"),
        }
    }

    /// A definition was renamed: rewrite what still names the old id. A project definition's
    /// rename touches that project only; a global one reaches every project whose own scope does not
    /// hold either id (the old one shadows it, the new one would be shadowed by it, and a pick
    /// or an `extends` would mean a different definition there).
    /// `extends` in the project stores and every mission's planner and worker pick follow.
    fn retarget_definition(
        &mut self,
        client: ClientId,
        old: &str,
        new: &str,
        scope: Option<ProjectId>,
    ) {
        let projects: Vec<ProjectId> = match scope {
            Some(project) => vec![project],
            None => self.projects.records().iter().map(|it| it.id).collect(),
        };
        for project in projects {
            if scope.is_none() && !self.agents.retarget_global_rename(project, old, new) {
                continue;
            }
            let (_, tasks) = self.work.lock().tasks(project);
            for task in tasks {
                let picks = task.mission.as_ref().is_some_and(|m| {
                    m.planner.as_deref() == Some(old) || m.worker.as_deref() == Some(old)
                });
                if !picks {
                    continue;
                }
                let replies = self.work.lock().edit(project, task.id, |record| {
                    let Some(mission) = record.mission.as_mut() else {
                        return false;
                    };
                    for pick in [&mut mission.planner, &mut mission.worker] {
                        if pick.as_deref() == Some(old) {
                            *pick = Some(new.to_string());
                        }
                    }
                    true
                });
                self.answer(client, replies);
            }
        }
    }

    /// `project`'s folder and what it says about its harness agents (`D233`). `None` for a
    /// project not in the catalogue, or one behind a drone: its folder is not on this machine.
    fn harness_agents_of(
        &self,
        project: ProjectId,
    ) -> Option<(PathBuf, kubiq_proto::projects::HarnessAgents)> {
        let record = self.projects.record(project)?;
        if record.runs_on.is_some() {
            return None;
        }
        Some((PathBuf::from(&record.path), record.harness_agents))
    }

    /// `project`'s folder when it lists its harness agents (`D233`) — what makes them definitions
    /// a run in it can start from and the trust check covers (`D230`). `None` otherwise.
    ///
    /// A project that syncs has them aligned and trusted first ([`Self::align_harness_agents`]),
    /// so asking is what keeps a synced project from being prompted about its own agent files.
    fn local_agents(&self, project: ProjectId) -> Option<PathBuf> {
        self.align_harness_agents(project);
        self.harness_agents_of(project)
            .filter(|(_, flags)| flags.show)
            .map(|(root, _)| root)
    }

    /// Reread and align `project`'s harness agent files when it syncs them, and trust what they
    /// hold: the user opted into the files being the source of truth, so a changed agent is not
    /// asked about (`D230` still prompts where `sync` is off). No-op without `sync`.
    fn align_harness_agents(&self, project: ProjectId) {
        let Some((root, flags)) = self.harness_agents_of(project) else {
            return;
        };
        if !flags.sync {
            return;
        }
        crate::harness_agents::sync(&root);
        if flags.show {
            crate::trust::trust_local(&self.root.path, project, &root);
        }
    }

    /// Whether `project`'s own store holds a definition `id` — the one listed when a harness
    /// agent has the same name.
    fn stores_definition(&self, project: ProjectId, id: &str) -> bool {
        self.agents
            .project_definitions(project, None)
            .is_ok_and(|own| own.iter().any(|it| it.id == id))
    }

    /// `project`'s harness agents as definitions, when it shows them — aligned first when it
    /// syncs them, so the list is what the folders hold after the sync. One whose name a stored
    /// definition of the project already has is left out: the stored one is what that id means.
    fn harness_agent_definitions(
        &self,
        project: ProjectId,
        stored: &[kubiq_proto::messages::AgentDefinition],
    ) -> Vec<kubiq_proto::messages::AgentDefinition> {
        let Some((root, flags)) = self.harness_agents_of(project) else {
            return Vec::new();
        };
        if flags.sync {
            crate::harness_agents::sync(&root);
        }
        if !flags.show {
            return Vec::new();
        }
        let fallback = self
            .settings
            .host()
            .default_agent
            .as_ref()
            .map(|it| it.agent_type.clone())
            .unwrap_or_default();
        crate::harness_agents::definitions(&root, project, &fallback)
            .into_iter()
            .filter(|it| !stored.iter().any(|own| own.id == it.id))
            .collect()
    }

    /// A save that concerns a harness agent, done; `None` when it does not and the store takes
    /// it. Three cases: a definition marked local is written as files (and, when it was a stored
    /// definition, leaves the store); one that was a harness agent and is no longer marked moves
    /// into the store and its files go.
    fn save_harness_agent(
        &mut self,
        definition: &kubiq_proto::messages::AgentDefinition,
        replaces: Option<&str>,
    ) -> Option<anyhow::Result<()>> {
        let project = definition.project?;
        let (root, flags) = self.harness_agents_of(project)?;
        let old = replaces.unwrap_or(&definition.id).to_string();
        let stored = self.stores_definition(project, &old);
        let was_local = !stored && crate::harness_agents::holds(&root, &old);
        if definition.local.is_some() {
            let result = crate::harness_agents::save(
                &root,
                definition,
                was_local.then_some(old.as_str()),
                flags.sync,
            )
            .and_then(|()| {
                if stored {
                    self.agents.delete_definition(&old, Some(project))
                } else {
                    Ok(())
                }
            })
            // What Kubiq just wrote is trusted, as a stored definition's save is (`D230`); a
            // rename takes the old id's standing away with the old name.
            .inspect(|()| {
                self.forget_renamed(project, &old, &definition.id);
                crate::trust::record_local(&self.root.path, project, definition);
            });
            return Some(result);
        }
        if !was_local {
            return None;
        }
        let mut moved = definition.clone();
        moved.local = None;
        let result = self
            .agents
            .save_definition_replacing(moved, None, Some(&root))
            .and_then(|()| crate::harness_agents::delete(&root, &old))
            .inspect(|()| self.forget_renamed(project, &old, &definition.id));
        Some(result)
    }

    /// A harness agent renamed from `old` takes the old id's trust standing away (`D230`).
    fn forget_renamed(&self, project: ProjectId, old: &str, new: &str) {
        if old != new {
            crate::trust::record(&self.root.path, project, TrustKind::Definition, old, None);
        }
    }

    /// A clone whose source is a harness agent, done as a stored copy in the project; `None`
    /// when the source is a stored definition.
    fn clone_harness_agent(
        &self,
        id: &str,
        new_id: &str,
        project: Option<ProjectId>,
    ) -> Option<anyhow::Result<()>> {
        let project = project?;
        if self.stores_definition(project, id) {
            return None;
        }
        let (root, _) = self.harness_agents_of(project)?;
        let mut copy = crate::harness_agents::definitions(&root, project, "")
            .into_iter()
            .find(|it| it.id == id)?;
        if self.stores_definition(project, new_id) || crate::harness_agents::holds(&root, new_id) {
            return Some(Err(anyhow::anyhow!(
                "an agent definition called '{new_id}' already exists"
            )));
        }
        copy.id = new_id.to_string();
        copy.local = None;
        Some(
            self.agents
                .save_definition_replacing(copy, None, Some(&root)),
        )
    }

    /// Tell one window which definitions exist. References only, the same rule as
    /// [`Self::send_accounts`] — a definition names an account, it never carries one.
    ///
    /// Both scopes, in one list: the global definitions, then every project's own, each stamped
    /// with the project it belongs to. The window already holds every project, so a scope is a
    /// field to filter on rather than a second ask — and a project whose definitions cannot be
    /// read contributes none rather than emptying the list.
    /// Answer a policy mutation: the new list to every window on success, the refusal to the
    /// asker alone otherwise.
    fn policy_changed(&mut self, client: ClientId, outcome: anyhow::Result<()>) {
        match outcome {
            Ok(()) => self.send_policies(To::Everyone),
            Err(error) => self.host.send(To::Client(client), policy_error(error)),
        }
    }

    fn send_policies(&self, to: To) {
        self.host
            .send(to, policies_message(&self.agents.policy_store()));
    }

    fn send_definitions(&mut self, client: ClientId) {
        // Every save, clone and delete of a definition ends here, so this is where the mission
        // runner's cached definition ids go stale.
        self.missions.lock().definitions_changed();
        // A scope that cannot be read contributes none; it never empties the other scopes.
        let mut definitions = self.agents.definitions().unwrap_or_else(|error| {
            tracing::warn!("Agent definitions not read: {error:#}");
            Vec::new()
        });
        let ids: Vec<ProjectId> = self.projects.records().iter().map(|it| it.id).collect();
        for project in ids {
            let scoped = self
                .agents
                .project_definitions(project, self.project_root(project).as_deref())
                .unwrap_or_else(|error| {
                    tracing::warn!("Agent definitions of project {project} not read: {error:#}");
                    Vec::new()
                });
            let local = self.harness_agent_definitions(project, &scoped);
            definitions.extend(scoped);
            definitions.extend(local);
        }
        self.host.send(
            To::Client(client),
            Message::AgentDefinitions { definitions },
        )
    }

    /// Open a pane running a harness's own sign-in into an account's config home
    /// (`D194`, [`Agents::begin_home_login`]), and remember which account it is for.
    ///
    /// A login pane is a pane in every respect but one: it belongs to no project, so it
    /// changes no project's count and closing it is not closing a workspace. What makes it a
    /// login is the entry in `logins` — read when the pane ends, whose exit is the outcome.
    fn begin_harness_login(&mut self, client: ClientId, agent_type: String, account: String) {
        let refuse = |coordinator: &mut Self, error: String| {
            tracing::warn!(harness = %agent_type, account = %account, "sign-in refused: {error}");
            coordinator.host.send(
                To::Client(client),
                Message::HarnessLoginFailed {
                    agent_type: agent_type.clone(),
                    account: account.clone(),
                    error,
                },
            );
        };

        let pending = match self.agents.begin_home_login(&agent_type, &account) {
            Ok(pending) => pending,
            Err(error) => return refuse(self, format!("{error:#}")),
        };

        let launch = pending.launch();
        let program = pty::Program {
            program: launch.program.clone(),
            args: launch.args.clone(),
            env: launch.env.clone(),
            env_remove: launch.env_remove.clone(),
            env_clear: launch.env_clear,
        };
        let pane_id = PaneId::generate();
        let (pane, mut child) =
            match pty::spawn(&program, Some(pending.home()), INITIAL_COLS, INITIAL_ROWS) {
                Ok(spawned) => spawned,
                Err(error) => return refuse(self, error.to_string()),
            };

        self.owners.insert(pane_id, client);
        let mailbox = self.host.mailbox(To::Client(client));
        if let Err(error) = pane.forward_output(pane_id, mailbox.clone(), true) {
            self.owners.remove(&pane_id);
            // The reader never started, so nothing else will ever wait on this child.
            let _ = child.kill();
            let _ = child.wait();
            return refuse(self, error.to_string());
        }
        pty::reap_noting(
            &pane,
            pane_id,
            child,
            mailbox.clone(),
            Some(pending.exit_slot()),
        );
        self.panes.insert(pane_id, pane);
        self.logins.insert(pane_id, pending);

        tracing::info!(
            harness = %agent_type,
            account = %account,
            "sign-in started in pane {pane_id} for {client}"
        );
        mailbox.send(Message::HarnessLoginStarted {
            pane_id,
            agent_type,
            cols: INITIAL_COLS,
            rows: INITIAL_ROWS,
        });
    }

    /// What the handler of `ext` is handed for `client`.
    fn ext_ctx(&self, client: ClientId, ext: &str, project_path: PathBuf) -> crate::ext::Ctx {
        crate::ext::Ctx {
            client,
            asker: self.host.mailbox(To::Client(client)),
            everyone: self.host.mailbox(To::Everyone),
            project_path,
            db: self.db.reach(),
            connections: self.connectors.own_sign_ins(),
            panes: crate::ext::PaneOpener {
                client,
                ext: ext.to_string(),
                asks: self.ext_pane_asks.0.clone(),
                voice: self.host.voice(),
            },
        }
    }

    /// Open the panes extension handlers asked for. A window that went meanwhile gets none: its
    /// pane would run with nobody to close it.
    fn collect_ext_panes(&mut self) {
        while let Ok(ask) = self.ext_pane_asks.1.try_recv() {
            if self.host.attached().contains(&ask.client) {
                self.open_ext_pane(ask.client, &ask.ext, ask.request);
            }
        }
    }

    /// Tell the handler of `ext` about one of its panes. A handler that panics is logged, as in
    /// the `Message::Ext` arm.
    fn tell_ext_pane(
        &mut self,
        client: ClientId,
        ext: &str,
        tell: impl FnOnce(&mut dyn crate::ext::Handler, crate::ext::Ctx),
    ) {
        let ctx = self.ext_ctx(client, ext, PathBuf::new());
        let Some(handler) = self.exts.get_mut(ext) else {
            return;
        };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tell(handler, ctx))).is_err() {
            tracing::error!("the extension handler for {ext} panicked over a pane");
        }
    }

    /// Open a pane an extension handler asked for. Like a sign-in pane it belongs to no project,
    /// and the handler hears of it before its first output and once when it is gone.
    fn open_ext_pane(&mut self, client: ClientId, ext: &str, request: crate::ext::PaneRequest) {
        let crate::ext::PaneRequest { tag, program, cwd } = request;
        let spawned = pty::spawn(&program, cwd.as_deref(), INITIAL_COLS, INITIAL_ROWS);
        let (pane, child) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!("a pane for {ext} was not opened: {error}");
                return self.tell_ext_pane(client, ext, |handler, ctx| {
                    handler.pane_opened(ctx, &tag, Err(error))
                });
            }
        };
        let pane_id = PaneId::generate();
        let exit = Arc::new(std::sync::OnceLock::new());
        self.owners.insert(pane_id, client);
        self.ext_panes.insert(
            pane_id,
            ExtPane {
                ext: ext.to_string(),
                tag: tag.clone(),
                exit: exit.clone(),
            },
        );
        self.tell_ext_pane(client, ext, |handler, ctx| {
            let opened = crate::ext::OpenedPane {
                pane_id,
                cols: INITIAL_COLS,
                rows: INITIAL_ROWS,
            };
            handler.pane_opened(ctx, &tag, Ok(opened))
        });
        let mailbox = self.host.mailbox(To::Client(client));
        let reading = pane.forward_output(pane_id, mailbox.clone(), false);
        pty::reap_noting(&pane, pane_id, child, mailbox, Some(exit));
        if let Err(error) = reading {
            tracing::warn!("pane {pane_id} of {ext} cannot be read: {error:#}");
            self.owners.remove(&pane_id);
            self.pane_gone(client, pane_id, Some(pane));
            return;
        }
        self.panes.insert(pane_id, pane);
        tracing::info!("pane {pane_id} opened for {ext} and {client}");
    }

    /// A pane is gone: when an extension handler asked for it, that handler is told.
    fn ext_pane_gone(&mut self, client: ClientId, pane_id: PaneId) {
        let Some(held) = self.ext_panes.remove(&pane_id) else {
            return;
        };
        let code = held.exit.get().copied();
        self.tell_ext_pane(client, &held.ext, |handler, ctx| {
            handler.pane_ended(ctx, &held.tag, pane_id, code)
        });
    }

    /// A sign-in pane has ended: say whether it signed the entry in. Nothing is captured. A clean
    /// exit is a sign-in. So is a login that is there now and was not, or changed, while the pane
    /// ran.
    ///
    /// A clean exit is also the one thing that makes an account (`D194`): the record is written
    /// if it is not there yet, so the name the dialog took becomes an identity definitions can
    /// name. The refreshed list then goes to **every** window, because an identity is not this
    /// window's — the same rule the catalogue follows. A failed sign-in writes nothing.
    fn login_gone(&mut self, client: ClientId, pane_id: PaneId) {
        let Some(pending) = self.logins.remove(&pane_id) else {
            return;
        };
        let agent_type = pending.agent_type.clone();
        let account = pending.account.clone();
        // A harness whose login is its ordinary screen (grok) never exits by itself: the user ends
        // it. So a sign-in that did not exit cleanly still counts when the login changed under it.
        let signed_in = pending.exit_code() == Some(0) || {
            let after = self.agents.check_login(&agent_type, &account, now_ms());
            after != *pending.before()
                && matches!(after, LoginStatus::Valid { .. } | LoginStatus::Unknown)
        };
        match pending.exit_code() {
            _ if signed_in => {
                tracing::info!(harness = %agent_type, account = %account, "home signed in");
                self.forget_quota(&agent_type, &account);
                if let Err(error) = self.agents.record_sign_in(&agent_type, &account) {
                    // The login is in the home either way; only Kubiq's note of it is missing, and
                    // saying so is more use than turning a finished sign-in into a failure.
                    tracing::warn!(
                        harness = %agent_type,
                        account = %account,
                        "the sign-in finished but could not be recorded: {error:#}"
                    );
                }
                self.host.send(
                    To::Client(client),
                    Message::HarnessHomeSignedIn {
                        agent_type,
                        account,
                    },
                );
                self.broadcast_accounts();
            }
            code => {
                let error = match code {
                    Some(code) => format!("the sign-in exited with code {code}"),
                    None => "the sign-in was closed before it finished".to_string(),
                };
                tracing::info!(harness = %agent_type, account = %account, "{error}");
                self.host.send(
                    To::Client(client),
                    Message::HarnessLoginFailed {
                        agent_type,
                        account,
                        error,
                    },
                );
            }
        }
    }

    /// Sign an account's home in by device code (`BeginDeviceLogin`): no pane — the harness's own
    /// sign-in hands over a page and a code, which go to the window, and then waits for the person
    /// to finish in a browser. All of that blocks on the network and on a person, so it runs on a
    /// thread of its own; the code goes straight to the asking window, and the outcome comes back
    /// through the host's voice to [`Self::device_login_ended`], which records it as
    /// [`Self::login_gone`] records a pane's clean exit.
    fn begin_device_login(&mut self, client: ClientId, agent_type: String, account: String) {
        let home = match self.agents.device_login_home(&agent_type, &account) {
            Ok(home) => home,
            Err(error) => {
                self.host.send(
                    To::Client(client),
                    Message::HarnessLoginFailed {
                        agent_type,
                        account,
                        error: format!("{error:#}"),
                    },
                );
                return;
            }
        };
        self.device_logins
            .insert((agent_type.clone(), account.clone()), client);
        let asker = self.host.mailbox(To::Client(client));
        let voice = self.host.voice();
        let commands = self.agents.commands().clone();
        let started = thread::Builder::new()
            .name("kubiq-device-login".to_string())
            .spawn(move || {
                let outcome = agent_manager::harness::resolve(&agent_type)
                    .ok_or_else(|| anyhow::anyhow!("unknown agent type '{agent_type}'"))
                    .and_then(|harness| {
                        crate::agent::with_commands(&commands, || harness.begin_device_login(&home))
                    })
                    .and_then(|login| {
                        asker.send(Message::HarnessDeviceCode {
                            agent_type: agent_type.clone(),
                            account: account.clone(),
                            verification_url: login.verification_url.clone(),
                            user_code: login.user_code.clone(),
                        });
                        login.wait()
                    });
                voice.say(match outcome {
                    Ok(()) => Message::HarnessHomeSignedIn {
                        agent_type,
                        account,
                    },
                    Err(error) => Message::HarnessLoginFailed {
                        agent_type,
                        account,
                        error: format!("{error:#}"),
                    },
                });
            });
        if let Err(error) = started {
            tracing::warn!("no device sign-in thread: {error}");
        }
    }

    /// A device-code sign-in has finished, one way or the other: say so to the window that asked,
    /// and — when it worked — record the sign-in and tell every window the accounts changed.
    fn device_login_ended(&mut self, agent_type: String, account: String, error: Option<String>) {
        let Some(client) = self
            .device_logins
            .remove(&(agent_type.clone(), account.clone()))
        else {
            return;
        };
        match error {
            None => {
                tracing::info!(harness = %agent_type, account = %account, "home signed in by code");
                self.forget_quota(&agent_type, &account);
                if let Err(error) = self.agents.record_sign_in(&agent_type, &account) {
                    tracing::warn!(
                        harness = %agent_type,
                        account = %account,
                        "the sign-in finished but could not be recorded: {error:#}"
                    );
                }
                self.host.send(
                    To::Client(client),
                    Message::HarnessHomeSignedIn {
                        agent_type,
                        account,
                    },
                );
                self.broadcast_accounts();
            }
            Some(error) => {
                tracing::info!(harness = %agent_type, account = %account, "{error}");
                self.host.send(
                    To::Client(client),
                    Message::HarnessLoginFailed {
                        agent_type,
                        account,
                        error,
                    },
                );
            }
        }
    }

    /// An account could not be renamed or deleted; say so to the window that asked, and nobody
    /// else — the same routing `refuse` in [`Self::begin_harness_login`] uses.
    fn account_error(&self, client: ClientId, error: String) {
        self.host
            .send(To::Client(client), Message::AccountError { error });
    }

    /// Sign one harness entry out. A named one is a change on disk. The default one runs the
    /// harness's own command, which can ask the network, so it has a thread of its own. The
    /// default entry is in no account list, so every window hears that it is signed out.
    fn sign_out_harness(&mut self, client: ClientId, agent_type: String, account: String) {
        self.forget_quota(&agent_type, &account);
        if !account.is_empty() {
            match self.agents.sign_out(&agent_type, &account) {
                Ok(()) => {
                    self.broadcast_accounts();
                    self.host.send(
                        To::Client(client),
                        Message::HarnessLoginStatus {
                            agent_type,
                            account,
                            status: LoginStatus::Missing,
                        },
                    );
                }
                // The login can be gone although its folder could not be emptied.
                Err(error) => {
                    self.broadcast_accounts();
                    self.account_error(client, format!("{error:#}"));
                }
            }
            return;
        }
        let launch = match self.agents.native_logout(&agent_type) {
            Ok(launch) => launch,
            Err(error) => return self.account_error(client, format!("{error:#}")),
        };
        let mailbox = self.host.mailbox(To::Client(client));
        let everyone = self.host.mailbox(To::Everyone);
        let started = thread::Builder::new()
            .name("kubiq-native-logout".to_string())
            .spawn(move || {
                // A command that worked is the answer. The files cannot say it: the config folder
                // stays, and then no login in it reads as `Unread`.
                let (to, status) = match crate::agent::run_to_end(&launch) {
                    Ok(()) => (everyone, LoginStatus::Missing),
                    Err(error) => {
                        mailbox.send(Message::AccountError {
                            error: format!("Sign-out of {agent_type} failed: {error:#}"),
                        });
                        let status = crate::agent::native_status(&agent_type, now_ms());
                        (mailbox, status)
                    }
                };
                to.send(Message::HarnessLoginStatus {
                    agent_type,
                    account,
                    status,
                });
            });
        if let Err(error) = started {
            tracing::warn!("no sign-out thread: {error}");
        }
    }

    /// Where a pane starts, or nothing at all and the window told why.
    ///
    /// The refusal is a `ProjectError` rather than a `PaneError`, because a `PaneError` names a pane
    /// the interface has never been told about and so has nowhere to put it. An unhealthy project
    /// also gets its fresh snapshot broadcast, so every picker marks the row from the probe that
    /// just happened rather than waiting to be asked.
    fn resolve_cwd(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        rel_path: Option<&str>,
    ) -> Option<PathBuf> {
        let Some(record) = self.projects.record(project_id) else {
            self.refuse_spawn(client, project_id, "no such project".to_string(), false);
            return None;
        };
        let root = PathBuf::from(&record.path);

        let health = health::probe(&root);
        if !health.is_ok() {
            let reason = match &health {
                ProjectHealth::Missing => "its folder is not there".to_string(),
                ProjectHealth::NotADirectory => "its path is not a folder".to_string(),
                ProjectHealth::Unreadable(reason) => reason.clone(),
                ProjectHealth::Ok => unreachable!("the branch above tested for this"),
            };
            self.refuse_spawn(client, project_id, reason, true);
            return None;
        }

        match rel_path {
            None => Some(root),
            Some(rel_path) => match files::path::resolve(&root, rel_path) {
                Ok(cwd) if cwd.is_dir() => Some(cwd),
                Ok(_) => {
                    self.refuse_spawn(
                        client,
                        project_id,
                        format!("{rel_path} is not a folder"),
                        false,
                    );
                    None
                }
                Err(error) => {
                    self.refuse_spawn(client, project_id, format!("{rel_path}: {error}"), false);
                    None
                }
            },
        }
    }

    /// The folder a tool run starts in: its own `starting_folder` when the row names one and it
    /// still holds up, [`Self::resolve_cwd`]'s own resolution — the project's root — otherwise.
    /// An unset or blank `starting_folder` changes nothing about today's behaviour.
    ///
    /// A folder gone missing or unreadable answers `ToolError` rather than `refuse_spawn`'s
    /// `ProjectError`: the project itself is fine, it is the row's own setting that no longer
    /// resolves.
    fn resolve_tool_cwd(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        tool: &ToolDef,
    ) -> Option<PathBuf> {
        let Some(folder) = tool
            .starting_folder
            .as_deref()
            .filter(|folder| !folder.is_empty())
        else {
            return self.resolve_cwd(client, project_id, None);
        };
        let path = PathBuf::from(folder);
        let health = health::probe(&path);
        if !health.is_ok() {
            let reason = match &health {
                ProjectHealth::Missing => format!("{folder} is not there"),
                ProjectHealth::NotADirectory => format!("{folder} is not a folder"),
                ProjectHealth::Unreadable(reason) => reason.clone(),
                ProjectHealth::Ok => unreachable!("the branch above tested for this"),
            };
            self.tool_error(client, Some(project_id), reason);
            return None;
        }
        Some(path)
    }

    /// Say why a pane was not started, and re-probe when the folder itself is the reason.
    fn refuse_spawn(
        &mut self,
        client: ClientId,
        project_id: ProjectId,
        error: String,
        reprobe: bool,
    ) {
        tracing::warn!("refusing a workspace in project {project_id}: {error}");
        self.host.send(
            To::Client(client),
            Message::ProjectError {
                project_id: Some(project_id),
                error,
            },
        );
        if reprobe {
            let replies = self.projects.refresh(project_id);
            self.answer(client, replies);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::harness::{CachedLevel, CachedModel};
    use kubiq_proto::conversation::{ConfigCategory, ConfigValue};

    #[test]
    fn unique_name_counts_from_the_second_occurrence_and_reuses_the_first_free_one() {
        assert_eq!(unique_name("claude", &[]), "claude");
        assert_eq!(unique_name("claude", &["claude".to_string()]), "claude 2");
        assert_eq!(
            unique_name("claude", &["claude".to_string(), "claude 2".to_string()]),
            "claude 3"
        );
        // A closed "claude 2" is reused rather than skipped to "claude 4".
        assert_eq!(
            unique_name("claude", &["claude".to_string(), "claude 3".to_string()]),
            "claude 2"
        );
        assert_eq!(unique_name("claude", &["codex".to_string()]), "claude");
    }

    /// The user's own command is what the version and the model list come from.
    #[cfg(unix)]
    #[test]
    fn a_probe_runs_the_users_own_command() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake");
        std::fs::write(
            &script,
            "case \"$1\" in\n--version) echo 9.9 ;;\nmodels) echo from/fake ;;\nesac\n",
        )
        .unwrap();
        let cache = FileHarnessCache::new(dir.path().join("cache"));
        let commands = |line: String| BTreeMap::from([("opencode".to_string(), line)]);

        let works = commands(format!("sh {}", script.display()));
        let (models, error) = probe_harness("opencode", "", &works, &cache);
        assert_eq!(error, None);
        assert_eq!(models[0].id, "from/fake");

        let broken = commands(dir.path().join("none").display().to_string());
        let (models, error) = probe_harness("opencode", "", &broken, &cache);
        assert!(models.is_empty());
        assert!(error.unwrap().contains("not found"));
    }

    fn model_with_levels(id: &str, default: bool) -> CachedModel {
        CachedModel {
            id: id.to_string(),
            description: None,
            default,
            levels: vec![CachedLevel {
                value: "high".to_string(),
                label: "High".to_string(),
                description: None,
            }],
            default_level: None,
        }
    }

    /// A model offering exactly the levels named — the existing `model_with_levels` fixes one
    /// level and a default flag, which the launch-pick rules need to vary independently.
    fn model_offering(id: &str, levels: &[&str]) -> CachedModel {
        CachedModel {
            id: id.to_string(),
            description: None,
            default: false,
            levels: levels
                .iter()
                .map(|value| CachedLevel {
                    value: (*value).to_string(),
                    label: (*value).to_string(),
                    description: None,
                })
                .collect(),
            default_level: None,
        }
    }

    fn model_without_levels(id: &str) -> CachedModel {
        CachedModel {
            id: id.to_string(),
            description: None,
            default: false,
            levels: Vec::new(),
            default_level: None,
        }
    }

    #[test]
    fn model_config_option_with_no_models_offers_a_default_fallback() {
        let option = model_config_option(&[], "");
        assert_eq!(option.id, "model");
        let ConfigValue::Select { current, choices } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(current, "");
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].name, "Default");
    }

    #[test]
    fn model_config_option_preselects_a_remembered_model() {
        let models = [
            model_with_levels("sonnet", true),
            model_without_levels("haiku"),
        ];
        let option = model_config_option(&models, "haiku");
        let ConfigValue::Select { current, .. } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(current, "haiku");
    }

    #[test]
    fn model_config_option_falls_back_to_the_default_when_the_remembered_model_is_gone() {
        let models = [
            model_with_levels("sonnet", true),
            model_without_levels("haiku"),
        ];
        // "opus" was remembered but this catalogue no longer offers it.
        let option = model_config_option(&models, "opus");
        let ConfigValue::Select { current, .. } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(current, "sonnet", "falls back to the harness default");
    }

    #[test]
    fn thinking_config_option_is_none_for_a_model_with_no_levels() {
        let models = [model_without_levels("gpt-5-chat-latest")];
        assert!(thinking_config_option(&models, "gpt-5-chat-latest", "").is_none());
    }

    #[test]
    fn thinking_config_option_is_none_when_there_are_no_models_at_all() {
        assert!(thinking_config_option(&[], "anything", "").is_none());
    }

    #[test]
    fn thinking_config_option_matches_the_chosen_models_levels() {
        let models = [
            model_with_levels("sonnet", true),
            model_without_levels("haiku"),
        ];
        let option = thinking_config_option(&models, "sonnet", "").expect("sonnet has levels");
        assert_eq!(option.id, "thinking");
        assert_eq!(option.category, Some(ConfigCategory::ThoughtLevel));
        let ConfigValue::Select { choices, .. } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].value, "high");

        // The other model in the same catalogue has no levels: choosing it produces none.
        assert!(thinking_config_option(&models, "haiku", "").is_none());
    }

    #[test]
    fn thinking_config_option_preselects_a_remembered_level_the_model_accepts() {
        let models = [model_with_levels("sonnet", true)];
        let option = thinking_config_option(&models, "sonnet", "high").expect("sonnet has levels");
        let ConfigValue::Select { current, .. } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(current, "high");
    }

    #[test]
    fn thinking_config_option_drops_a_remembered_level_the_model_does_not_accept() {
        let models = [model_with_levels("sonnet", true)];
        // "sonnet" here only accepts "high" (see `model_with_levels`) — a remembered "low" from
        // some other model must not be offered.
        let option = thinking_config_option(&models, "sonnet", "low").expect("sonnet has levels");
        let ConfigValue::Select { current, .. } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(
            current, "high",
            "falls back to the model's own default level"
        );
    }

    #[test]
    fn mode_config_option_is_none_for_a_harness_with_no_modes() {
        assert!(mode_config_option("opencode", "").is_none());
    }

    #[test]
    fn mode_config_option_carries_claude_codes_modes() {
        let option = mode_config_option("claude-code", "").expect("claude-code has modes");
        assert_eq!(option.id, "mode");
        assert_eq!(option.category, Some(ConfigCategory::Mode));
        let ConfigValue::Select { current, choices } = option.value else {
            panic!("expected a Select value");
        };
        assert_eq!(current, "", "no mode is preselected");
        assert!(choices.iter().any(|c| c.value == "plan"));
    }

    #[test]
    fn build_config_options_includes_mode_and_thinking_when_the_harness_and_model_offer_them() {
        let models = [model_with_levels("sonnet", true)];
        let options = build_config_options("claude-code", &models, "sonnet", "", "");
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert!(ids.contains(&"model"));
        assert!(ids.contains(&"mode"));
        assert!(ids.contains(&"thinking"));
    }

    #[test]
    fn build_config_options_omits_thinking_for_a_model_with_no_levels() {
        let models = [model_without_levels("gpt-5-chat-latest")];
        let options = build_config_options("codex", &models, "gpt-5-chat-latest", "", "");
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert!(ids.contains(&"model"));
        assert!(ids.contains(&"mode"));
        assert!(!ids.contains(&"thinking"));
    }

    /// The rule that decides whether a model pick is worth answering. A model whose reasoning
    /// levels differ has to be re-advertised — offering the previous model's levels is the lie
    /// this whole design exists to prevent — and the answer is the complete set, not just the
    /// picker that changed.
    #[test]
    fn a_model_pick_that_changes_the_levels_is_re_advertised() {
        let models = [
            model_offering("thinker", &["low", "high"]),
            model_without_levels("chatter"),
        ];
        let options =
            config_options_after_model_pick("codex", &models, "thinker", "high", "chatter")
                .expect("dropping the reasoning knob has to reach the window");
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert!(
            ids.contains(&"model"),
            "the set has to be complete: {ids:?}"
        );
        assert!(
            !ids.contains(&"thinking"),
            "chatter has no levels, so no picker: {ids:?}"
        );
    }

    /// And the other half: two models with the same levels leave nothing to say. The window set
    /// `current` itself when it sent the pick, and the model and mode lists cannot change by
    /// picking a model — so the message would only redraw the picker already on screen.
    #[test]
    fn a_model_pick_that_changes_nothing_says_nothing() {
        let models = [
            model_offering("one", &["low", "high"]),
            model_offering("two", &["low", "high"]),
        ];

        assert!(config_options_after_model_pick("codex", &models, "one", "", "two").is_none());
        // Confirming the model already showing is the same nothing.
        assert!(config_options_after_model_pick("codex", &models, "one", "", "one").is_none());
    }

    /// A model change resets thinking to the new model's own default, so a pick made while a
    /// non-default level was showing has to say so even when the level *lists* match.
    #[test]
    fn a_model_pick_that_resets_a_chosen_level_is_re_advertised() {
        let models = [
            model_offering("one", &["low", "high"]),
            model_offering("two", &["low", "high"]),
        ];

        assert!(config_options_after_model_pick("codex", &models, "one", "high", "two").is_some());
    }

    #[test]
    fn build_config_options_omits_mode_for_a_harness_with_none() {
        let models = [model_without_levels("some-model")];
        let options = build_config_options("opencode", &models, "some-model", "", "");
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert!(ids.contains(&"model"));
        assert!(!ids.contains(&"mode"));
    }

    // ── lifecycle: unload / resume, white-box ────────────────────────
    //
    // These drive `Coordinator`'s methods directly rather than over the bus, because getting a
    // genuinely *live* conversation the honest way needs a real, installed harness binary — the
    // rest of this file's tests never do that even for `claude-code`/`codex` (see
    // `a_launch_that_fails_keeps_the_agent_closable_and_retryable` in `tests/coordinator.rs`, which
    // forces a failure with a bad account rather than depend on one). `test_support::Idle`
    // supplies a `Conversation` whose pump is genuinely alive — blocked in `next_event` — without
    // a process behind it, which is all `unload_conversation`/`resume_conversation` ever look at.

    use crate::conversation::test_support::Idle;
    use crate::store::memory::{
        MemoryPreferenceStore, MemoryProjectStore, MemorySettingsStore, MemoryTaskStore,
    };
    use kubiq_proto::ask::AskOutcome;
    use kubiq_proto::bus;
    use kubiq_proto::ids::{ProjectId, SessionId};
    use kubiq_proto::work::{Activity, WorkAgent, WorkSession};

    fn test_coordinator() -> (Coordinator, kubiq_proto::bus::Client) {
        let (hub, host) = bus::hub();
        let root_dir = tempfile::TempDir::new().unwrap();
        let root = ConfigRoot {
            path: root_dir.path().to_path_buf(),
            source: crate::config::RootSource::Flag,
        };
        let (projects, pending) = crate::projects::Projects::open(
            root.path.clone(),
            Box::new(MemoryProjectStore::new()),
            Box::new(MemoryPreferenceStore::new()),
        );
        // The directory has to outlive the coordinator that is writing into it.
        std::mem::forget(root_dir);
        let work = Work::open(Box::new(MemoryTaskStore::new()));
        let settings = Settings::open(Box::new(MemorySettingsStore::new()));
        let coordinator = Coordinator::new(
            host,
            root,
            projects,
            work,
            settings,
            crate::tasksrc::Registry::with_defaults(),
            crate::runners::Registry::with_defaults(),
            pending,
            crate::drone_modes::DroneModes::new(None, Default::default()),
            crate::runbook::Registry::new(),
            crate::mcp::ext::Registry::new(),
            kubiq_test::adapter::Registry::default(),
            crate::discovery::Registry::new(),
            crate::data::Registry::new(),
            crate::figures::Registry::with_defaults(),
            false,
        );
        let client = hub.connect();
        (coordinator, client)
    }

    /// An extension handler that answers every message with its own payload.
    struct Echo;

    impl crate::ext::Handler for Echo {
        fn id(&self) -> &str {
            "test.echo"
        }

        fn handle(&mut self, ctx: crate::ext::Ctx, message: kubiq_proto::ext::ExtMessage) {
            ctx.asker.send(Message::Ext(message));
        }
    }

    /// An extension handler that panics on every message.
    struct Boom;

    impl crate::ext::Handler for Boom {
        fn id(&self) -> &str {
            "test.boom"
        }

        fn handle(&mut self, _: crate::ext::Ctx, _: kubiq_proto::ext::ExtMessage) {
            panic!("boom");
        }
    }

    /// `D265`: an `Ext` message reaches the handler registered under its id, which answers the
    /// window that asked. A message for an id nobody registered, and one whose handler panics,
    /// is answered with a refusal, and the coordinator lives on. A refusal is never answered.
    #[test]
    fn an_ext_message_reaches_its_handler_and_the_answer_reaches_the_asker() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.exts.register(Box::new(Echo));
        coordinator.exts.register(Box::new(Boom));
        let ext = kubiq_proto::ext::ExtMessage::new("test.echo", &42u32).unwrap();
        coordinator.dispatch(client.id(), Message::Ext(ext.clone()));
        let other = kubiq_proto::ext::ExtMessage::new("test.nobody", &1u32).unwrap();
        coordinator.dispatch(client.id(), Message::Ext(other.clone()));
        coordinator.dispatch(client.id(), Message::Ext(other.refusal("x")));
        let boom = kubiq_proto::ext::ExtMessage::new("test.boom", &1u32).unwrap();
        coordinator.dispatch(client.id(), Message::Ext(boom));
        let answers: Vec<_> = drain_all(&client)
            .into_iter()
            .filter_map(|message| match message {
                Message::Ext(ext) => Some(ext),
                _ => None,
            })
            .collect();
        assert_eq!(answers.len(), 3, "{answers:?}");
        assert_eq!(answers[0], ext);
        assert_eq!(answers[1].ext, "test.nobody");
        assert!(answers[1].refused.is_some());
        assert_eq!(answers[2].ext, "test.boom");
        assert!(answers[2].refused.is_some());
    }

    /// An extension handler that opens a pane for each message, and reports what it is told.
    #[cfg(unix)]
    struct Opens;

    #[cfg(unix)]
    impl crate::ext::Handler for Opens {
        fn id(&self) -> &str {
            "test.opens"
        }

        fn handle(&mut self, ctx: crate::ext::Ctx, message: kubiq_proto::ext::ExtMessage) {
            let program: String = message.decode().unwrap();
            ctx.panes.open(crate::ext::PaneRequest {
                tag: "t".into(),
                program: pty::Program::plain(program, vec!["-c".into(), "exit 3".into()]),
                cwd: None,
            });
        }

        fn pane_opened(
            &mut self,
            ctx: crate::ext::Ctx,
            tag: &str,
            opened: Result<crate::ext::OpenedPane, String>,
        ) {
            let mut said =
                kubiq_proto::ext::ExtMessage::new("test.opens", &(tag, opened.is_ok())).unwrap();
            said.pane_id = opened.ok().map(|opened| opened.pane_id);
            ctx.asker.send(Message::Ext(said));
        }

        fn pane_ended(&mut self, ctx: crate::ext::Ctx, tag: &str, _: PaneId, code: Option<i32>) {
            let said = kubiq_proto::ext::ExtMessage::new("test.opens", &(tag, code)).unwrap();
            ctx.asker.send(Message::Ext(said));
        }
    }

    /// `D308`: a pane a handler asks for is announced to it, belongs to the asking window, and is
    /// reported once with its exit code when the window closes it.
    #[cfg(unix)]
    #[test]
    fn an_extension_opens_a_pane_and_hears_of_its_end() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.exts.register(Box::new(Opens));
        let ask = |program: &str| {
            Message::Ext(kubiq_proto::ext::ExtMessage::new("test.opens", &program).unwrap())
        };
        let said = |messages: Vec<Message>| -> Vec<kubiq_proto::ext::ExtMessage> {
            messages
                .into_iter()
                .filter_map(|message| match message {
                    Message::Ext(ext) => Some(ext),
                    _ => None,
                })
                .collect()
        };
        coordinator.dispatch(client.id(), ask("/no/such/program"));
        coordinator.collect_ext_panes();
        let refused = said(drain_all(&client));
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].decode(), Ok(("t".to_string(), false)));

        coordinator.dispatch(client.id(), ask("/bin/sh"));
        coordinator.collect_ext_panes();
        let opened = said(drain_all(&client));
        assert_eq!(opened[0].decode(), Ok(("t".to_string(), true)));
        let pane_id = opened[0].pane_id.unwrap();
        assert_eq!(coordinator.owners.get(&pane_id), Some(&client.id()));
        let exit = coordinator.ext_panes[&pane_id].exit.clone();
        for _ in 0..500 {
            if exit.get().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        coordinator.dispatch(client.id(), Message::CloseWorkspace { pane_id });
        let ended = said(drain_all(&client));
        assert_eq!(ended.len(), 1, "{ended:?}");
        assert_eq!(ended[0].decode(), Ok(("t".to_string(), Some(3))));
        assert!(coordinator.ext_panes.is_empty());
    }

    /// A `Store*` request reaches the store family, and its answer reaches the asker.
    #[test]
    fn a_store_request_reaches_the_store_family() {
        let (mut coordinator, client) = test_coordinator();
        let project_id = ProjectId::generate();
        coordinator.dispatch(client.id(), Message::StoreDrivers { project_id });
        let listed = drain_all(&client)
            .into_iter()
            .any(|message| matches!(message, Message::StoreDriversListed { .. }));
        assert!(listed);
    }

    #[test]
    fn a_pane_handle_and_a_conversation_name_share_one_namespace() {
        let (mut coordinator, client) = test_coordinator();
        let (_, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        // A harness pane in the same project, and one in another that must not count.
        let pane = PaneId::generate();
        coordinator.pane_projects.insert(pane, project_id);
        coordinator.pane_handles.insert(pane, "fake 2".to_string());
        let elsewhere = PaneId::generate();
        coordinator
            .pane_projects
            .insert(elsewhere, ProjectId::generate());
        coordinator
            .pane_handles
            .insert(elsewhere, "fake 3".to_string());

        let mut taken = coordinator.taken_names(project_id);
        taken.sort();
        assert_eq!(taken, vec!["fake".to_string(), "fake 2".to_string()]);
        assert_eq!(unique_name("fake", &taken), "fake 3");
    }

    /// Register everything a live conversation needs — a `WorkAgent`, an owner, a launch recipe
    /// with an `agent_type` no real harness answers to (so a relaunch attempt fails at once rather
    /// than spawning anything), and a genuinely live `Conversation` pumping `Idle`, seeded to
    /// `last_seq`. Returns the agent and project ids.
    fn seed_live_conversation(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
        last_seq: u64,
    ) -> (AgentId, ProjectId) {
        let (agent_id, project_id, _) =
            seed_live_conversation_writing(coordinator, client, last_seq);
        (agent_id, project_id)
    }

    /// The same, handing back the far end of the fake harness: what a test that has to prove
    /// something was *written to the agent* — a prompt out of an answered dialog — reads.
    fn seed_live_conversation_writing(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
        last_seq: u64,
    ) -> (
        AgentId,
        ProjectId,
        crate::conversation::test_support::Written,
    ) {
        let agent_id = AgentId::generate();
        let project_id = ProjectId::generate();
        let session_id = SessionId::generate();

        let agent = WorkAgent {
            id: agent_id,
            session: session_id,
            task: None,
            parent: None,
            name: "fake".to_string(),
            summary: None,
            title: None,
            definition: None,
            activity: Activity::Thinking,
            branch: String::new(),
            tokens: 0.0,
            harness: "Fake".to_string(),
            account: String::new(),
            model: String::new(),
            context_pct: 0,
            persistent: false,
            accept_all: false,
            restorable: false,
            debug_dump: None,
            run_dir: None,
            config_dir: None,
            control: Default::default(),
            thread: Vec::new(),
        };
        let session = WorkSession {
            id: session_id,
            name: "s".to_string(),
            branch: String::new(),
            worktree: false,
        };
        coordinator
            .work
            .lock()
            .add_live_agent(project_id, agent, session);
        coordinator
            .conversation_owners
            .insert(agent_id, (client.id(), project_id));
        coordinator.pending_conversations.insert(
            agent_id,
            PendingConversation {
                project_id,
                agent_type: "not-a-real-harness".to_string(),
                account: None,
                definition: None,
                bare: false,
                cwd: std::path::PathBuf::from("."),
                chosen_model: None,
                chosen_thinking: None,
                chosen_mode: None,
                catalogue: Vec::new(),
                next_seq: last_seq,
                opening_prompt: None,
                named: false,
                harness_title: None,
                resume: None,
                fork: false,
                redraw: false,
                mcps: Vec::new(),
                skills: Vec::new(),
                extra_rw: Vec::new(),
                policies: Vec::new(),
                exact: false,
                remote: None,
                system_prompt: None,
                opening: None,
            },
        );
        let mailbox = coordinator.host.mailbox(To::Client(client.id()));
        let bridge = Idle::new();
        let written = bridge.written();
        let conversation = Conversation::start(
            agent_id,
            Box::new(bridge),
            mailbox,
            last_seq,
            None,
            None,
            false,
            ConvFlags::new(agent_id, false, false),
            Some(crate::conversation::AskFire {
                armed: coordinator.armed.clone(),
                voice: coordinator.host.voice(),
            }),
            None,
            Default::default(),
        );
        coordinator.conversations.insert(agent_id, conversation);

        (agent_id, project_id, written)
    }

    fn drain_all(client: &kubiq_proto::bus::Client) -> Vec<Message> {
        std::iter::from_fn(|| {
            client
                .from_host()
                .recv_timeout(Duration::from_millis(200))
                .ok()
        })
        .collect()
    }

    /// A project in the catalogue with `spec.md` in it, and its file document bound to `agent`.
    fn bound_spec(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
        agent: AgentId,
    ) -> kubiq_proto::plan::DocumentHandle {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::mem::forget(dir);
        std::fs::write(root.join("spec.md"), "# Spec\n\nOne.\n\nTwo.\n").unwrap();
        let replies = coordinator.projects.add(
            &root.to_string_lossy(),
            None,
            None,
            None,
            false,
            Default::default(),
        );
        let project_id = replies
            .iter()
            .find_map(|reply| match reply.message() {
                Message::ProjectAdded { project } => Some(project.record.id),
                _ => None,
            })
            .expect("the project was added");
        let doc = kubiq_proto::plan::DocumentHandle::File {
            project_id,
            rel_path: "spec.md".to_string(),
        };
        coordinator.dispatch(
            client.id(),
            Message::SetDocAgent {
                doc: doc.clone(),
                agent_id: Some(agent),
            },
        );
        doc
    }

    fn block_ids(
        coordinator: &Coordinator,
        doc: &kubiq_proto::plan::DocumentHandle,
    ) -> Vec<kubiq_proto::ids::BlockId> {
        let root = PathBuf::from(&coordinator.projects.record(doc.project_id()).unwrap().path);
        let target = crate::plan::Target::resolve(doc, &root).unwrap();
        let (blocks, _, _) = coordinator.plans.lock().annotation_list(&target).unwrap();
        blocks.into_iter().map(|block| block.id).collect()
    }

    fn doc_prompts(written: &crate::conversation::test_support::Written) -> Vec<String> {
        written
            .lock()
            .unwrap()
            .iter()
            .filter(|input| matches!(input, agent_manager::io::AgentInput::Prompt { .. }))
            .map(|input| format!("{input:?}"))
            .collect()
    }

    /// Auto-send off: an addressed comment and a reply queue nothing and reach nobody — the
    /// threads wait on the document — and the user's Ask agent then sends both in one prompt.
    #[test]
    fn with_auto_send_off_threads_wait_until_the_user_asks_and_go_in_one_prompt() {
        let (mut coordinator, client) = test_coordinator();
        let (agent, _, written) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let doc = bound_spec(&mut coordinator, &client, agent);
        let blocks = block_ids(&coordinator, &doc);
        let addressed = Some(kubiq_proto::work::Addressee::Agent);
        for (block, text) in [(blocks[1], "first point"), (blocks[2], "second point")] {
            coordinator.dispatch(
                client.id(),
                Message::AnnotatePlan {
                    doc: doc.clone(),
                    block_id: block,
                    quote: None,
                    text: text.to_string(),
                    marks: Vec::new(),
                    to: addressed,
                },
            );
        }
        coordinator.flush_doc_queue();
        assert!(
            !coordinator.doc_queue.has(agent),
            "nothing queued with auto-send off"
        );
        assert!(doc_prompts(&written).is_empty(), "nothing delivered");

        coordinator.dispatch(
            client.id(),
            Message::AskDocAgent {
                doc: doc.clone(),
                annotation_ids: Vec::new(),
            },
        );
        let sent = doc_prompts(&written);
        assert_eq!(sent.len(), 1, "one coalesced prompt");
        assert!(sent[0].contains("first point") && sent[0].contains("second point"));
        assert!(!coordinator.doc_queue.has(agent));
    }

    /// An agent that is not running keeps what was asked of it, honestly reported, and gets it the
    /// moment its conversation is back up and idle — the launch `autostart_doc_agent` asks for.
    #[test]
    fn a_queue_for_an_agent_not_running_waits_and_flushes_once_it_is_up() {
        use kubiq_proto::plan::DocDelivery;
        let (mut coordinator, client) = test_coordinator();
        let (agent, _) = seed_live_conversation(&mut coordinator, &client, 0);
        let doc = bound_spec(&mut coordinator, &client, agent);
        let blocks = block_ids(&coordinator, &doc);
        coordinator.unload_conversation(client.id(), agent);
        drain_all(&client);

        coordinator.dispatch(
            client.id(),
            Message::AnnotatePlan {
                doc: doc.clone(),
                block_id: blocks[1],
                quote: None,
                text: "while you were away".to_string(),
                marks: Vec::new(),
                to: None,
            },
        );
        coordinator.dispatch(
            client.id(),
            Message::AskDocAgent {
                doc: doc.clone(),
                annotation_ids: Vec::new(),
            },
        );
        // The test harness is not one the host can launch, so the autostart leaves it down.
        assert!(coordinator.doc_queue.has(agent), "the entry waits");
        assert!(drain_all(&client).iter().any(|message| matches!(
            message,
            Message::DocAgentQueue { pending, state: DocDelivery::NotRunning, .. }
                if pending.len() == 1
        )));

        // What a successful launch leaves behind: a live, idle conversation.
        let bridge = crate::conversation::test_support::Idle::new();
        let written = bridge.written();
        let mailbox = coordinator.host.mailbox(To::Client(client.id()));
        let conversation = Conversation::start(
            agent,
            Box::new(bridge),
            mailbox,
            0,
            None,
            None,
            false,
            ConvFlags::new(agent, false, false),
            None,
            None,
            Default::default(),
        );
        coordinator.conversations.insert(agent, conversation);
        coordinator.flush_doc_queue();
        let sent = doc_prompts(&written);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("while you were away"));
    }

    /// An event of a space goes to a conversation of its project that runs, and it starts none
    /// (`D339`).
    #[test]
    fn an_event_of_a_space_reaches_a_conversation_and_starts_none() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);
        let event = |text: &str| Message::QueueDocEvent {
            project_id,
            agent_id,
            event: kubiq_cells::DocEvent {
                doc: "/work/board".into(),
                server: kubiq_cells::SPACES.into(),
                text: text.into(),
            },
        };
        // The harness ends with its turn, so the agent has to read the events itself.
        assert!(!coordinator.hears_spaces(project_id, agent_id));
        coordinator.dispatch(client.id(), event("event `early`"));
        assert!(doc_prompts(&written).is_empty());

        let pending = coordinator.pending_conversations.get_mut(&agent_id);
        pending.unwrap().agent_type = "claude-code".into();
        assert!(coordinator.hears_spaces(project_id, agent_id));
        assert!(!coordinator.hears_spaces(ProjectId::generate(), agent_id));
        assert!(!coordinator.hears_spaces(project_id, AgentId::generate()));
        // An agent that the user stopped gets nothing before the user speaks to it (`D334`).
        coordinator
            .crew
            .change(agent_id, |member| member.held = true);
        coordinator.dispatch(client.id(), event("event `saved`"));
        coordinator.flush_doc_queue();
        assert!(doc_prompts(&written).is_empty());
        coordinator.crew.user_spoke(agent_id);
        coordinator.flush_doc_queue();
        let sent = doc_prompts(&written);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("Not from the user") && sent[0].contains("event `saved`"));

        coordinator.unload_conversation(client.id(), agent_id);
        coordinator.dispatch(client.id(), event("event `late`"));
        assert!(!coordinator.doc_queue.has(agent_id));
        assert!(!coordinator.conversations.contains_key(&agent_id));
    }

    /// The doc queue (`D207`) holds a comment while the agent is mid-turn, and the run loop's
    /// flush delivers it once the turn ends — composed from the sidecar as it reads then.
    #[test]
    fn a_queued_doc_comment_waits_for_the_turn_and_is_delivered_when_it_ends() {
        use kubiq_proto::plan::DocDelivery;
        let (mut coordinator, client) = test_coordinator();
        let (agent, project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);
        let task = {
            let mut work = coordinator.work.lock();
            let replies = work.create(project, "a mission".to_string(), None);
            let id = replies
                .iter()
                .find_map(|reply| match reply.message() {
                    Message::TaskCreated { task, .. } => Some(task.id),
                    _ => None,
                })
                .unwrap();
            work.set_field(
                project,
                id,
                kubiq_proto::messages::TaskField::Level(Some(kubiq_proto::work::Level::Mission)),
            );
            id
        };
        let target = crate::plan::Target::plan(project, task);
        let replies = {
            let mut plans = coordinator.plans.lock();
            plans.save(
                &target,
                "# Plan\n\nShip it.".to_string(),
                &crate::plan::Saver::human(),
                None,
            );
            let (blocks, _, _) = plans.annotation_list(&target).unwrap();
            plans.set_agent(&target, Some(agent));
            plans.annotate(
                &target,
                blocks[1].id,
                None,
                kubiq_proto::work::CommentAuthor::User,
                "first draft".to_string(),
                Vec::new(),
                Some(kubiq_proto::work::Addressee::Agent),
            )
        };
        let (_, queued) = crate::plan::queued_from(&replies, None).unwrap();
        let prompts = |written: &crate::conversation::test_support::Written| {
            written
                .lock()
                .unwrap()
                .iter()
                .filter(|input| matches!(input, agent_manager::io::AgentInput::Prompt { .. }))
                .map(|input| format!("{input:?}"))
                .collect::<Vec<_>>()
        };

        // The agent is mid-turn: the comment waits.
        coordinator.conversations[&agent]
            .prompt("the user's own turn".to_string())
            .unwrap();
        coordinator.doc_queue.push(agent, queued.clone());
        coordinator.deliver_doc_queue(agent, project);
        coordinator.flush_doc_queue();
        assert_eq!(prompts(&written).len(), 1, "nothing delivered mid-turn");
        let told = drain_all(&client);
        assert!(told.iter().any(|message| matches!(
            message,
            Message::DocAgentQueue { pending, state: DocDelivery::Waiting, .. } if pending.len() == 1
        )));

        // Edited while it waited, then the turn ends: the flush delivers it as it reads now.
        coordinator.plans.lock().edit_comment(
            &target,
            queued.annotation_id,
            queued.comment_ids[0],
            "final words".to_string(),
        );
        coordinator.conversations[&agent].end_turn_for_test();
        coordinator.flush_doc_queue();
        let sent = prompts(&written);
        assert_eq!(sent.len(), 2, "delivered once the turn ended");
        assert!(sent[1].contains("final words") && !sent[1].contains("first draft"));
        assert!(!coordinator.doc_queue.has(agent));
        assert!(
            coordinator.conversations[&agent].busy(),
            "the delivery opened a turn"
        );
    }

    #[test]
    fn unload_removes_the_live_conversation_and_sends_no_conversation_ended() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 5);

        coordinator.unload_conversation(client.id(), agent_id);

        assert!(
            !coordinator.conversations.contains_key(&agent_id),
            "the pump is gone"
        );
        assert!(
            coordinator
                .work
                .lock()
                .live_agent_names(project_id)
                .contains(&"fake".to_string()),
            "the WorkAgent stays: unload is not delete"
        );
        let pending = coordinator
            .pending_conversations
            .get(&agent_id)
            .expect("the launch recipe stays, for a resume or the next PromptAgent");
        assert_eq!(
            pending.next_seq, 6,
            "one past the pump's last seq, so a relaunch continues rather than restarts it"
        );

        let messages = drain_all(&client);
        assert_eq!(
            messages.len(),
            1,
            "exactly one lifecycle message: {messages:?}"
        );
        assert!(matches!(
            &messages[0],
            Message::ConversationUnloaded { agent_id: id } if *id == agent_id
        ));
    }

    /// A live conversation that `Coordinator::unload_idle` may take: a harness with a bridge of its
    /// own, and a session to resume.
    fn seed_resumable(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
    ) -> (AgentId, ProjectId) {
        let (agent_id, project_id) = seed_live_conversation(coordinator, client, 5);
        let pending = coordinator
            .pending_conversations
            .get_mut(&agent_id)
            .unwrap();
        pending.agent_type = "claude-code".to_string();
        pending.resume = Some("session".to_string());
        (agent_id, project_id)
    }

    #[test]
    fn a_conversation_idle_for_longer_than_the_setting_is_unloaded() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);

        coordinator.conversations[&agent_id].age_for_test(Duration::from_secs(59 * 60));
        coordinator.unload_idle();
        assert!(coordinator.conversations.contains_key(&agent_id), "59 min");

        coordinator.conversations[&agent_id].age_for_test(Duration::from_secs(2 * 60));
        coordinator.unload_idle();
        assert!(!coordinator.conversations.contains_key(&agent_id));
        assert!(
            coordinator.pending_conversations[&agent_id]
                .resume
                .is_some(),
            "the next prompt continues the same session"
        );
        assert!(drain_all(&client).iter().any(|message| matches!(
            message,
            Message::ConversationUnloaded { agent_id: id } if *id == agent_id
        )));
    }

    #[test]
    fn zero_minutes_never_unloads_an_idle_conversation() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);
        coordinator
            .settings
            .update_host(|host| host.unload_idle_minutes = 0)
            .unwrap();
        coordinator.conversations[&agent_id].age_for_test(Duration::from_secs(10 * 3600));
        coordinator.unload_idle();
        assert!(coordinator.conversations.contains_key(&agent_id));
    }

    /// Everything that keeps an idle conversation up: a turn, a dialog that waits for the user, and
    /// no session to come back to.
    #[test]
    fn a_conversation_that_something_waits_on_is_not_unloaded() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);
        let day = Duration::from_secs(24 * 3600);
        let stays = |coordinator: &mut Coordinator, why: &str| {
            coordinator.conversations[&agent_id].age_for_test(day);
            coordinator.unload_idle();
            assert!(coordinator.conversations.contains_key(&agent_id), "{why}");
        };

        coordinator.conversations[&agent_id]
            .prompt("work".to_string())
            .unwrap();
        stays(&mut coordinator, "a turn is in flight");
        coordinator.conversations[&agent_id].end_turn_for_test();

        coordinator.armed.arm(agent_id, Vec::new());
        stays(&mut coordinator, "a dialog waits for the user");
        coordinator.armed.close_for_agent(agent_id);

        let pending = coordinator
            .pending_conversations
            .get_mut(&agent_id)
            .unwrap();
        let session = pending.resume.take();
        stays(&mut coordinator, "there is no session to resume");

        coordinator
            .pending_conversations
            .get_mut(&agent_id)
            .unwrap()
            .resume = session;
        coordinator.unload_idle();
        assert!(!coordinator.conversations.contains_key(&agent_id));
    }

    fn a_setup() -> RunSetup {
        RunSetup {
            model: Some("opus".to_string()),
            thinking: None,
            mode: Some("plan".to_string()),
            mcps: vec!["project-info".to_string()],
            skills: vec!["review".to_string()],
            grants: vec![kubiq_proto::settings::Grant {
                path: "/shared".to_string(),
                write: true,
            }],
            policies: vec!["offline".to_string()],
        }
    }

    /// A `claude` that is not there, so a launch under test starts no process.
    fn no_claude() -> std::collections::BTreeMap<String, String> {
        [("claude-code".to_string(), "/nonexistent/claude".to_string())].into()
    }

    /// An update of a running agent stops the process, replaces the recipe and launches again on
    /// the same harness session. A harness command that does not exist proves the launch: it fails.
    #[test]
    fn an_update_of_the_setup_restarts_a_running_agent_in_the_same_session() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.agents.set_commands(no_claude());
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);

        coordinator.update_conversation_setup(client.id(), agent_id, a_setup());

        let said = drain_all(&client);
        let at = |found: &dyn Fn(&Message) -> bool| said.iter().position(found);
        let unloaded = at(&|it| matches!(it, Message::ConversationUnloaded { .. }));
        let options = at(&|it| {
            matches!(it, Message::ConversationUpdate { update, .. }
                if matches!(**update, ConvUpdate::ConfigOptions(_)))
        });
        let launched = at(&|it| matches!(it, Message::ConversationError { .. }));
        assert!(
            unloaded.is_some() && unloaded < options && options < launched,
            "stop, new answers, launch: {said:?}"
        );
        let pending = &coordinator.pending_conversations[&agent_id];
        assert_eq!(
            pending.resume.as_deref(),
            Some("session"),
            "the same session"
        );
        assert_eq!(pending.chosen_model.as_deref(), Some("opus"));
        assert_eq!(pending.chosen_mode.as_deref(), Some("plan"));
        assert_eq!(pending.mcps, vec!["project-info".to_string()]);
        assert_eq!(pending.skills, vec!["review".to_string()]);
        assert_eq!(pending.extra_rw, vec!["/shared".to_string()]);
        assert_eq!(pending.policies, vec!["offline".to_string()]);
        assert!(pending.exact);
    }

    /// An ACP agent that never said it can load a session starts a new one. Its old id would make
    /// each launch fail, and the question says that the memory goes.
    #[test]
    fn an_update_of_an_agent_that_cannot_load_a_session_drops_the_session_id() {
        let (mut coordinator, client) = test_coordinator();
        let missing = "/nonexistent/claude-code-acp".to_string();
        coordinator
            .agents
            .set_commands([("claude-code-acp".to_string(), missing)].into());
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);
        let pending = coordinator
            .pending_conversations
            .get_mut(&agent_id)
            .unwrap();
        pending.agent_type = "claude-code-acp".to_string();
        let pending = pending.clone();
        assert!(coordinator.agents.speaks_acp("claude-code-acp"));
        assert!(!coordinator.session_returns(&pending));

        coordinator.update_conversation_setup(client.id(), agent_id, a_setup());
        assert_eq!(coordinator.pending_conversations[&agent_id].resume, None);
    }

    /// An agent that does not run takes the new setup and stays stopped. The row keeps it, so a
    /// restart of the host launches with it.
    #[test]
    fn an_update_of_the_setup_leaves_an_unloaded_agent_stopped() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.agents.set_commands(no_claude());
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);
        let held = tempfile::TempDir::new().unwrap();
        let folder = held.path().canonicalize().unwrap();
        let project_id = add_test_project(&mut coordinator, &folder);
        {
            let pending = coordinator
                .pending_conversations
                .get_mut(&agent_id)
                .unwrap();
            pending.project_id = project_id;
            pending.cwd = folder;
        }
        coordinator.unload_conversation(client.id(), agent_id);
        let _ = drain_all(&client);

        coordinator.update_conversation_setup(client.id(), agent_id, a_setup());

        let said = drain_all(&client);
        assert!(
            !said
                .iter()
                .any(|it| matches!(it, Message::ConversationError { .. })),
            "nothing was launched: {said:?}"
        );
        let row = conversation_record::load(&coordinator.sessions(), agent_id).unwrap();
        assert_eq!(row.mcps, vec!["project-info".to_string()]);
        assert_eq!(row.skills, vec!["review".to_string()]);
        assert_eq!(row.policies, vec!["offline".to_string()]);
        assert!(row.exact);

        // A revive from the row alone launches with the same setup.
        coordinator.pending_conversations.remove(&agent_id);
        coordinator.revive_conversation(
            client.id(),
            agent_id,
            agent_id,
            project_id,
            SessionId::generate(),
            None,
        );
        let pending = &coordinator.pending_conversations[&agent_id];
        assert_eq!(pending.mcps, vec!["project-info".to_string()]);
        assert_eq!(pending.skills, vec!["review".to_string()]);
        assert_eq!(pending.extra_rw, vec!["/shared".to_string()]);
        assert_eq!(pending.policies, vec!["offline".to_string()]);
        assert!(pending.exact);
    }

    /// "The harness's own" mode stays the answer through a revive: the wider mode of the definition
    /// does not come back.
    #[test]
    fn an_edited_mode_of_none_does_not_take_the_definitions() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.agents.set_commands(no_claude());
        coordinator
            .agents
            .save_definition(kubiq_proto::messages::AgentDefinition {
                agent_type: "claude-code".to_string(),
                mode: Some("bypassPermissions".to_string()),
                ..a_blank_definition("wide")
            })
            .unwrap();
        let (agent_id, _) = seed_resumable(&mut coordinator, &client);
        let held = tempfile::TempDir::new().unwrap();
        let folder = held.path().canonicalize().unwrap();
        let project_id = add_test_project(&mut coordinator, &folder);
        {
            let pending = coordinator
                .pending_conversations
                .get_mut(&agent_id)
                .unwrap();
            pending.project_id = project_id;
            pending.cwd = folder;
            pending.definition = Some("wide".to_string());
        }
        coordinator.unload_conversation(client.id(), agent_id);
        let setup = RunSetup {
            mode: None,
            ..a_setup()
        };
        coordinator.update_conversation_setup(client.id(), agent_id, setup);

        let revive = |coordinator: &mut Coordinator| {
            coordinator.revive_conversation(
                client.id(),
                agent_id,
                agent_id,
                project_id,
                SessionId::generate(),
                None,
            );
            coordinator.pending_conversations[&agent_id]
                .chosen_mode
                .clone()
        };
        assert_eq!(revive(&mut coordinator), None);
        // The same row with no edit takes it.
        coordinator
            .pending_conversations
            .get_mut(&agent_id)
            .unwrap()
            .exact = false;
        assert_eq!(
            revive(&mut coordinator).as_deref(),
            Some("bypassPermissions")
        );
    }

    /// The question answers with the recipe, says whether a save restarts, and answers only the
    /// window that owns the agent. That window alone may update it.
    #[test]
    fn the_setup_of_an_agent_is_told_to_its_owner_alone() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 5);
        {
            let pending = coordinator
                .pending_conversations
                .get_mut(&agent_id)
                .unwrap();
            pending.bare = true;
            pending.mcps = vec![
                "project-info".to_string(),
                crate::mcp::catalogue::KUBIQ_REMOTE.to_string(),
            ];
            pending.resume = Some("hs-1".to_string());
        }

        let (hub, _host) = bus::hub();
        let _first = hub.connect();
        let stranger = hub.connect().id();
        assert_ne!(stranger, client.id());
        coordinator.send_conversation_setup(stranger, agent_id);
        coordinator.update_conversation_setup(stranger, agent_id, a_setup());
        assert!(drain_all(&client).is_empty());
        assert!(!coordinator.pending_conversations[&agent_id].exact);

        coordinator.send_conversation_setup(client.id(), agent_id);
        let said = drain_all(&client);
        let [
            Message::ConversationSetup {
                project_id: told,
                setup,
                running,
                resumes,
                refused,
                ..
            },
        ] = said.as_slice()
        else {
            panic!("one answer: {said:?}");
        };
        assert_eq!(*told, project_id);
        assert_eq!(
            setup.mcps,
            vec!["project-info".to_string()],
            "the remote binding's own server is not the user's to untick"
        );
        assert!(*running && *resumes);
        assert_eq!(*refused, None);

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    #[test]
    fn resume_on_a_live_conversation_changes_nothing_and_spawns_no_second_pump() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);

        coordinator.resume_conversation(client.id(), agent_id);

        assert!(
            coordinator.conversations.contains_key(&agent_id),
            "still exactly the one, live conversation"
        );
        assert_eq!(coordinator.conversations.len(), 1, "no second pump");
        assert!(
            drain_all(&client).is_empty(),
            "resuming an already-live conversation must say nothing"
        );

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    #[test]
    fn prompt_agent_after_an_unload_relaunches_through_the_implicit_path() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        coordinator.unload_conversation(client.id(), agent_id);
        drain_all(&client);

        // `agent_type` cannot resolve to a real harness, so the relaunch this triggers fails at
        // once — but it must be *attempted*, which is what this proves: `PromptAgent` after an
        // unload takes the `launch_pending` branch rather than `drive`, since the agent is no
        // longer in `conversations`.
        coordinator.dispatch(
            client.id(),
            Message::PromptAgent {
                agent_id,
                text: "hi".to_string(),
            },
        );

        let error = loop {
            match client.from_host().recv_timeout(Duration::from_millis(500)) {
                Ok(Message::ConversationError {
                    agent_id: id,
                    error,
                }) if id == agent_id => break error,
                Ok(_) => continue,
                Err(_) => panic!("the relaunch attempt never answered"),
            }
        };
        assert!(
            error.contains("unknown agent type"),
            "expected an unknown-harness refusal, said {error:?}"
        );
        assert!(
            coordinator.pending_conversations.contains_key(&agent_id),
            "a failed launch keeps the recipe, so a Resume or the next prompt retries it (T-327)"
        );
        assert!(
            coordinator.drives(client.id(), agent_id),
            "and keeps the owner, so the window can still close it"
        );

        // Close after the failure is answered, not swallowed by `drives`.
        coordinator.dispatch(client.id(), Message::EndConversation { agent_id });
        assert!(
            drain_all(&client).iter().any(|message| matches!(
                message,
                Message::ConversationDeleted { agent_id: id } if *id == agent_id
            )),
            "an errored agent can be closed"
        );
    }

    /// A picker nobody touched must still launch what it was showing. The option carried the
    /// remembered model as `current`, so sending no flag would run something else — the gap this
    /// closes, and the one the picker cannot report because nothing looks wrong on screen.
    #[test]
    fn an_untouched_picker_launches_the_model_it_was_proposing() {
        let catalogue = vec![model_offering("opus", &["low", "high"])];
        let (model, thinking) = launch_picks(None, None, &catalogue, "opus", "high");
        assert_eq!(model.as_deref(), Some("opus"));
        assert_eq!(thinking.as_deref(), Some("high"));
    }

    /// An explicit pick always wins over the remembered one — otherwise choosing a model would
    /// silently do nothing when it happened to differ from last time.
    #[test]
    fn an_explicit_pick_beats_the_remembered_one() {
        let catalogue = vec![
            model_offering("opus", &["low", "high"]),
            model_offering("haiku", &["low"]),
        ];
        let (model, _) = launch_picks(Some("haiku"), None, &catalogue, "opus", "high");
        assert_eq!(model.as_deref(), Some("haiku"));
    }

    /// A remembered model the harness no longer offers must fall back to no flag at all — naming
    /// a model that is gone is a refused spawn, and the harness's own default is the honest answer.
    #[test]
    fn a_remembered_model_missing_from_the_catalogue_falls_back_to_no_flag() {
        let catalogue = vec![model_offering("opus", &["low"])];
        let (model, thinking) = launch_picks(None, None, &catalogue, "retired-model", "low");
        assert_eq!(model, None);
        assert_eq!(
            thinking, None,
            "no model resolved means no level to validate against"
        );
    }

    /// A level belongs to a model, never to a harness: one the resolved model does not accept is
    /// dropped rather than passed, matching what `thinking_config_option` refuses to offer.
    #[test]
    fn a_remembered_level_the_model_does_not_accept_is_dropped() {
        let catalogue = vec![model_offering("haiku", &["low"])];
        let (model, thinking) = launch_picks(None, None, &catalogue, "haiku", "xhigh");
        assert_eq!(model.as_deref(), Some("haiku"));
        assert_eq!(thinking, None);
    }

    /// A pick made and then abandoned — never launched — must not be remembered: `SetAgentConfig`
    /// on a pending agent only ever touches `pending_conversations`, and a launch attempt that
    /// fails before `Conversation::start` never reaches the `set_last_used` call, so the harness
    /// cache stays untouched either way.
    #[test]
    fn nothing_is_remembered_until_a_launch_actually_happens() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        coordinator.unload_conversation(client.id(), agent_id);
        drain_all(&client);

        // A pick on the now-pending agent — recorded only in `pending_conversations`.
        coordinator.dispatch(
            client.id(),
            Message::SetAgentConfig {
                agent_id,
                config_id: "model".to_string(),
                value: "some-model".to_string(),
            },
        );
        drain_all(&client);
        assert_eq!(
            coordinator.catalogue.last_used("not-a-real-harness"),
            None,
            "a pick alone must not reach the cache"
        );

        // The relaunch this triggers fails at once (`not-a-real-harness` resolves to nothing),
        // so the pick is never recorded as a launch either.
        coordinator.dispatch(
            client.id(),
            Message::PromptAgent {
                agent_id,
                text: "hi".to_string(),
            },
        );
        drain_all(&client);
        assert_eq!(
            coordinator.catalogue.last_used("not-a-real-harness"),
            None,
            "a failed launch attempt must not be remembered as a preference"
        );
    }

    #[test]
    fn ending_after_an_unload_still_removes_the_run_directory() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);

        let run_dir = coordinator.agents.agent_dir(agent_id);
        std::fs::create_dir_all(&run_dir).unwrap();

        coordinator.unload_conversation(client.id(), agent_id);
        assert!(run_dir.exists(), "unload must not touch the run directory");

        coordinator.end_conversation(agent_id, StopReason::Cancelled);
        assert!(
            !run_dir.exists(),
            "a delete after an unload still removes the run directory"
        );
        assert!(
            !coordinator
                .work
                .lock()
                .live_agent_names(project_id)
                .contains(&"fake".to_string()),
            "a delete takes the WorkAgent with it"
        );
    }

    // ── persistence: park, delete, revive ────────────────────────────

    /// Write the durable row a seeded conversation would have, and set its flag. `seed_live_conversation`
    /// inserts the recipe straight into the map, so nothing has written a row for it yet.
    fn mark_persistent(coordinator: &Coordinator, agent_id: AgentId, persistent: bool) {
        coordinator.remember_conversation(agent_id);
        let sessions = coordinator.sessions();
        let mut row = conversation_record::load(&sessions, agent_id).expect("a row was written");
        row.persistent = persistent;
        conversation_record::save(&sessions, agent_id, &row);
    }

    /// A window closing, or a harness exiting on its own, must not take a conversation the user
    /// asked to keep — the run directory *is* the harness's session store, so deleting it is
    /// deleting the conversation. Both cases go through `end_conversation`, which is why one test
    /// covers them.
    #[test]
    fn a_close_parks_a_kept_conversation_and_deletes_one_nobody_asked_to_keep() {
        for persistent in [true, false] {
            let (mut coordinator, client) = test_coordinator();
            let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
            let run_dir = coordinator.agents.agent_dir(agent_id);
            std::fs::create_dir_all(&run_dir).unwrap();
            mark_persistent(&coordinator, agent_id, persistent);

            coordinator.end_conversation(agent_id, StopReason::Cancelled);

            assert_eq!(
                run_dir.exists(),
                persistent,
                "persistent={persistent}: the run directory should have been \
                 {}",
                if persistent { "parked" } else { "deleted" }
            );
            assert!(
                conversation_record::load(&coordinator.sessions(), agent_id).is_some(),
                "a close never takes the row — only an explicit end does"
            );
        }
    }

    /// Deleting a conversation deletes all three of it: the run directory, Kubiq's row and the
    /// library's session record. A row without a directory would offer a resume that comes back
    /// empty, so none of the three may outlive the others — and this holds even for a conversation
    /// marked persistent, because `EndConversation` is the one place the user means *gone*.
    #[test]
    fn ending_a_conversation_takes_the_directory_the_row_and_the_session_record() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        let run_dir = coordinator.agents.agent_dir(agent_id);
        std::fs::create_dir_all(&run_dir).unwrap();
        mark_persistent(&coordinator, agent_id, true);
        let session_dir = coordinator.sessions().join(agent_id.to_string());
        std::fs::write(session_dir.join("meta.json"), b"{}").unwrap();

        coordinator.dispatch(client.id(), Message::EndConversation { agent_id });

        assert!(!run_dir.exists(), "the run directory goes");
        assert!(
            !session_dir.exists(),
            "so do the row and the library's record beside it"
        );
    }

    /// The figures are in the conversation's own directory: a delete takes them, and a fork gets a
    /// copy, because the history it resumes names them.
    #[test]
    fn ending_a_conversation_takes_its_figures() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_live_conversation(&mut coordinator, &client, 0);
        let attempt = || crate::figures::test_support::attempt(None);
        coordinator
            .figures
            .accept(&agent_id.to_string(), attempt())
            .unwrap();
        let dir = coordinator.sessions().join(agent_id.to_string());
        assert!(dir.join("figures").is_dir());

        coordinator.dispatch(client.id(), Message::EndConversation { agent_id });
        coordinator.figures.flush(Duration::from_secs(10));
        assert!(!dir.exists());
        assert!(
            coordinator
                .figures
                .accept(&agent_id.to_string(), attempt())
                .is_err(),
            "a call still in flight does not bring the directory back"
        );
        assert!(!dir.exists());
    }

    fn a_brief(
        coordinator: &mut Coordinator,
        agent_id: AgentId,
        project: ProjectId,
    ) -> kubiq_proto::figure::FigureId {
        let _feed = coordinator.figures.feed(agent_id);
        let ask = crate::figures::illustrator::Brief {
            title: Some("T".to_string()),
            brief: "Show it.".to_string(),
            commission: Default::default(),
            replaces: None,
            project,
        };
        coordinator
            .figures
            .brief(&agent_id.to_string(), ask)
            .unwrap()
    }

    /// Hand everything said through the host's voice to the run loop, and answer the figure
    /// changes that reached the window.
    fn changes(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
    ) -> Vec<kubiq_proto::figure::FigureState> {
        coordinator.figures.flush(Duration::from_secs(10));
        while let Ok(event) = coordinator.host.recv_timeout(Duration::from_millis(50)) {
            if let FromClient::Said { client, message } = event {
                coordinator.dispatch(client, message);
            }
        }
        client
            .from_host()
            .try_iter()
            .filter_map(|message| match message {
                Message::FigureChanged { figure, .. } => Some(figure.state),
                _ => None,
            })
            .collect()
    }

    /// A brief whose illustrator cannot start fails in words, reaches the window that owns the
    /// conversation, and is drawn again only for that window.
    #[test]
    fn an_illustrator_that_does_not_start_fails_its_figure_and_only_the_owner_retries() {
        use kubiq_proto::figure::FigureState;
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        let figure_id = a_brief(&mut coordinator, agent_id, project_id);
        coordinator.start_illustrators();
        let said = changes(&mut coordinator, &client);
        assert!(
            matches!(&said[..], [FigureState::Failed { reason }] if reason.contains("did not start")),
            "{said:?}"
        );

        let retry = Message::RetryFigure {
            agent_id,
            figure_id,
        };
        coordinator.host.voice().say(retry.clone());
        assert!(changes(&mut coordinator, &client).is_empty());
        assert!(!coordinator.figures.illustrating());
        coordinator.dispatch(client.id(), retry);
        coordinator.figures.flush(Duration::from_secs(10));
        assert!(coordinator.figures.illustrating());
        assert_eq!(
            changes(&mut coordinator, &client),
            [FigureState::Drawing],
            "the card says so at once"
        );
    }

    /// An unload, an abort, an end and a delete each stop the illustrators of the conversation.
    #[test]
    fn closing_a_conversation_stops_its_illustrators() {
        for close in [
            (|agent_id| Message::UnloadConversation { agent_id }) as fn(AgentId) -> Message,
            |agent_id| Message::AbortConversation { agent_id },
            |agent_id| Message::EndConversation { agent_id },
        ] {
            let (mut coordinator, client) = test_coordinator();
            let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
            a_brief(&mut coordinator, agent_id, project_id);
            assert!(coordinator.figures.illustrating());
            coordinator.dispatch(client.id(), close(agent_id));
            assert!(!coordinator.figures.illustrating());
        }
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        a_brief(&mut coordinator, agent_id, project_id);
        coordinator.client_gone(client.id());
        assert!(!coordinator.figures.illustrating());
    }

    fn a_canvas(coordinator: &mut Coordinator, agent_id: AgentId) -> kubiq_proto::canvas::CanvasId {
        coordinator
            .settings
            .update_host(|host| host.canvas = true)
            .unwrap();
        let _feed = coordinator.canvases.feed(agent_id);
        coordinator
            .canvases
            .open(&agent_id.to_string(), "T", "Show it.", Vec::new())
            .unwrap()
    }

    /// Everything a canvas said to the window, after the run loop had the host's voice.
    fn canvas_events(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
    ) -> Vec<kubiq_proto::canvas::CanvasEvent> {
        // The canvases share the worker of the figures.
        coordinator.figures.flush(Duration::from_secs(10));
        while let Ok(event) = coordinator.host.recv_timeout(Duration::from_millis(50)) {
            if let FromClient::Said { client, message } = event {
                coordinator.dispatch(client, message);
            }
        }
        client
            .from_host()
            .try_iter()
            .filter_map(|message| match message {
                Message::CanvasEvent { event, .. } => Some(*event),
                _ => None,
            })
            .collect()
    }

    /// A canvas agent that cannot start fails its canvas in words. Only the window that owns the
    /// conversation hears of it and drives it.
    #[test]
    fn only_the_owner_drives_a_canvas() {
        use kubiq_proto::canvas::{CanvasEvent, CanvasRequest, CanvasState};
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_live_conversation(&mut coordinator, &client, 0);
        let canvas_id = a_canvas(&mut coordinator, agent_id);
        coordinator.start_canvas_agents();
        let said = canvas_events(&mut coordinator, &client);
        let failed = said.iter().any(|event| {
            matches!(event, CanvasEvent::Changed(record)
                if matches!(&record.state, CanvasState::Failed { reason } if reason.contains("did not start")))
        });
        assert!(failed, "{said:?}");
        assert!(!coordinator.canvases.working());

        let retry = Message::Canvas {
            agent_id,
            canvas_id: canvas_id.clone(),
            request: Box::new(CanvasRequest::Retry),
        };
        // The host's voice stands for anything that is not the owner.
        coordinator.host.voice().say(retry.clone());
        assert!(canvas_events(&mut coordinator, &client).is_empty());
        assert!(!coordinator.canvases.working());
        // A window cannot say what a canvas did.
        coordinator.dispatch(
            client.id(),
            Message::CanvasEvent {
                agent_id,
                canvas_id,
                event: Box::new(CanvasEvent::Refused { reason: "x".into() }),
            },
        );
        assert!(canvas_events(&mut coordinator, &client).is_empty());

        coordinator.dispatch(client.id(), retry);
        coordinator.figures.flush(Duration::from_secs(10));
        assert!(coordinator.canvases.working());
    }

    #[test]
    fn closing_a_conversation_stops_its_canvas_agents() {
        for close in [
            (|agent_id| Message::UnloadConversation { agent_id }) as fn(AgentId) -> Message,
            |agent_id| Message::AbortConversation { agent_id },
            |agent_id| Message::EndConversation { agent_id },
        ] {
            let (mut coordinator, client) = test_coordinator();
            let (agent_id, _) = seed_live_conversation(&mut coordinator, &client, 0);
            a_canvas(&mut coordinator, agent_id);
            assert!(coordinator.canvases.working());
            coordinator.dispatch(client.id(), close(agent_id));
            assert!(!coordinator.canvases.working());
        }
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_live_conversation(&mut coordinator, &client, 0);
        a_canvas(&mut coordinator, agent_id);
        coordinator.client_gone(client.id());
        assert!(!coordinator.canvases.working());
    }

    /// The account is the conversation's. The model is too, until a brief is simple and a definition
    /// names a fast one, or a definition named `illustrator` states others.
    #[test]
    fn an_illustrator_is_picked_from_the_conversation_and_the_definitions() {
        use crate::figures::store::Detail;
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _) = seed_live_conversation(&mut coordinator, &client, 0);
        let write = |coordinator: &Coordinator, id: &str, body: &str| {
            let dir = coordinator.root.path.join("agent-definitions").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("profile.toml"), format!("id = \"{id}\"\n{body}")).unwrap();
        };
        let mut pending = coordinator.pending_conversations[&agent_id].clone();
        pending.agent_type = "claude-code".to_string();
        pending.definition = Some("writer".to_string());
        pending.chosen_model = Some("big".to_string());
        pending.chosen_thinking = Some("high".to_string());
        let picks = |coordinator: &Coordinator, detail| {
            let picks = coordinator.illustrator_picks(agent_id, &pending, detail);
            (picks.agent_type, picks.account, picks.model, picks.thinking)
        };
        let some = |text: &str| Some(text.to_string());
        let claude = || "claude-code".to_string();

        write(
            &coordinator,
            "writer",
            "harness = \"claude-code\"\naccount = \"work\"\n",
        );
        let big = (claude(), some("work"), some("big"), some("high"));
        assert_eq!(picks(&coordinator, Detail::Rich), big);
        assert_eq!(picks(&coordinator, Detail::Simple), big, "no fast model");

        write(
            &coordinator,
            "writer",
            "harness = \"claude-code\"\naccount = \"work\"\nfast_model = \"quick\"\n",
        );
        assert_eq!(picks(&coordinator, Detail::Rich), big);
        let quick = (claude(), some("work"), some("quick"), None);
        assert_eq!(picks(&coordinator, Detail::Simple), quick);

        // On another harness the conversation's model and its fast one mean nothing.
        write(
            &coordinator,
            "illustrator",
            "harness = \"codex\"\naccount = \"other\"\n",
        );
        let codex = ("codex".to_string(), some("work"), None, None);
        assert_eq!(picks(&coordinator, Detail::Rich), codex);
        assert_eq!(picks(&coordinator, Detail::Simple), codex);
    }

    /// A render goes to the window that owns the calling agent, and that window's answer releases
    /// the call. A window cannot ask for one.
    #[test]
    fn a_figure_render_goes_to_the_owner_and_its_answer_comes_back() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        while client.from_host().try_recv().is_ok() {}
        let render = |req_id| Message::FigureRender {
            project_id,
            req_id,
            ask: Box::new(kubiq_proto::figure::FigureRenderAsk {
                title: "T".to_string(),
                drawn: kubiq_proto::figure::Drawn::source_only(
                    kubiq_proto::figure::Format::Mermaid,
                    "graph TD".to_string(),
                ),
                picture: false,
            }),
        };
        // Say a message through the host's voice, and hand it to the run loop.
        fn say_as_host(coordinator: &mut Coordinator, message: Message) {
            coordinator.host.voice().say(message);
            loop {
                if let FromClient::Said { client, message } = coordinator
                    .host
                    .recv_timeout(Duration::from_secs(5))
                    .expect("the voice reaches the run loop")
                {
                    return coordinator.dispatch(client, message);
                }
            }
        }
        let commands = coordinator.browser_commands.clone();
        let (req_id, waiting) = commands.raise(&agent_id.to_string());

        coordinator.dispatch(client.id(), render(req_id));
        assert!(client.from_host().try_recv().is_err(), "a window said it");

        say_as_host(&mut coordinator, render(req_id));
        assert!(matches!(
            client.from_host().try_recv(),
            Ok(Message::FigureRender { req_id: asked, .. }) if asked == req_id
        ));

        coordinator.dispatch(
            client.id(),
            Message::FigureRendered {
                project_id,
                req_id,
                result: Err("bad arrow".to_string()),
            },
        );
        let outcome = commands.wait(req_id, &waiting, Duration::from_secs(1));
        assert!(outcome.expect("a window answered").contains("bad arrow"));

        // Nobody owns this caller and no window watches the project.
        let (req_id, waiting) = commands.raise("nobody");
        say_as_host(&mut coordinator, render(req_id));
        assert_eq!(
            commands.wait(req_id, &waiting, Duration::from_secs(1)),
            Err(crate::browser::NO_WINDOW.to_string())
        );
    }

    /// A command of a space goes to the window of the space, and to nobody when that one is gone. An
    /// agent still gets a window that shows the project.
    #[test]
    fn a_browser_command_of_a_space_goes_to_no_other_window() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        while client.from_host().try_recv().is_ok() {}
        let commands = coordinator.browser_commands.clone();
        let command = |req_id| Message::BrowserCommand {
            project_id,
            req_id,
            cmd: kubiq_proto::browser::BrowserCmd::ListTabs,
            space: None,
        };
        // This window owns the agent and has no space.
        let (req_id, waiting) = commands.raise_in(&agent_id.to_string(), Some(client.id()));
        coordinator.ask_one_window(project_id, req_id, command(req_id));
        assert_eq!(
            commands.wait(req_id, &waiting, Duration::from_secs(1)),
            Err(crate::browser::NO_WINDOW.to_string())
        );
        assert!(client.from_host().try_recv().is_err());
        let (req_id, _waiting) = commands.raise(&agent_id.to_string());
        coordinator.ask_one_window(project_id, req_id, command(req_id));
        assert!(matches!(
            client.from_host().try_recv(),
            Ok(Message::BrowserCommand { req_id: asked, .. }) if asked == req_id
        ));
    }

    /// Both of Kubiq's own flags make the same round trip the persistence one does: the durable
    /// row is what any later decision reads, the live conversation is told so it acts on it at
    /// once, and every window hears an `AgentChanged` so the menu that flipped the flag redraws
    /// with it flipped.
    #[test]
    fn accepting_all_permissions_is_written_to_the_row_and_the_live_conversation() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        coordinator.remember_conversation(agent_id);
        while client.from_host().try_recv().is_ok() {}

        coordinator.dispatch(
            client.id(),
            Message::SetConversationAcceptAll {
                agent_id,
                accept_all: true,
            },
        );

        let row = conversation_record::load(&coordinator.sessions(), agent_id).expect("a row");
        assert!(row.accept_all, "the durable row is what a launch reads");
        assert!(
            coordinator.conversations[&agent_id].flags().accept_all(),
            "the running harness's requests should be answered from this moment, not the next launch"
        );
        let sent: Vec<Message> =
            std::iter::from_fn(|| client.from_host().try_recv().ok()).collect();
        assert!(
            sent.iter().any(|message| matches!(
                message,
                Message::AgentChanged { agent, .. } if agent.id == agent_id && agent.accept_all
            )),
            "expected an AgentChanged carrying the flag, got {sent:?}"
        );
    }

    /// The live record, as the last `AgentChanged` about `agent_id` carried it.
    fn last_changed(sent: &[Message], agent_id: AgentId) -> Option<WorkAgent> {
        sent.iter().rev().find_map(|message| match message {
            Message::AgentChanged { agent, .. } if agent.id == agent_id => Some((**agent).clone()),
            _ => None,
        })
    }

    /// T-283's B1: a rename lands on the live record's `title` — never on the handle — and so
    /// survives the next `AgentChanged` some unrelated flag sends; the MCP identity follows it.
    #[test]
    fn a_rename_is_on_the_live_record_and_survives_the_next_agent_changed() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        coordinator.remember_conversation(agent_id);
        coordinator
            .agents
            .mcp_agents()
            .register(crate::mcp::AgentFacts {
                key: agent_id.to_string(),
                name: "fake".to_string(),
                ..Default::default()
            });
        while client.from_host().try_recv().is_ok() {}

        coordinator.dispatch(
            client.id(),
            Message::RenameConversation {
                agent_id,
                name: "Reviewer".to_string(),
            },
        );
        coordinator.dispatch(
            client.id(),
            Message::SetConversationAcceptAll {
                agent_id,
                accept_all: true,
            },
        );

        let sent: Vec<Message> =
            std::iter::from_fn(|| client.from_host().try_recv().ok()).collect();
        let agent = last_changed(&sent, agent_id).expect("an AgentChanged");
        assert!(agent.accept_all, "the later change is the one read");
        assert_eq!(agent.title.as_deref(), Some("Reviewer"));
        assert_eq!(agent.name, "fake", "the handle is never overwritten");
        assert_eq!(
            coordinator
                .agents
                .mcp_agents()
                .facts(&agent_id.to_string())
                .map(|facts| facts.name),
            Some("Reviewer".to_string()),
            "whoami says what the window says"
        );
        let row = conversation_record::load(&coordinator.sessions(), agent_id).expect("a row");
        assert_eq!(row.title.as_deref(), Some("Reviewer"));
    }

    /// A harness's own title lands on the live record like a naming does, and never over a
    /// rename.
    #[test]
    fn a_harness_title_is_adopted_until_the_user_renames() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        coordinator.remember_conversation(agent_id);
        let title_of = |coordinator: &Coordinator| {
            coordinator
                .work
                .lock()
                .live_agent_mut(project_id, agent_id)
                .and_then(|agent| agent.title.clone())
        };

        coordinator.conversations[&agent_id].offer_harness_title("Harness one");
        coordinator.adopt_harness_titles();
        assert_eq!(title_of(&coordinator).as_deref(), Some("Harness one"));

        coordinator.conversations[&agent_id].offer_harness_title("Harness two");
        coordinator.adopt_harness_titles();
        assert_eq!(
            title_of(&coordinator).as_deref(),
            Some("Harness two"),
            "the harness may retitle what it titled"
        );

        coordinator.dispatch(
            client.id(),
            Message::RenameConversation {
                agent_id,
                name: "Mine".to_string(),
            },
        );
        coordinator.conversations[&agent_id].offer_harness_title("Harness three");
        coordinator.adopt_harness_titles();
        assert_eq!(title_of(&coordinator).as_deref(), Some("Mine"));

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// The capture answers with the file it writes, because a window that cannot say where the
    /// traffic went is a debugging aid nobody can use.
    #[test]
    fn dumping_a_conversation_reports_the_file_it_writes() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        coordinator.remember_conversation(agent_id);
        while client.from_host().try_recv().is_ok() {}

        coordinator.dispatch(
            client.id(),
            Message::SetConversationDebugDump {
                agent_id,
                debug_dump: true,
            },
        );

        let row = conversation_record::load(&coordinator.sessions(), agent_id).expect("a row");
        assert!(row.debug_dump);
        let expected = ConvFlags::dump_path_for(agent_id).display().to_string();
        let sent: Vec<Message> =
            std::iter::from_fn(|| client.from_host().try_recv().ok()).collect();
        assert!(
            sent.iter().any(|message| matches!(
                message,
                Message::AgentChanged { agent, .. }
                    if agent.id == agent_id && agent.debug_dump.as_deref() == Some(expected.as_str())
            )),
            "expected an AgentChanged naming {expected}, got {sent:?}"
        );

        // Turning it off closes the capture and takes the path with it.
        coordinator.dispatch(
            client.id(),
            Message::SetConversationDebugDump {
                agent_id,
                debug_dump: false,
            },
        );
        assert!(
            !coordinator.conversations[&agent_id].flags().dumping(),
            "the capture should be closed"
        );
        let _ = std::fs::remove_file(ConvFlags::dump_path_for(agent_id));
    }

    /// Deleting a conversation is the one ending that is not `ConversationEnded` — that message
    /// says the transcript stays, which is exactly wrong once the record is gone. The owning
    /// window has to be told `ConversationDeleted` instead, so it drops its own copy rather than
    /// going on drawing a conversation the host no longer has anything to say about.
    #[test]
    fn deleting_a_conversation_tells_its_window_so() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project_id) = seed_live_conversation(&mut coordinator, &client, 0);
        // Drain whatever `seed_live_conversation` already queued for this client, so the assert
        // below is only about what `EndConversation` itself sends.
        while client.from_host().try_recv().is_ok() {}

        coordinator.dispatch(client.id(), Message::EndConversation { agent_id });

        let sent: Vec<Message> =
            std::iter::from_fn(|| client.from_host().try_recv().ok()).collect();
        assert!(
            sent.iter()
                .any(|message| matches!(message, Message::ConversationDeleted { agent_id: id } if *id == agent_id)),
            "expected a ConversationDeleted for the owning client, got {sent:?}"
        );
    }

    /// A re-attach starts the same conversation again from its own kept directory: the recipe the
    /// source was launched with comes back field for field, and the harness's own session id — the
    /// one thing the row deliberately does not duplicate — is read out of the library's record.
    #[test]
    fn a_re_attach_restores_the_recipe_and_the_harness_session_id() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _seeded) = seed_live_conversation(&mut coordinator, &client, 0);
        let held = tempfile::TempDir::new().unwrap();
        // Canonical, because the catalogue stores what it resolved and the revive turns the
        // source's `cwd` back into a path relative to it.
        let folder = held.path().canonicalize().unwrap();
        let project_id = add_test_project(&mut coordinator, &folder);

        {
            let pending = coordinator
                .pending_conversations
                .get_mut(&agent_id)
                .unwrap();
            pending.project_id = project_id;
            pending.agent_type = "claude-code".to_string();
            pending.cwd = folder.clone();
            pending.account = Some("work".to_string());
            pending.chosen_model = Some("opus".to_string());
        }
        let mut meta = agent_manager::session::SessionMeta::new(
            "claude-code".to_string(),
            folder.clone(),
            Vec::new(),
            None,
            "jsonl".to_string(),
            folder.clone(),
        );
        meta.id = agent_id.to_string();
        meta.harness_session_id = Some("harness-session-1".to_string());
        agent_manager::session::save(&coordinator.sessions(), &meta).unwrap();

        // Source and target are the same agent: a re-attach. Its `Conversation` is still live, so
        // the `resume_conversation` at the end is a no-op and nothing is spawned.
        coordinator.revive_conversation(
            client.id(),
            agent_id,
            agent_id,
            project_id,
            SessionId::generate(),
            None,
        );

        // The recipe below would read the same if the start had refused and left the seeded row in
        // place, so the start itself is proved first.
        let said = drain_all(&client);
        assert!(
            said.iter()
                .any(|message| matches!(message, Message::ConversationStarted { .. })),
            "the revived conversation was registered: {said:?}"
        );

        let pending = coordinator
            .pending_conversations
            .get(&agent_id)
            .expect("the revived recipe");
        assert_eq!(pending.agent_type, "claude-code");
        assert_eq!(pending.cwd, folder);
        assert_eq!(pending.account.as_deref(), Some("work"));
        assert_eq!(pending.chosen_model.as_deref(), Some("opus"));
        assert_eq!(
            pending.resume.as_deref(),
            Some("harness-session-1"),
            "the resume token comes from the library's record, not the row"
        );
        assert!(
            !pending.fork,
            "a re-attach continues its session, never forks it"
        );

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// A system prompt pick survives what the process does not: a revive from the row alone, a
    /// host restart's restore, and a resume from the harness history all launch with it again.
    #[test]
    fn a_system_prompt_pick_survives_a_revive_a_restore_and_a_history_resume() {
        use kubiq_proto::messages::{SystemPromptMode, SystemPromptPick};
        let pick = SystemPromptPick {
            text: "BE-TERSE".to_string(),
            mode: SystemPromptMode::Append,
        };
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _seeded) = seed_live_conversation(&mut coordinator, &client, 0);
        let held = tempfile::TempDir::new().unwrap();
        let folder = held.path().canonicalize().unwrap();
        let project_id = add_test_project(&mut coordinator, &folder);
        {
            let pending = coordinator
                .pending_conversations
                .get_mut(&agent_id)
                .unwrap();
            pending.project_id = project_id;
            pending.agent_type = "claude-code".to_string();
            pending.cwd = folder.clone();
            pending.system_prompt = Some(pick.clone());
        }
        coordinator.remember_conversation(agent_id);
        let row = conversation_record::load(&coordinator.sessions(), agent_id).unwrap();
        assert_eq!(
            row.system_prompt.as_ref(),
            Some(&pick),
            "the row keeps the pick"
        );

        // After a restart only the row is left: the revive reads the pick from it.
        coordinator.pending_conversations.remove(&agent_id);
        coordinator.revive_conversation(
            client.id(),
            agent_id,
            agent_id,
            project_id,
            SessionId::generate(),
            None,
        );
        assert_eq!(
            coordinator.pending_conversations[&agent_id]
                .system_prompt
                .as_ref(),
            Some(&pick),
            "a revive from the row launches with the pick"
        );

        // The history track keeps it too, and a resume reads it back.
        coordinator
            .history
            .update(project_id, "claude-code", "hs-sp", 1, |row| {
                row.track.system_prompt = Some(pick.clone());
            });
        coordinator.pending_conversations.remove(&agent_id);
        coordinator.resume_harness_session(
            client.id(),
            agent_id,
            project_id,
            SessionId::generate(),
            None,
            "claude-code".to_string(),
            None,
            "hs-sp".to_string(),
        );
        assert_eq!(
            coordinator.pending_conversations[&agent_id]
                .system_prompt
                .as_ref(),
            Some(&pick),
            "a history resume launches with the pick"
        );
        let _ = drain_all(&client);
        if let Some(conversation) = coordinator.conversations.remove(&agent_id) {
            conversation.stop(true);
        }
    }

    /// A resume from the harness history starts the conversation with the harness's own session
    /// id as the recipe's resume, in the project root, under the entry's account, and takes the
    /// title, summary and mode Kubiq's track kept. The track row then names the new agent.
    #[test]
    fn a_harness_history_resume_sets_the_token_and_restores_the_track() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _seeded) = seed_live_conversation(&mut coordinator, &client, 0);
        let held = tempfile::TempDir::new().unwrap();
        let folder = held.path().canonicalize().unwrap();
        let project_id = add_test_project(&mut coordinator, &folder);
        coordinator
            .history
            .update(project_id, "claude-code", "hs-9", 1, |row| {
                row.title = Some("Kept title".to_string());
                row.model = Some("opus".to_string());
                row.track.summary = Some("five words of summary".to_string());
                row.track.definition = Some("reviewer".to_string());
                row.track.thinking = Some("high".to_string());
                row.track.mode = Some("plan".to_string());
                row.track.mcps = vec!["github".to_string()];
                row.track.skills = vec!["review".to_string()];
                row.track.policies = vec!["offline".to_string()];
                row.grants = vec!["/shared".to_string()];
            });

        // The seeded `Conversation` is still live, so the launch at the end is a no-op.
        coordinator.resume_harness_session(
            client.id(),
            agent_id,
            project_id,
            SessionId::generate(),
            None,
            "claude-code".to_string(),
            Some("work".to_string()),
            "hs-9".to_string(),
        );

        let said = drain_all(&client);
        assert!(
            said.iter()
                .any(|message| matches!(message, Message::ConversationStarted { .. })),
            "the resumed conversation was registered: {said:?}"
        );
        let pending = &coordinator.pending_conversations[&agent_id];
        assert_eq!(pending.resume.as_deref(), Some("hs-9"));
        assert!(!pending.fork);
        assert!(pending.redraw);
        assert!(pending.named);
        assert_eq!(pending.cwd, folder);
        assert_eq!(pending.account.as_deref(), Some("work"));
        assert_eq!(pending.chosen_mode.as_deref(), Some("plan"));
        assert_eq!(pending.chosen_thinking.as_deref(), Some("high"));
        assert_eq!(pending.chosen_model.as_deref(), Some("opus"));
        assert_eq!(pending.definition.as_deref(), Some("reviewer"));
        assert_eq!(pending.mcps, vec!["github".to_string()]);
        assert_eq!(pending.skills, vec!["review".to_string()]);
        assert_eq!(pending.policies, vec!["offline".to_string()]);
        assert_eq!(pending.extra_rw, vec!["/shared".to_string()]);
        let title = coordinator
            .work
            .lock()
            .live_agent_mut(project_id, agent_id)
            .and_then(|agent| agent.title.clone());
        assert_eq!(title.as_deref(), Some("Kept title"));
        let row = coordinator
            .history
            .get(project_id, "claude-code", "hs-9")
            .unwrap();
        assert_eq!(row.track.agent_id, Some(agent_id));
        assert_eq!(row.project_id, Some(project_id));
        assert_eq!(row.account.as_deref(), Some("work"));
        assert_eq!(row.cwd, folder);
        assert_eq!(row.track.definition.as_deref(), Some("reviewer"));
        assert_eq!(row.track.mcps, vec!["github".to_string()]);
        assert_eq!(row.grants, vec!["/shared".to_string()]);

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// T-283's B3: a revived conversation comes back under the title and summary its row kept,
    /// on the live record rather than only on disk — and, being named, is not named again.
    #[test]
    fn a_re_attach_restores_the_title_and_summary() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _seeded) = seed_live_conversation(&mut coordinator, &client, 0);
        let held = tempfile::TempDir::new().unwrap();
        let folder = held.path().canonicalize().unwrap();
        let project_id = add_test_project(&mut coordinator, &folder);
        {
            let pending = coordinator
                .pending_conversations
                .get_mut(&agent_id)
                .unwrap();
            pending.project_id = project_id;
            pending.agent_type = "claude-code".to_string();
            pending.cwd = folder.clone();
            pending.definition = Some("Reviewer".to_string());
        }
        coordinator.remember_conversation(agent_id);
        let sessions = coordinator.sessions();
        let mut row = conversation_record::load(&sessions, agent_id).expect("a row");
        row.title = Some("Fix tab truncation".to_string());
        row.summary = Some("Tabs cut their labels short".to_string());
        conversation_record::save(&sessions, agent_id, &row);

        coordinator.revive_conversation(
            client.id(),
            agent_id,
            agent_id,
            project_id,
            SessionId::generate(),
            None,
        );

        let said = drain_all(&client);
        let agent = last_changed(&said, agent_id).expect("an AgentChanged after the revive");
        assert_eq!(agent.title.as_deref(), Some("Fix tab truncation"));
        assert_eq!(
            agent.summary.as_deref(),
            Some("Tabs cut their labels short")
        );
        assert_eq!(agent.definition.as_deref(), Some("Reviewer"));
        assert_ne!(
            agent.name, "Fix tab truncation",
            "the handle stays the handle"
        );
        assert!(coordinator.pending_conversations[&agent_id].named);
        let row = conversation_record::load(&sessions, agent_id).expect("a row");
        assert_eq!(row.summary.as_deref(), Some("Tabs cut their labels short"));

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// Two forks that must not happen. grok writes its sessions to the real `~/.grok` whatever
    /// `HOME` says, so a copied directory would isolate nothing and the two agents would append to
    /// one store; and copying any store while its harness is running catches the last record
    /// mid-write. Both are refused with a reason, before anything is copied.
    #[test]
    fn a_fork_refuses_a_harness_that_keeps_its_sessions_elsewhere_and_one_still_running() {
        for (agent_type, expected) in [
            ("grok", "outside the run directory"),
            ("claude-code", "still running"),
        ] {
            let (mut coordinator, client) = test_coordinator();
            let (source, project_id) = seed_live_conversation(&mut coordinator, &client, 0);
            coordinator
                .pending_conversations
                .get_mut(&source)
                .unwrap()
                .agent_type = agent_type.to_string();

            let forked = AgentId::generate();
            coordinator.revive_conversation(
                client.id(),
                source,
                forked,
                project_id,
                SessionId::generate(),
                None,
            );

            assert!(
                !coordinator.pending_conversations.contains_key(&forked),
                "{agent_type}: nothing was registered for the fork"
            );
            assert!(
                !coordinator.agents.agent_dir(forked).exists(),
                "{agent_type}: nothing was copied"
            );
            let said = drain_all(&client);
            let error = said
                .iter()
                .find_map(|message| match message {
                    Message::ConversationError { agent_id, error } if *agent_id == forked => {
                        Some(error.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{agent_type}: no refusal, said {said:?}"));
            assert!(
                error.contains(expected),
                "{agent_type}: expected {expected:?}, said {error:?}"
            );

            coordinator
                .conversations
                .remove(&source)
                .unwrap()
                .stop(true);
        }
    }

    /// Put a real folder in the catalogue, so `resolve_cwd` has something to validate against.
    fn add_test_project(coordinator: &mut Coordinator, path: &std::path::Path) -> ProjectId {
        coordinator
            .projects
            .add(
                &path.to_string_lossy(),
                Some("project".to_string()),
                None,
                None,
                false,
                kubiq_proto::projects::StorageMode::KubiqManaged,
            )
            .into_iter()
            .find_map(|reply| match reply.into_message() {
                Message::ProjectAdded { project } => Some(project.id()),
                _ => None,
            })
            .expect("the project was added")
    }

    // ── account sign-ins ────────────────────────────────────────────────

    /// A sign-in into an account's home (`D194`) is judged by how it exited and nothing else: a
    /// failing code, or a pane closed before the login ended, is `HarnessLoginFailed` and writes
    /// nothing — no account appears for a sign-in that did not finish.
    #[test]
    fn a_sign_in_that_did_not_finish_records_no_account() {
        let (mut coordinator, client) = test_coordinator();
        for code in [Some(1), None] {
            let pane_id = PaneId::generate();
            coordinator.logins.insert(
                pane_id,
                PendingLogin::for_home_test("claude-code", "work", code),
            );

            coordinator.login_gone(client.id(), pane_id);

            let messages = drain_all(&client);
            assert_eq!(messages.len(), 1, "one outcome: {messages:?}");
            match &messages[0] {
                Message::HarnessLoginFailed {
                    agent_type,
                    account,
                    ..
                } => assert_eq!(
                    (agent_type.as_str(), account.as_str()),
                    ("claude-code", "work")
                ),
                other => panic!("unexpected outcome {other:?}"),
            }
        }
        assert!(coordinator.agents.accounts().unwrap().is_empty());
    }

    /// A clean exit is the one thing that makes an account (`D194`): the outcome goes to the
    /// window that asked, the record is written, and the refreshed list is broadcast so every
    /// window's accounts grow the new identity rather than the one that happened to sign it in.
    #[test]
    fn a_clean_sign_in_records_the_account_and_tells_every_window() {
        let (mut coordinator, client) = test_coordinator();
        let pane_id = PaneId::generate();
        coordinator.logins.insert(
            pane_id,
            PendingLogin::for_home_test("claude-code", "work", Some(0)),
        );

        coordinator.login_gone(client.id(), pane_id);

        let messages = drain_all(&client);
        assert_eq!(messages.len(), 2, "the outcome and the list: {messages:?}");
        match &messages[0] {
            Message::HarnessHomeSignedIn {
                agent_type,
                account,
            } => assert_eq!(
                (agent_type.as_str(), account.as_str()),
                ("claude-code", "work")
            ),
            other => panic!("unexpected outcome {other:?}"),
        }
        match &messages[1] {
            Message::Accounts { accounts } => {
                assert_eq!(accounts.len(), 1);
                assert_eq!(accounts[0].id, "work");
            }
            other => panic!("expected the refreshed accounts, got {other:?}"),
        }
        let recorded = coordinator.agents.accounts().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].id, "work");
    }

    /// A sign-in by code reports through the host's voice; the outcome reaches the window that
    /// asked and is recorded as a pane's clean exit is. An outcome nobody asked for is dropped.
    #[test]
    fn a_device_sign_in_reports_to_its_asker_and_records_the_account() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.device_login_ended("codex".to_string(), "nobody".to_string(), None);
        assert!(drain_all(&client).is_empty(), "nobody asked for that one");

        coordinator
            .device_logins
            .insert(("codex".to_string(), "work".to_string()), client.id());
        coordinator.device_login_ended("codex".to_string(), "work".to_string(), None);

        let messages = drain_all(&client);
        assert!(
            matches!(&messages[..], [Message::HarnessHomeSignedIn { account, .. }, Message::Accounts { .. }] if account == "work"),
            "the outcome, then the list: {messages:?}"
        );
        assert_eq!(coordinator.agents.accounts().unwrap()[0].id, "work");
        assert!(coordinator.device_logins.is_empty());
    }

    /// A harness whose login is its ordinary screen never exits by itself: the user closes its pane.
    /// The login that appeared while the pane ran is what says the sign-in worked.
    #[test]
    fn a_sign_in_closed_by_hand_counts_when_the_login_is_there() {
        let (mut coordinator, client) = test_coordinator();
        let harness = agent_manager::harness::resolve("grok").expect("grok");
        let pane_id = PaneId::generate();
        coordinator
            .logins
            .insert(pane_id, PendingLogin::for_home_test("grok", "work", None));
        let home = coordinator
            .agents
            .home_store()
            .home("work", &harness.id())
            .unwrap();
        let login = home.join(harness.login_files().first().expect("a login file"));
        std::fs::create_dir_all(login.parent().unwrap()).unwrap();
        std::fs::write(&login, b"{}").unwrap();

        coordinator.login_gone(client.id(), pane_id);

        assert!(matches!(
            &drain_all(&client)[..],
            [
                Message::HarnessHomeSignedIn { .. },
                Message::Accounts { .. }
            ]
        ));
    }

    /// Signing an entry out shortens the account's `logged_in` and keeps the entry: the answer is
    /// the refreshed list, which is what the settings screen redraws from, and its new status.
    #[test]
    fn signing_an_entry_out_keeps_it_listed() {
        let (mut coordinator, client) = test_coordinator();
        let harness = agent_manager::harness::resolve("claude-code").expect("claude-code");
        coordinator.agents.record_account("work").unwrap();
        let home = coordinator
            .agents
            .home_store()
            .home("work", &harness.id())
            .unwrap();
        let login = home.join(harness.login_files().first().expect("a login file"));
        std::fs::create_dir_all(login.parent().unwrap()).unwrap();
        std::fs::write(&login, b"{}").unwrap();
        assert_eq!(
            coordinator.agents.accounts().unwrap()[0].logged_in,
            ["claude-code"]
        );

        coordinator.dispatch(
            client.id(),
            Message::SignOutHarness {
                agent_type: "claude-code".to_string(),
                account: "work".to_string(),
            },
        );

        let messages = drain_all(&client);
        match &messages[..] {
            [
                Message::Accounts { accounts },
                Message::HarnessLoginStatus { .. },
            ] => {
                assert_eq!(accounts.len(), 1, "the account survives");
                assert_eq!(accounts[0].id, "work");
                assert!(accounts[0].logged_in.is_empty(), "its login is gone");
                assert_eq!(accounts[0].harnesses, ["claude-code"], "the entry stays");
            }
            other => panic!("expected the refreshed accounts, got {other:?}"),
        }
        assert!(!login.exists());
    }

    // ── the registered dialogs (`D175`) ─────────────────────────────

    /// One well-formed question, as `ask_user_question` would have filed it.
    fn armed_question() -> kubiq_proto::ask::AskQuestion {
        kubiq_proto::ask::AskQuestion {
            question: "Which way?".to_string(),
            header: "Direction".to_string(),
            options: vec![
                kubiq_proto::ask::AskOption {
                    label: "Left".to_string(),
                    description: String::new(),
                    preview: None,
                },
                kubiq_proto::ask::AskOption {
                    label: "Right".to_string(),
                    description: String::new(),
                    preview: None,
                },
            ],
            multi_select: false,
            fields: Vec::new(),
        }
    }

    fn prompts(written: &crate::conversation::test_support::Written) -> Vec<String> {
        written
            .lock()
            .unwrap()
            .iter()
            .filter_map(|input| match input {
                agent_manager::io::AgentInput::Prompt { content } => Some(
                    content
                        .iter()
                        .map(|chunk| match chunk {
                            agent_manager::io::Content::Text { text } => text.clone(),
                            _ => String::new(),
                        })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect()
    }

    /// The whole of the second ask mode's answer: a dialog raised at the turn boundary is
    /// answered, and what the user picked opens the next turn as a prompt — there is no parked
    /// call left to give it to.
    #[test]
    fn answering_a_registered_dialog_opens_the_next_turn() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);

        let ask_id = coordinator.armed.arm(agent_id, vec![armed_question()]);
        assert_eq!(coordinator.armed.fire(agent_id).len(), 1, "the turn ended");

        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id,
                ask_id,
                outcome: AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
                    question: 0,
                    chosen: vec!["Left".to_string()],
                    other: None,
                    notes: None,
                    fields: Vec::new(),
                }]),
            },
        );

        let said = prompts(&written);
        assert_eq!(
            said.len(),
            1,
            "exactly one turn, out of the answer: {said:?}"
        );
        assert!(said[0].contains("Direction — Which way?"), "{}", said[0]);
        assert!(said[0].contains("- Answer: Left"), "{}", said[0]);
        assert!(coordinator.armed.is_empty(), "the row is answered and gone");

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// A window answers only the asks of the conversation it names. Naming its own conversation
    /// with another conversation's ask id settles nothing: not the row, not a database write.
    #[test]
    fn an_answer_cannot_settle_another_conversations_ask() {
        let (mut coordinator, client) = test_coordinator();
        let (mine, _project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (theirs, _other, their_written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);

        let ask_id = coordinator.armed.arm(theirs, vec![armed_question()]);
        coordinator.armed.fire(theirs);

        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id: mine,
                ask_id,
                outcome: AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
                    question: 0,
                    chosen: vec!["Left".to_string()],
                    other: None,
                    notes: None,
                    fields: Vec::new(),
                }]),
            },
        );
        coordinator.dispatch(
            client.id(),
            Message::AskEnded {
                agent_id: mine,
                ask_id,
                why: AskClosed::Gone,
            },
        );

        assert!(coordinator.armed.holds(ask_id), "the row is untouched");
        assert!(prompts(&written).is_empty());
        assert!(prompts(&their_written).is_empty());

        for agent in [mine, theirs] {
            coordinator.conversations.remove(&agent).unwrap().stop(true);
        }
    }

    /// `G362`: two dialogs registered in one turn are raised together and answered one at a time,
    /// and the first answer must not open a turn while the second is still on screen. One prompt,
    /// carrying both, when the last of them is in.
    #[test]
    fn two_dialogs_registered_in_one_turn_open_one_turn_between_them() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);

        let first = coordinator.armed.arm(agent_id, vec![armed_question()]);
        let second = coordinator.armed.arm(agent_id, vec![armed_question()]);
        assert_eq!(coordinator.armed.fire(agent_id).len(), 2, "the turn ended");

        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id,
                ask_id: first,
                outcome: AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
                    question: 0,
                    chosen: vec!["Left".to_string()],
                    other: None,
                    notes: None,
                    fields: Vec::new(),
                }]),
            },
        );
        assert!(
            prompts(&written).is_empty(),
            "the second dialog is still on screen",
        );

        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id,
                ask_id: second,
                outcome: AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
                    question: 0,
                    chosen: vec!["Right".to_string()],
                    other: None,
                    notes: None,
                    fields: Vec::new(),
                }]),
            },
        );

        let said = prompts(&written);
        assert_eq!(said.len(), 1, "one turn, out of both answers: {said:?}");
        assert!(said[0].contains("- Answer: Left"), "{}", said[0]);
        assert!(said[0].contains("- Answer: Right"), "{}", said[0]);
        assert!(coordinator.armed.is_empty(), "both rows are gone");

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// The dismissal half of `G362`: a dialog the window gives up on settles its row rather than
    /// wedging the set, so the answers that were given still reach the agent.
    #[test]
    fn dismissing_one_of_a_registered_set_still_submits_the_rest() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);

        let first = coordinator.armed.arm(agent_id, vec![armed_question()]);
        let second = coordinator.armed.arm(agent_id, vec![armed_question()]);
        coordinator.armed.fire(agent_id);

        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id,
                ask_id: first,
                outcome: AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
                    question: 0,
                    chosen: vec!["Left".to_string()],
                    other: None,
                    notes: None,
                    fields: Vec::new(),
                }]),
            },
        );
        assert!(prompts(&written).is_empty());

        // The window says it cannot draw the second one any more.
        coordinator.dispatch(
            client.id(),
            Message::AskEnded {
                agent_id,
                ask_id: second,
                why: AskClosed::Gone,
            },
        );

        let said = prompts(&written);
        assert_eq!(said.len(), 1, "the answer that was given: {said:?}");
        assert!(said[0].contains("- Answer: Left"), "{}", said[0]);
        assert!(coordinator.armed.is_empty());

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// "Chat about this" arms nothing and sends nothing: the user would rather type, and typing is
    /// what they do next.
    #[test]
    fn chatting_about_a_registered_dialog_sends_nothing() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);

        let ask_id = coordinator.armed.arm(agent_id, vec![armed_question()]);
        coordinator.armed.fire(agent_id);
        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id,
                ask_id,
                outcome: AskOutcome::Chat,
            },
        );

        assert!(prompts(&written).is_empty(), "nothing went to the harness");
        assert!(coordinator.armed.is_empty());

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// The user typed instead of answering. The dialog on screen stops offering an answer, so the
    /// same turn cannot be both answered and spoken to — and a later answer for it lands nowhere.
    #[test]
    fn a_prompt_closes_the_registered_dialog_on_screen() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project, written) =
            seed_live_conversation_writing(&mut coordinator, &client, 0);

        let ask_id = coordinator.armed.arm(agent_id, vec![armed_question()]);
        coordinator.armed.fire(agent_id);
        coordinator.dispatch(
            client.id(),
            Message::PromptAgent {
                agent_id,
                text: "never mind, do it the other way".to_string(),
            },
        );

        assert!(coordinator.armed.is_empty(), "the dialog is over");
        let closed = drain_all(&client);
        assert!(
            closed.iter().any(|message| matches!(
                message,
                Message::AskEnded { ask_id: id, .. } if *id == ask_id
            )),
            "the window is told the dialog stopped waiting: {closed:?}"
        );

        // And the answer that raced it changes nothing.
        coordinator.dispatch(
            client.id(),
            Message::AnswerAsk {
                agent_id,
                ask_id,
                outcome: AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
                    question: 0,
                    chosen: vec!["Left".to_string()],
                    other: None,
                    notes: None,
                    fields: Vec::new(),
                }]),
            },
        );
        let said = prompts(&written);
        assert_eq!(said, vec!["never mind, do it the other way".to_string()]);

        coordinator
            .conversations
            .remove(&agent_id)
            .unwrap()
            .stop(true);
    }

    /// A conversation going takes its registrations with it, raised or not, and the window is told
    /// about the one it has on screen.
    #[test]
    fn unloading_a_conversation_closes_its_registered_dialogs() {
        let (mut coordinator, client) = test_coordinator();
        let (agent_id, _project) = seed_live_conversation(&mut coordinator, &client, 0);

        let raised = coordinator.armed.arm(agent_id, vec![armed_question()]);
        coordinator.armed.fire(agent_id);
        coordinator.armed.arm(agent_id, vec![armed_question()]);

        coordinator.unload_conversation(client.id(), agent_id);

        assert!(coordinator.armed.is_empty());
        let messages = drain_all(&client);
        assert!(
            messages.iter().any(|message| matches!(
                message,
                Message::AskEnded { ask_id, why: AskClosed::Gone, .. } if *ask_id == raised
            )),
            "only the dialog that was drawn is worth a message: {messages:?}"
        );
    }

    // ── bound workspaces (D252) ──────────────────────────────────────

    /// A project on a git repository with one commit on `main`, and one task in it.
    fn project_with_a_task(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
    ) -> (ProjectId, kubiq_proto::ids::TaskId) {
        let dir = tempfile::TempDir::new().unwrap().keep();
        let main = dir.join("proj");
        std::fs::create_dir(&main).unwrap();
        let repo = git2::Repository::init(&main).unwrap();
        repo.set_head("refs/heads/main").unwrap();
        std::fs::write(main.join("a.txt"), "a").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("a.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
            .unwrap();
        let replies = coordinator.projects.add(
            &main.to_string_lossy(),
            None,
            None,
            None,
            false,
            Default::default(),
        );
        let project_id = replies
            .iter()
            .find_map(|reply| match reply.message() {
                Message::ProjectAdded { project } => Some(project.record.id),
                _ => None,
            })
            .expect("the project was added");
        coordinator.dispatch(
            client.id(),
            Message::CreateTask {
                project_id,
                title: "bound".to_string(),
                session: None,
            },
        );
        let (_, tasks) = coordinator.work.lock().tasks(project_id);
        (project_id, tasks[0].id)
    }

    /// Wait for the git thread's outcomes and apply them.
    fn settle_workspaces(coordinator: &mut Coordinator) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while coordinator.workspace_done.1.is_empty() {
            assert!(Instant::now() < deadline, "no workspace outcome in time");
            std::thread::sleep(Duration::from_millis(10));
        }
        coordinator.collect_workspaces();
    }

    fn a_provision(
        client: ClientId,
        project: ProjectId,
        binding: kubiq_proto::workspace::WorkspaceBinding,
    ) -> crate::mission::Provision {
        crate::mission::Provision {
            client,
            binding,
            branch: "kubiq/bound".to_string(),
            launch: crate::mission::Launch {
                id: crate::mission::LaunchId::next(),
                project,
                mission: kubiq_proto::ids::TaskId::generate(),
                role: kubiq_proto::mission::LaunchRole::Worker,
                task: kubiq_proto::ids::TaskId::generate(),
                definition: None,
                mcps: Vec::new(),
                prompt: "work".to_string(),
                resume: None,
                parent: None,
                root: None,
            },
        }
    }

    /// A project of the catalogue at `path`.
    fn coordinator_project(coordinator: &mut Coordinator, path: &std::path::Path) -> ProjectId {
        coordinator
            .projects
            .add(
                &path.to_string_lossy(),
                None,
                None,
                None,
                false,
                Default::default(),
            )
            .iter()
            .find_map(|reply| match reply.message() {
                Message::ProjectAdded { project } => Some(project.record.id),
                _ => None,
            })
            .expect("the project was added")
    }

    /// A definition with nothing but its id and its harness.
    fn a_blank_definition(id: &str) -> kubiq_proto::messages::AgentDefinition {
        serde_json::from_value(serde_json::json!({"id": id, "agent_type": "claude-code"})).unwrap()
    }

    fn start_message(agent_id: AgentId, project_id: ProjectId, definition: &str) -> Message {
        Message::StartConversation {
            agent_id,
            project_id,
            session_id: SessionId::generate(),
            rel_path: None,
            agent_type: "claude-code".to_string(),
            account: None,
            definition: Some(definition.to_string()),
            model: None,
            thinking: None,
            mode: None,
            mcps: Vec::new(),
            skills: Vec::new(),
            spawned_by: None,
            grants: Vec::new(),
            policies: Vec::new(),
            remote: None,
            workspace: None,
            system_prompt: None,
        }
    }

    /// What `agent` got as prompts, as one text.
    fn told(written: &crate::conversation::test_support::Written) -> String {
        format!("{:?}", written.lock())
    }

    fn act(
        coordinator: &mut Coordinator,
        caller: AgentId,
        act: crate::mcp::agents::Act,
    ) -> Result<serde_json::Value, String> {
        let (answer, answered) = flume::bounded(1);
        let ask = crate::mcp::AgentsAsk::Act {
            caller,
            act,
            answer,
        };
        coordinator.agents_asks.0.send(ask).unwrap();
        coordinator.collect_agents_asks();
        answered.recv().unwrap()
    }

    fn pick(coordinator: &mut Coordinator, client: ClientId, agent: AgentId, label: &str) {
        let raised = coordinator.armed.fire(agent);
        assert_eq!(raised.len(), 1, "one card for one action");
        assert_eq!(raised[0].questions[0].options.len(), 5);
        coordinator.dispatch(
            client,
            Message::AnswerAsk {
                agent_id: agent,
                ask_id: raised[0].ask_id,
                outcome: kubiq_proto::ask::AskOutcome::Answered(vec![
                    kubiq_proto::ask::AskAnswer {
                        question: 0,
                        chosen: vec![label.to_string()],
                        other: None,
                        notes: None,
                        fields: Vec::new(),
                    },
                ]),
            },
        );
    }

    /// A parent and its child need no approval. The message is a turn of its own, names its sender,
    /// and waits while the reader works (`D326`).
    #[test]
    fn a_message_to_a_child_arrives_between_its_turns() {
        use crate::mcp::agents::Act;
        let (mut coordinator, client) = test_coordinator();
        let (boss, _, boss_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (child, _, child_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        coordinator.crew.change(child, |it| {
            it.parent = Some(boss);
            it.background = true;
        });
        let send = |to| Act::Send {
            to,
            text: "look at the parser".to_string(),
        };
        act(&mut coordinator, boss, send(child)).unwrap();
        coordinator.flush_mail();
        assert!(told(&child_got).contains("look at the parser"));
        assert!(told(&child_got).contains("This is not from the user."));

        // The child works now, so a second message waits for the end of the turn.
        act(&mut coordinator, boss, send(child)).unwrap();
        coordinator.flush_mail();
        assert_eq!(told(&child_got).matches("look at the parser").count(), 1);

        // A turn that ends while a subagent of the harness runs is not the end of the work.
        coordinator.crew.take_mail(child);
        coordinator.conversations[&child].end_turn_for_test();
        let ended = ConvUpdate::TurnEnded {
            stop_reason: StopReason::EndTurn,
            error: None,
        };
        let subagent = |status| {
            ConvUpdate::ToolCall(kubiq_proto::conversation::ToolCallRecord {
                id: "review".to_string(),
                title: "review".to_string(),
                kind: kubiq_proto::conversation::ToolKind::Delegate,
                status,
                content: Vec::new(),
                locations: Vec::new(),
                subagent: None,
            })
        };
        use kubiq_proto::conversation::ToolStatus;
        let digest = coordinator.digests.entry(child).or_default().clone();
        digest.lock().see(&subagent(ToolStatus::InProgress));
        digest.lock().see(&ended);
        coordinator.report_ended_turns();
        coordinator.flush_mail();
        assert!(!told(&boss_got).contains("with no report"), "the subagent runs");

        // A turn that ends without a report gives the parent one, once.
        digest.lock().see(&subagent(ToolStatus::Completed));
        digest.lock().see(&ended);
        coordinator.report_ended_turns();
        coordinator.report_ended_turns();
        coordinator.flush_mail();
        assert_eq!(told(&boss_got).matches("with no report").count(), 1);
    }

    /// At the limit of a budget the family gets no message and no new agent. The user allows one more
    /// budget, or stops the family (`D330`).
    #[test]
    fn a_used_up_budget_holds_the_family_until_the_user_decides() {
        use crate::mcp::agents::Act;
        let (mut coordinator, client) = test_coordinator();
        let (boss, _, boss_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (child, _, child_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        coordinator.crew.change(boss, |it| it.budget = Some(100));
        coordinator.crew.change(child, |it| it.parent = Some(boss));
        let spend = |coordinator: &mut Coordinator, agent, input| {
            let usage = kubiq_proto::conversation::UsageRecord {
                used: 0,
                size: 0,
                cost_usd: None,
                model: None,
                spend: Some(kubiq_proto::conversation::TokenSpend {
                    input,
                    ..Default::default()
                }),
                subagent: None,
                subagent_id: None,
            };
            let digest = coordinator.digests.entry(agent).or_default();
            digest.lock().see(&ConvUpdate::Usage(usage));
            coordinator.count_spend();
            coordinator.count_spend();
        };
        let send = |to, text: &str| Act::Send {
            to,
            text: text.to_string(),
        };
        let budget = |coordinator: &mut Coordinator| coordinator.control_of(boss).budget.unwrap();

        spend(&mut coordinator, boss, 40);
        act(&mut coordinator, boss, send(child, "first")).unwrap();
        coordinator.flush_mail();
        assert!(told(&child_got).contains("first"));
        coordinator.conversations[&child].end_turn_for_test();

        spend(&mut coordinator, child, 70);
        assert_eq!(budget(&mut coordinator).spent, 110, "the family, each token once");
        assert!(budget(&mut coordinator).asks());
        let sent = act(&mut coordinator, boss, send(child, "second")).unwrap();
        assert!(sent["note"].as_str().unwrap().contains("budget"));
        coordinator.flush_mail();
        assert!(!told(&child_got).contains("second"));
        let start = Act::Start {
            definition: "worker".to_string(),
            project: None,
            prompt: "go".to_string(),
            title: None,
            background: true,
            task: None,
        };
        let refused = act(&mut coordinator, child, start).unwrap_err();
        assert!(refused.contains("token budget"), "{refused}");

        let answer = |coordinator: &mut Coordinator, go_on| {
            let agent_id = boss;
            coordinator.dispatch(client.id(), Message::AnswerAgentBudget { agent_id, go_on });
            coordinator.flush_mail();
        };
        answer(&mut coordinator, true);
        assert_eq!(budget(&mut coordinator).limit, 210);
        assert!(told(&child_got).contains("second"));
        coordinator.conversations[&child].end_turn_for_test();

        spend(&mut coordinator, child, 100);
        act(&mut coordinator, child, send(boss, "third")).unwrap();
        answer(&mut coordinator, false);
        let stopped = budget(&mut coordinator);
        assert!(stopped.over() && !stopped.asks());
        assert!(coordinator.crew.member(child).held && coordinator.crew.member(boss).held);
        assert!(!told(&boss_got).contains("third"));

        answer(&mut coordinator, true);
        assert!(!coordinator.crew.member(child).held);
        assert!(told(&boss_got).contains("third"));
        answer(&mut coordinator, false);
        assert!(!coordinator.crew.member(boss).held, "under the limit it has no effect");
    }

    /// An agent outside the family gets a message only after the user accepts, and a choice with a
    /// time covers the next one.
    #[test]
    fn a_message_to_a_stranger_needs_the_user() {
        use crate::mcp::agents::Act;
        let (mut coordinator, client) = test_coordinator();
        let (one, _, one_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (two, _, two_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let send = |text: &str| Act::Send {
            to: two,
            text: text.to_string(),
        };
        let filed = act(&mut coordinator, one, send("first")).unwrap();
        assert_eq!(filed["status"], "waiting_for_the_user");
        coordinator.flush_mail();
        assert!(!told(&two_got).contains("first"));
        pick(&mut coordinator, client.id(), one, "Don't accept");
        coordinator.flush_mail();
        assert!(!told(&two_got).contains("first"));
        assert!(told(&one_got).contains("did not accept"));

        act(&mut coordinator, one, send("second")).unwrap();
        pick(&mut coordinator, client.id(), one, "Accept for 15 minutes");
        coordinator.flush_mail();
        assert!(told(&two_got).contains("second"));
        let sent = act(&mut coordinator, one, send("third")).unwrap();
        assert_eq!(sent["status"], "queued", "the lease covers it");
        let raised = coordinator.notifications.list();
        let said = format!("{:?}", raised[0].message());
        assert!(said.contains("allowed the message to"), "{said}");
        assert!(said.contains("muted: true"), "{said}");
        assert_eq!(coordinator.control_of(one).leases[0].to, Some(two));

        coordinator.dispatch(client.id(), Message::RevokeAgentLeases { agent_id: one });
        let filed = act(&mut coordinator, one, send("fourth")).unwrap();
        assert_eq!(filed["status"], "waiting_for_the_user");
    }

    /// The card goes with the turn: a prompt that the user types instead of an answer runs nothing.
    #[test]
    fn a_card_that_the_user_talks_over_runs_nothing() {
        use crate::mcp::agents::Act;
        let (mut coordinator, client) = test_coordinator();
        let (one, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (two, _, two_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let text = "never".to_string();
        act(&mut coordinator, one, Act::Send { to: two, text }).unwrap();
        coordinator.armed.fire(one);
        coordinator.dispatch(
            client.id(),
            Message::PromptAgent {
                agent_id: one,
                text: "do something else".to_string(),
            },
        );
        assert_eq!(coordinator.crew.pending_of(one), 0);
        coordinator.flush_mail();
        assert!(!told(&two_got).contains("never"));
    }

    /// Only an agent that started another one stops it, and a definition that names no delegate
    /// starts nobody.
    #[test]
    fn an_agent_acts_only_inside_its_permission() {
        use crate::mcp::agents::Act;
        let (mut coordinator, client) = test_coordinator();
        let (one, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (two, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let stop = Act::Stop {
            agent: two,
            unload: false,
        };
        assert!(act(&mut coordinator, one, stop).is_err());
        let start = Act::Start {
            definition: "worker".to_string(),
            project: None,
            prompt: "go".to_string(),
            title: None,
            background: true,
            task: None,
        };
        let refused = act(&mut coordinator, one, start).unwrap_err();
        assert!(refused.contains("lets you start no agent"), "{refused}");
        let report = Act::Report {
            status: "done".to_string(),
            message: "ok".to_string(),
        };
        assert!(act(&mut coordinator, one, report).is_err());
        assert!(coordinator.armed.is_empty());
    }

    /// The whole loop with a real process: the child gets its work, answers, and its last message
    /// arrives at the parent with no call from either of them.
    #[cfg(unix)]
    #[test]
    fn a_child_process_works_and_its_answer_reaches_the_parent() {
        use std::os::unix::fs::PermissionsExt as _;
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let project = coordinator_project(&mut coordinator, &path);
        let script = path.join("claude");
        let body = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      echo '{"type":"system","subtype":"init","session_id":"s1","model":"m","tools":[]}'
      echo '{"type":"assistant","session_id":"s1","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"the parser is fixed"}]}}'
      echo '{"type":"result","subtype":"success","is_error":false,"session_id":"s1","result":"ok"}'
      ;;
  esac
done
"#;
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        coordinator.agents.set_commands(BTreeMap::from([(
            "claude-code".to_string(),
            script.display().to_string(),
        )]));
        // The wrapper of isolation runs this executable again, and a test binary cannot be one.
        coordinator.agents.set_isolate(false);
        let mut boss_definition = a_blank_definition("boss");
        boss_definition.delegates = vec!["worker".to_string()];
        coordinator.agents.save_definition(boss_definition).unwrap();
        let mut worker = a_blank_definition("worker");
        worker.token_budget = Some(5_000);
        coordinator.agents.save_definition(worker).unwrap();

        let (boss, _, boss_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (_, stub) = coordinator.conversation_owners[&boss];
        let agent = coordinator.work.lock().live_agent_mut(stub, boss).cloned().unwrap();
        let session = WorkSession {
            id: agent.session,
            name: "s".to_string(),
            branch: String::new(),
            worktree: false,
        };
        coordinator.work.lock().add_live_agent(project, agent, session);
        coordinator
            .conversation_owners
            .insert(boss, (client.id(), project));
        let pending = coordinator.pending_conversations.get_mut(&boss).unwrap();
        pending.project_id = project;
        pending.definition = Some("boss".to_string());
        pending.cwd = path.clone();

        let start = crate::mcp::agents::Act::Start {
            definition: "worker".to_string(),
            project: None,
            prompt: "fix the parser".to_string(),
            title: None,
            background: true,
            task: None,
        };
        act(&mut coordinator, boss, start).unwrap();
        pick(&mut coordinator, client.id(), boss, "Accept once");
        // The result of the card is a turn of the parent. It ends here.
        coordinator.conversations[&boss].end_turn_for_test();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !told(&boss_got).contains("the parser is fixed") {
            assert!(
                Instant::now() < deadline,
                "no report: {} {:?}",
                told(&boss_got),
                coordinator.digests.values().map(|it| it.snapshot()).collect::<Vec<_>>()
            );
            coordinator.report_ended_turns();
            coordinator.flush_mail();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(told(&boss_got).contains("an agent that you started"));
        let budgets: Vec<_> = coordinator
            .crew
            .members()
            .filter_map(|(_, member)| member.budget)
            .collect();
        assert_eq!(budgets, [5_000], "the launch reads it from the definition");
        for agent in coordinator.conversations.keys().copied().collect::<Vec<_>>() {
            coordinator.end_conversation(agent, StopReason::Cancelled);
        }
    }

    /// The whole of a start: the card, the child with its lineage, and the first message in its
    /// inbox. The child runs under its parent's reach.
    #[test]
    fn an_accepted_start_opens_a_child_that_works_for_its_parent() {
        use crate::mcp::agents::Act;
        use kubiq_proto::messages::AgentReach;
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let project = coordinator_project(&mut coordinator, &path);
        let define = |id: &str, reach, delegates: &[&str]| kubiq_proto::messages::AgentDefinition {
            reach,
            delegates: delegates.iter().map(|it| it.to_string()).collect(),
            ..a_blank_definition(id)
        };
        let mut worker = define("worker", AgentReach::Kubiq, &[]);
        worker.prompt = Some("Test each fix.".to_string());
        let mut plain = define("plain", AgentReach::Kubiq, &[]);
        plain.agent_type = "opencode".to_string();
        plain.prompt = worker.prompt.clone();
        for definition in [
            define("boss", AgentReach::Project, &["worker", "plain"]),
            worker,
            plain,
        ] {
            coordinator.agents.save_definition(definition).unwrap();
        }
        let boss = AgentId::generate();
        coordinator.dispatch(client.id(), start_message(boss, project, "boss"));
        coordinator
            .agents
            .mcp_agents()
            .register(crate::mcp::AgentFacts {
                key: boss.to_string(),
                reach: AgentReach::Project,
                ..Default::default()
            });
        let start = |definition: &str| Act::Start {
            definition: definition.to_string(),
            project: None,
            prompt: "fix the parser".to_string(),
            title: Some("Parser".to_string()),
            background: true,
            task: None,
        };
        assert!(act(&mut coordinator, boss, start("boss")).is_err(), "not a delegate");
        act(&mut coordinator, boss, start("worker")).unwrap();
        assert_eq!(coordinator.conversation_owners.len(), 1, "nothing starts yet");
        pick(&mut coordinator, client.id(), boss, "Accept once");
        assert_eq!(coordinator.conversation_owners.len(), 2);
        let child = *coordinator
            .conversation_owners
            .keys()
            .find(|id| **id != boss)
            .unwrap();
        let agent = coordinator
            .work
            .lock()
            .live_agent_mut(project, child)
            .cloned()
            .unwrap();
        assert_eq!(agent.parent, Some(boss));
        assert_eq!(agent.title.as_deref(), Some("Parser"));
        assert!(agent.control.background);
        assert_eq!(agent.control.waiting, 1);
        assert_eq!(agent.control.reach, AgentReach::Project, "never wider than its parent");
        let pending = &coordinator.pending_conversations[&child];
        assert_eq!(
            pending.system_prompt.as_ref().map(|it| it.text.as_str()),
            Some("Test each fix."),
            "the prompt of its definition"
        );
        assert_eq!(pending.opening, None);
        let first = coordinator.crew.member(child).inbox[0].text.clone();
        assert!(first.contains("fix the parser") && first.contains("agent_report"));
        assert_eq!(
            coordinator.family_mcps(child, &[]),
            vec!["kubiq-agents".to_string()]
        );
        act(&mut coordinator, boss, start("plain")).unwrap();
        pick(&mut coordinator, client.id(), boss, "Accept once");
        let plain = coordinator
            .pending_conversations
            .values()
            .find(|it| it.agent_type == "opencode")
            .expect("the third agent");
        assert_eq!(plain.system_prompt, None);
        assert_eq!(
            plain.opening.as_deref(),
            Some("Test each fix."),
            "a harness with no system prompt gets it with the first message"
        );

        let once = act(&mut coordinator, boss, start("worker")).unwrap();
        assert_eq!(once["status"], "waiting_for_the_user", "once is once");

        coordinator.dispatch(
            client.id(),
            Message::SetConversationBackground {
                agent_id: child,
                background: false,
            },
        );
        assert!(!coordinator.control_of(child).background);
        assert!(!coordinator.crew.member(child).owes);
    }

    /// A mission's agents are started, prompted and connected by the code of the agents that work
    /// with other agents (`D327`).
    #[cfg(unix)]
    #[test]
    fn a_missions_agents_are_a_family_with_one_mailbox() {
        use crate::mcp::agents::Act;
        use kubiq_proto::mission::{Driver, MissionField, MissionTaskAction};
        use kubiq_proto::work::{Level, Status, mail_sender};
        use std::os::unix::fs::PermissionsExt as _;
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let project = coordinator_project(&mut coordinator, &path);
        let script = path.join("claude");
        std::fs::write(&script, "#!/bin/sh\nexec cat >/dev/null\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        coordinator.agents.set_commands(BTreeMap::from([(
            "claude-code".to_string(),
            script.display().to_string(),
        )]));
        coordinator.agents.set_isolate(false);
        for tag in ["coordinator", "worker"] {
            let mut definition = a_blank_definition(tag);
            definition.tags = vec![tag.to_string()];
            definition.delegates = vec!["worker".to_string()];
            coordinator.agents.save_definition(definition).unwrap();
        }
        let session = SessionId::generate();
        coordinator.dispatch(
            client.id(),
            Message::ProjectsHeld {
                projects: vec![project],
                session_id: session,
                remotes: Vec::new(),
            },
        );
        let (mission, task) = {
            let mut work = coordinator.work.lock();
            work.create(project, "ship it".to_string(), None);
            work.create(project, "the work".to_string(), None);
            let tasks = work.tasks(project).1;
            let id = |title: &str| tasks.iter().find(|t| t.title == title).unwrap().id;
            let (mission, task) = (id("ship it"), id("the work"));
            work.edit(project, mission, |t| {
                t.level = Some(Level::Mission);
                t.status = Status::InProgress;
                t.mission = Some(Default::default());
                true
            });
            work.edit(project, task, |t| {
                t.parent = Some(mission);
                t.status = Status::Ready;
                true
            });
            (mission, task)
        };

        // The coordinator driver opens the coordinator, in the window's session, with its brief.
        coordinator.dispatch(
            client.id(),
            Message::SetMissionField {
                project_id: project,
                task_id: mission,
                field: MissionField::Driver(Driver::Coordinator),
            },
        );
        let settings = |it: &Coordinator| {
            let tasks = it.work.lock().tasks(project).1;
            tasks.into_iter().find(|t| t.id == mission).unwrap().mission.unwrap()
        };
        let boss = settings(&coordinator).coordinator_agent.expect("it opened");
        let record = coordinator.work.lock().live_agent_mut(project, boss).cloned().unwrap();
        assert_eq!((record.session, record.task), (session, Some(mission)));
        assert!(coordinator.conversations.contains_key(&boss), "its brief started it");

        // `start_task`: the worker is its child, and it knows how to report.
        coordinator.dispatch(
            kubiq_proto::bus::HOST_VOICE,
            Message::MissionTask {
                project_id: project,
                task_id: task,
                action: MissionTaskAction::Start,
            },
        );
        let worker = coordinator
            .work
            .lock()
            .tasks(project)
            .1
            .iter()
            .find(|t| t.id == task)
            .and_then(|t| t.worker)
            .expect("the worker started");
        assert_eq!(coordinator.crew.member(worker).parent, Some(boss));
        assert!(!coordinator.crew.member(worker).background);
        let prompts = conversation_record::prompts(&coordinator.sessions(), worker);
        let first = format!("{prompts:?}");
        assert!(first.contains("agent_report"), "{first}");
        assert!(first.contains("Message from mission"), "{first}");

        // Its report needs no card, and waits for the coordinator between the mission's updates.
        coordinator.crew.take_mail(boss);
        let report = Act::Report {
            status: "blocked".to_string(),
            message: "which name?".to_string(),
        };
        act(&mut coordinator, worker, report).unwrap();
        coordinator.work.lock().move_task(project, task, Status::InReview, None);
        coordinator.wake_runner(project, task);
        let inbox = coordinator.crew.member(boss).inbox.clone();
        assert_eq!(inbox.len(), 2, "{inbox:?}");
        assert!(inbox[0].text.contains("which name?"));
        assert_eq!(mail_sender(&inbox[1].text), Some("T-1"), "a mission is named by its key");
        assert!(inbox[1].text.contains("is finished"));

        // Only the mission starts its agents, whatever the definition lets it start.
        let start = Act::Start {
            definition: "worker".to_string(),
            project: None,
            prompt: "help".to_string(),
            title: None,
            background: true,
            task: None,
        };
        let refused = act(&mut coordinator, boss, start).unwrap_err();
        assert!(refused.contains("start_task"), "{refused}");

        // Another coordinator takes the inbox and the worker.
        let next = AgentId::generate();
        coordinator.dispatch(client.id(), start_message(next, project, "coordinator"));
        coordinator.hand_over(boss, next);
        assert!(coordinator.crew.member(boss).inbox.is_empty());
        assert_eq!(coordinator.crew.member(next).inbox.len(), 2);
        assert_eq!(coordinator.crew.member(worker).parent, Some(next));

        // A line of the restart scan starts nothing.
        coordinator.crew.take_mail(next);
        coordinator.mission_mail(crate::mission::Notice {
            project,
            mission,
            to: next,
            text: "a worker is gone".to_string(),
            from: crate::mission::Origin::Restart,
        });
        coordinator.flush_mail();
        assert!(!coordinator.conversations.contains_key(&next));
        assert_eq!(coordinator.crew.member(next).inbox.len(), 1);

        for agent in coordinator.conversations.keys().copied().collect::<Vec<_>>() {
            coordinator.end_conversation(agent, StopReason::Cancelled);
        }
    }

    /// An agent over every project, and a window that holds its own project and the folder `there`.
    fn an_agent_over(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
        there: &std::path::Path,
    ) -> (AgentId, ProjectId, ProjectId, crate::conversation::test_support::Written) {
        let (agent, home, got) = seed_live_conversation_writing(coordinator, client, 0);
        coordinator.agents.mcp_agents().register(crate::mcp::registry::AgentFacts {
            key: agent.to_string(),
            reach: kubiq_proto::messages::AgentReach::Kubiq,
            ..Default::default()
        });
        let other = coordinator_project(coordinator, there);
        holds(coordinator, client, vec![home, other]);
        (agent, home, other, got)
    }

    fn holds(
        coordinator: &mut Coordinator,
        client: &kubiq_proto::bus::Client,
        projects: Vec<ProjectId>,
    ) {
        coordinator.dispatch(
            client.id(),
            Message::ProjectsHeld {
                projects,
                session_id: SessionId::generate(),
                remotes: Vec::new(),
            },
        );
    }

    fn answer_card(coordinator: &mut Coordinator, client: ClientId, agent: AgentId, label: &str) {
        let raised = coordinator.armed.fire(agent);
        assert_eq!(raised.len(), 1, "one card for one action");
        let offered = &raised[0].questions[0].options;
        assert!(offered.iter().any(|it| it.label == label), "{offered:?}");
        coordinator.dispatch(
            client,
            Message::AnswerAsk {
                agent_id: agent,
                ask_id: raised[0].ask_id,
                outcome: kubiq_proto::ask::AskOutcome::Answered(vec![
                    kubiq_proto::ask::AskAnswer {
                        question: 0,
                        chosen: vec![label.to_string()],
                        other: None,
                        notes: None,
                        fields: Vec::new(),
                    },
                ]),
            },
        );
    }

    /// A read of another open project runs at once. A write runs when the user accepts, and again
    /// while the lease lasts. It ends with the project (`D328`).
    #[test]
    fn a_call_in_another_project_reads_at_once_and_writes_with_a_card() {
        use crate::mcp::catalogue::MANAGE_KUBIQ_TASKS;
        use crate::mcp::cross::{Entry, Named};
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let there = dir.path().canonicalize().unwrap().join("api");
        std::fs::create_dir(&there).unwrap();
        let (agent, home, other, got) = an_agent_over(&mut coordinator, &client, &there);
        let call = |tool: &str, project: &str, title: &str| Named {
            server: MANAGE_KUBIQ_TASKS,
            tool: tool.to_string(),
            arguments: serde_json::json!({"title": title}),
            project: project.to_string(),
        };
        let titles = |it: &Coordinator| -> Vec<String> {
            it.work.lock().tasks(other).1.into_iter().map(|t| t.title).collect()
        };

        let Entry::Go(facts) =
            coordinator.enter_project(agent, call("overview", "api", "")).unwrap()
        else {
            panic!("a read needs no card");
        };
        assert_eq!(facts.id, other.to_string());
        let refused = coordinator.enter_project(agent, call("delete_task", "api", ""));
        assert!(refused.unwrap_err().contains("only in your own project"));
        assert!(coordinator.enter_project(agent, call("overview", "web", "")).is_err());

        let create = || call("create_task", "api", "fix the parser");
        let filed = coordinator.enter_project(agent, create()).unwrap();
        assert!(matches!(filed, Entry::Filed(_)));
        assert!(titles(&coordinator).is_empty());
        answer_card(&mut coordinator, client.id(), agent, "Accept for 2 hours");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !told(&got).contains("The user accepted create_task in api") {
            assert!(std::time::Instant::now() < deadline, "{}", told(&got));
            std::thread::sleep(std::time::Duration::from_millis(5));
            coordinator.collect_settled_writes();
        }
        assert_eq!(titles(&coordinator), ["fix the parser"]);
        let again = coordinator.enter_project(agent, create()).unwrap();
        assert!(matches!(again, Entry::Go(_)), "the lease covers it");

        // The user closes the project: its content is out of reach, and the lease is gone.
        holds(&mut coordinator, &client, vec![home]);
        assert!(coordinator.enter_project(agent, call("overview", "api", "")).is_err());
        assert!(coordinator.control_of(agent).leases.is_empty());
        let rows = coordinator.project_rows();
        let row = rows.iter().find(|row| row.id == other).unwrap();
        assert!(!row.open && row.tasks.is_empty());
    }

    /// The settings page gets a definition with no project and no agent. An edit stays, and only a
    /// reset gives the built-in definition back (`D345`).
    #[cfg(unix)]
    #[test]
    fn the_settings_of_the_kubiq_agent_need_no_start() {
        let (mut coordinator, client) = test_coordinator();
        coordinator.agents.set_commands(BTreeMap::from([(
            "claude-code".to_string(),
            "/bin/sh".to_string(),
        )]));
        let ask = |it: &mut Coordinator, reset| {
            it.dispatch(client.id(), Message::EnsureKubiqDefinition { reset });
            let said: Vec<Message> = client.from_host().try_iter().collect();
            assert!(
                !said.iter().any(|it| matches!(
                    it,
                    Message::ProjectAdded { .. } | Message::ConversationStarted { .. }
                )),
                "no project is made and no agent starts"
            );
            said.into_iter()
                .find_map(|it| match it {
                    Message::AgentDefinitions { definitions, .. } => {
                        definitions.into_iter().find(|it| it.id == "Kubiq")
                    }
                    _ => None,
                })
                .expect("the list has the definition")
        };

        let built_in = ask(&mut coordinator, false);
        assert_eq!(
            built_in.reach,
            kubiq_proto::messages::AgentReach::Kubiq,
            "it is the built-in definition"
        );
        let mut edited = built_in.clone();
        edited.prompt = Some("Be brief.".to_string());
        edited.mcps.clear();
        coordinator.agents.save_definition(edited.clone()).unwrap();

        assert_eq!(ask(&mut coordinator, false), edited, "an edit stays");
        assert_eq!(ask(&mut coordinator, true), built_in);
    }

    /// The first use makes the system project and the definition. No agent is offered the project,
    /// nobody can forget it, and a start needs the window to hold it (`D329`).
    #[cfg(unix)]
    #[test]
    fn the_kubiq_agent_gets_a_project_and_a_definition_at_its_first_use() {
        use std::os::unix::fs::PermissionsExt as _;
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let script = dir.path().canonicalize().unwrap().join("claude");
        std::fs::write(&script, "#!/bin/sh\ncat > /dev/null\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        coordinator.agents.set_commands(BTreeMap::from([(
            "claude-code".to_string(),
            script.display().to_string(),
        )]));
        coordinator.agents.set_isolate(false);
        let mut worker = a_blank_definition("Fixer");
        worker.tags = vec![kubiq_proto::messages::TAG_WORKER.to_string()];
        coordinator.agents.save_definition(worker).unwrap();
        let open = |it: &mut Coordinator, start| -> Vec<Message> {
            it.dispatch(client.id(), Message::OpenKubiqAgent { start });
            client.from_host().try_iter().collect()
        };
        let answer = |said: &[Message]| {
            said.iter()
                .find_map(|it| match it {
                    Message::KubiqAgent { project_id, error } => Some((*project_id, error.clone())),
                    _ => None,
                })
                .expect("the page gets an answer")
        };

        let said = open(&mut coordinator, false);
        let (project, error) = answer(&said);
        let project = project.expect("the project was made");
        assert_eq!(error, None);
        let added: Vec<_> = said
            .iter()
            .filter_map(|it| match it {
                Message::ProjectAdded { project } => Some(&project.record),
                _ => None,
            })
            .collect();
        assert_eq!(added.len(), 1, "one message says all of it");
        assert!(added[0].system && added[0].id == project);
        assert!(std::path::Path::new(&added[0].path).is_dir());
        assert!(
            !coordinator
                .agents
                .definitions()
                .unwrap()
                .iter()
                .any(|it| it.id == "Kubiq"),
            "a look at the page writes no definition"
        );

        let (again, error) = answer(&open(&mut coordinator, true));
        assert_eq!(again, Some(project));
        assert!(error.unwrap().contains("does not hold"));

        holds(&mut coordinator, &client, vec![project]);
        let said = open(&mut coordinator, true);
        assert_eq!(answer(&said), (Some(project), None));
        let started = said.iter().find_map(|it| match it {
            Message::ConversationStarted {
                project_id, agent, ..
            } => Some((*project_id, agent.clone())),
            _ => None,
        });
        let (at, agent) = started.expect("the agent started");
        assert_eq!((at, agent.parent), (project, None));
        assert_eq!(
            agent.control.reach,
            kubiq_proto::messages::AgentReach::Kubiq
        );
        assert_eq!(agent.control.budget, None, "no budget unless the user sets one");
        let prompt = coordinator.pending_conversations[&agent.id].system_prompt.clone();
        assert!(prompt.unwrap().text.starts_with("You are the Kubiq agent."));
        let definitions = coordinator.agents.definitions().unwrap();
        let kubiq = definitions.iter().find(|it| it.id == "Kubiq").unwrap();
        assert_eq!(
            kubiq.delegates,
            ["Fixer", "Worker"],
            "it may start each worker, and not the planner"
        );

        assert!(
            coordinator
                .project_rows()
                .iter()
                .all(|row| row.id != project)
        );
        coordinator.dispatch(
            client.id(),
            Message::ForgetProject {
                project_id: project,
            },
        );
        assert!(coordinator.projects.record(project).is_some());
    }

    /// A proposal needs the user each time. The agent hears when the window has the project, and
    /// the new project has its first tasks (`D328`).
    #[test]
    fn a_proposed_project_opens_behind_and_the_agent_hears_it() {
        use crate::mcp::agents::Act;
        use crate::mcp::projects::{Proposal, Source};
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let there = base.join("api");
        std::fs::create_dir(&there).unwrap();
        let (agent, home, other, got) = an_agent_over(&mut coordinator, &client, &there);
        // What it got, and what waits for the end of its turn.
        let heard =
            |it: &Coordinator| format!("{}{:?}", told(&got), it.held_answers.get(&agent));
        let open = || Act::Open {
            project: other,
            reason: "the release waits for it".to_string(),
        };
        let asked = || {
            client.from_host().try_iter().find_map(|message| match message {
                Message::OpenProjectBehind { project_id } => Some(project_id),
                _ => None,
            })
        };
        assert_eq!(act(&mut coordinator, agent, open()).unwrap()["status"], "open");
        holds(&mut coordinator, &client, vec![home]);

        act(&mut coordinator, agent, open()).unwrap();
        answer_card(&mut coordinator, client.id(), agent, "Don't open");
        assert_eq!(asked(), None);
        assert!(heard(&coordinator).contains("did not accept the opening of api"));

        act(&mut coordinator, agent, open()).unwrap();
        answer_card(&mut coordinator, client.id(), agent, "Open");
        assert_eq!(asked(), Some(other));
        assert!(!heard(&coordinator).contains("is open"), "the window did not answer yet");
        holds(&mut coordinator, &client, vec![home, other]);
        let opened = |project_id| Message::ProjectOpenedBehind {
            project_id,
            error: None,
        };
        coordinator.dispatch(client.id(), opened(other));
        assert!(heard(&coordinator).contains("the project 'api'"));

        let create = |path: &std::path::Path, source| {
            Act::Create(Proposal {
                name: "Fresh".to_string(),
                path: path.to_path_buf(),
                source,
                reason: "a new service".to_string(),
                tasks: vec!["one".to_string(), "two".to_string()],
            })
        };
        let known = act(&mut coordinator, agent, create(&there, Source::Folder));
        assert!(known.unwrap_err().contains("use project_open"));
        let fresh = base.join("fresh");
        act(&mut coordinator, agent, create(&fresh, Source::New { git: true })).unwrap();
        assert!(!fresh.exists(), "a proposal makes nothing");
        answer_card(&mut coordinator, client.id(), agent, "Create");
        let made = asked().expect("the window opens it");
        assert!(fresh.join(".git").is_dir());
        assert_eq!(coordinator.name_of_project(made), "Fresh");
        assert_eq!(coordinator.work.lock().tasks(made).1.len(), 2);
        coordinator.dispatch(client.id(), opened(made));
        assert!(heard(&coordinator).contains("created with 2 first tasks"));
        // Another window's answer is not this agent's.
        coordinator.dispatch(client.id(), opened(made));
        assert!(coordinator.proposed.is_empty());
    }

    /// The data of another project needs the approval also for a read, and a change goes straight
    /// to its own dialog (`D331`).
    #[test]
    fn a_read_of_another_projects_database_waits_for_the_user() {
        use crate::mcp::catalogue::{KUBIQ_SQL_READ, KUBIQ_SQL_WRITE};
        use crate::mcp::cross::{Entry, Named};
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let there = dir.path().canonicalize().unwrap().join("api");
        std::fs::create_dir(&there).unwrap();
        let (agent, _, _, _) = an_agent_over(&mut coordinator, &client, &there);
        let mut enter = |server, tool: &str| {
            let arguments = serde_json::json!({"sql": "SELECT 1", "connection": "main"});
            let named = Named {
                server,
                tool: tool.to_string(),
                arguments,
                project: "api".to_string(),
            };
            coordinator.enter_project(agent, named)
        };
        assert!(matches!(enter(KUBIQ_SQL_READ, "list_connections"), Ok(Entry::Go(_))));
        assert!(matches!(enter(KUBIQ_SQL_WRITE, "execute"), Ok(Entry::Go(_))));
        assert!(enter(KUBIQ_SQL_WRITE, "backup_database").is_err());
        assert!(matches!(enter(KUBIQ_SQL_READ, "query"), Ok(Entry::Filed(_))));
        let raised = coordinator.armed.fire(agent);
        let asked = &raised[0].questions[0].question;
        assert!(asked.contains("read the databases of the other project api"), "{asked}");
        assert!(asked.contains("\u{201c}main\u{201d}"), "{asked}");
    }

    /// A project behind a drone answers with what is on this machine. Its files are not here, and
    /// an agent starts there only while the window is connected (`D332`).
    #[test]
    fn a_project_on_another_machine_answers_what_is_here() {
        use crate::mcp::agents::Act;
        use crate::mcp::catalogue::{KUBIQ_TESTS, MANAGE_KUBIQ_TASKS, PROJECT_INFO};
        use crate::mcp::cross::{Entry, Named};
        use kubiq_proto::projects::{DroneOrigin, OriginVia};
        use kubiq_proto::settings::DronePreset;
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let there = dir.path().canonicalize().unwrap();
        let (agent, home, _, _) = an_agent_over(&mut coordinator, &client, &there);
        let origin = DroneOrigin {
            profile: None,
            root: String::new(),
            preset: DronePreset::Attached,
            linger_secs: None,
            via: Some(OriginVia {
                kind: "test".to_string(),
                target: "box".to_string(),
            }),
        };
        let name = Some("far".to_string());
        let replies =
            coordinator.projects.add_far("/srv/far", name, None, None, false, origin);
        let far = cross::project_of_replies(&replies).unwrap();
        assert!(coordinator.project_rows().iter().any(|row| row.id == far && row.remote));

        let open = Act::Open {
            project: far,
            reason: "the service is there".to_string(),
        };
        act(&mut coordinator, agent, open).unwrap();
        let raised = coordinator.armed.fire(agent);
        let shown = format!("{:?}", raised[0].questions[0]);
        assert!(shown.contains("/srv/far, on another machine"), "{shown}");
        coordinator.armed.close_for_agent(agent);

        holds(&mut coordinator, &client, vec![home, far]);
        let mut enter = |server, tool: &str| {
            let named = Named {
                server,
                tool: tool.to_string(),
                arguments: serde_json::json!({}),
                project: "far".to_string(),
            };
            coordinator.enter_project(agent, named)
        };
        let Ok(Entry::Go(facts)) = enter(MANAGE_KUBIQ_TASKS, "overview") else {
            panic!("its board is here");
        };
        assert!(!facts.path.starts_with("/srv/far"), "never the far path: {}", facts.path);
        for (server, tool) in [(KUBIQ_TESTS, "tests_list"), (PROJECT_INFO, "list_workspaces")] {
            let refused = enter(server, tool).unwrap_err();
            assert!(refused.contains("runs on another machine"), "{refused}");
        }

        let definition = kubiq_proto::messages::AgentDefinition {
            delegates: vec!["worker".to_string()],
            ..a_blank_definition("boss")
        };
        coordinator.agents.save_definition(definition).unwrap();
        coordinator.agents.save_definition(a_blank_definition("worker")).unwrap();
        let base = there.join("base");
        std::fs::create_dir(&base).unwrap();
        let base = coordinator_project(&mut coordinator, &base);
        let boss = AgentId::generate();
        coordinator.dispatch(client.id(), start_message(boss, base, "boss"));
        coordinator.agents.mcp_agents().register(crate::mcp::AgentFacts {
            key: boss.to_string(),
            reach: kubiq_proto::messages::AgentReach::Kubiq,
            ..Default::default()
        });
        let start = || Act::Start {
            definition: "worker".to_string(),
            project: Some("far".to_string()),
            prompt: "look at the service".to_string(),
            title: None,
            background: true,
            task: None,
        };
        let refused = act(&mut coordinator, boss, start()).unwrap_err();
        assert!(refused.contains("not connected"), "{refused}");
        coordinator.dispatch(
            client.id(),
            Message::ProjectsHeld {
                projects: vec![base, far],
                session_id: SessionId::generate(),
                remotes: vec![(far, "box".to_string())],
            },
        );
        let filed = act(&mut coordinator, boss, start()).unwrap();
        assert_eq!(filed["status"], "waiting_for_the_user");
    }

    /// What the user changes on the card is what Kubiq makes. A folder that does not fit is refused
    /// after the change too.
    #[test]
    fn the_user_changes_a_proposal_before_it_is_made() {
        use crate::mcp::projects::{Proposal, Source};
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let there = dir.path().canonicalize().unwrap();
        let (agent, _, _, got) = an_agent_over(&mut coordinator, &client, &there);
        let mut create = |folder: &str, name: &str| {
            let new = Proposal {
                name: "first".to_string(),
                path: there.join("first"),
                source: Source::New { git: false },
                reason: "it is needed".to_string(),
                tasks: Vec::new(),
            };
            act(
                &mut coordinator,
                agent,
                crate::mcp::agents::Act::Create(new),
            )
            .unwrap();
            let raised = coordinator.armed.fire(agent);
            let mut fields = raised[0].questions[0].fields.clone();
            assert_eq!(fields[0].value, "first");
            fields[0].value = name.to_string();
            fields[1].value = folder.to_string();
            coordinator.dispatch(
                client.id(),
                Message::AnswerAsk {
                    agent_id: agent,
                    ask_id: raised[0].ask_id,
                    outcome: kubiq_proto::ask::AskOutcome::Answered(vec![
                        kubiq_proto::ask::AskAnswer {
                            question: 0,
                            chosen: vec!["Create".to_string()],
                            other: None,
                            notes: None,
                            fields,
                        },
                    ]),
                },
            );
        };
        create("not/absolute", "second");
        create(&there.join("second").display().to_string(), "Second");
        assert!(told(&got).contains("must be an absolute path"));
        assert!(!there.join("first").exists());
        assert!(there.join("second").is_dir());
        assert!(
            coordinator
                .project_rows()
                .iter()
                .any(|row| row.name == "Second")
        );
    }

    /// Stop family holds the agent and each agent under it, and leaves the others.
    #[test]
    fn stop_family_holds_every_agent_under_it() {
        let (mut coordinator, client) = test_coordinator();
        let (boss, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (child, _, child_got) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (other, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        coordinator.crew.change(child, |it| it.parent = Some(boss));
        coordinator.crew.change(other, |it| it.hops = 1);
        coordinator.dispatch(client.id(), Message::StopAgentFamily { agent_id: boss });
        for (agent, held) in [(boss, true), (child, true), (other, false)] {
            assert_eq!(coordinator.crew.member(agent).held, held);
        }
        let text = "go on".to_string();
        act(
            &mut coordinator,
            boss,
            crate::mcp::agents::Act::Send { to: child, text },
        )
        .unwrap();
        coordinator.flush_mail();
        assert!(
            !told(&child_got).contains("go on"),
            "only the user starts it again"
        );
    }

    /// An approval with a time limit covers nothing while the user has the agent stopped, and a call
    /// that was on its way gets a card. A prompt of the user gives the approval back.
    #[test]
    fn a_stopped_agent_uses_no_lease() {
        let (mut coordinator, client) = test_coordinator();
        let (boss, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (other, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let action = crate::crew::Action::Message {
            to: other,
            text: "go".to_string(),
        };
        let scope = action.scope().unwrap();
        let until = now_ms() + 60_000;
        coordinator.crew.grant(boss, scope, "messages".to_string(), until);
        assert!(coordinator.has_lease(boss, &action));

        // It has no family, and Stop holds it all the same.
        coordinator.user_stopped(boss);
        assert!(!coordinator.has_lease(boss, &action));
        let text = "go".to_string();
        let send = crate::mcp::agents::Act::Send { to: other, text };
        let answer = act(&mut coordinator, boss, send).unwrap();
        assert_eq!(answer["status"], "waiting_for_the_user");
        assert!(coordinator.crew.member(other).inbox.is_empty());

        coordinator.user_spoke_to(boss);
        assert!(coordinator.has_lease(boss, &action));
    }

    /// The window asks again before a slow read ends. The second ask starts nothing.
    #[test]
    fn one_inspection_of_an_agent_runs_at_a_time() {
        let (mut coordinator, client) = test_coordinator();
        let (agent, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (end, ends) = flume::bounded::<()>(1);
        let slow = std::thread::spawn(move || {
            let _ = ends.recv();
        });
        let slow_id = slow.thread().id();
        coordinator.inspections.insert(agent, slow);
        coordinator.dispatch(client.id(), Message::InspectAgent { agent_id: agent });
        assert_eq!(coordinator.inspections[&agent].thread().id(), slow_id);

        end.send(()).unwrap();
        while !coordinator.inspections[&agent].is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        coordinator.dispatch(client.id(), Message::InspectAgent { agent_id: agent });
        assert_ne!(coordinator.inspections[&agent].thread().id(), slow_id);
    }

    /// The Info panel gets what the tool answers, and only for an agent of its own window.
    #[test]
    fn a_window_inspects_its_own_agent() {
        let (mut coordinator, client) = test_coordinator();
        let (agent, _, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        client.from_host().try_iter().for_each(drop);
        coordinator.dispatch(client.id(), Message::InspectAgent { agent_id: agent });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let inspection = loop {
            assert!(std::time::Instant::now() < deadline);
            match client
                .from_host()
                .recv_timeout(std::time::Duration::from_secs(1))
            {
                Ok(Message::AgentInspected {
                    agent_id,
                    inspection,
                }) if agent_id == agent => {
                    break inspection;
                }
                _ => {}
            }
        };
        assert!(!inspection.state.is_empty());
    }

    /// A clone that fails tells the agent why, and leaves nothing.
    #[test]
    fn a_proposed_clone_that_fails_is_told_to_the_agent() {
        let (mut coordinator, client) = test_coordinator();
        let dir = tempfile::TempDir::new().unwrap();
        let there = dir.path().canonicalize().unwrap();
        let (agent, _, _, got) = an_agent_over(&mut coordinator, &client, &there);
        let proposal = crate::mcp::projects::Proposal {
            name: "gone".to_string(),
            path: there.join("gone"),
            source: crate::mcp::projects::Source::Clone {
                url: "https://127.0.0.1:1/a/b.git".to_string(),
                asked: None,
                via: None,
            },
            reason: "it is needed".to_string(),
            tasks: Vec::new(),
        };
        act(&mut coordinator, agent, crate::mcp::agents::Act::Create(proposal)).unwrap();
        answer_card(&mut coordinator, client.id(), agent, "Create");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !told(&got).contains("the clone of 'gone' failed") {
            assert!(std::time::Instant::now() < deadline, "{}", told(&got));
            std::thread::sleep(std::time::Duration::from_millis(5));
            coordinator.register_clones();
        }
        assert!(!there.join("gone").exists());
    }

    /// The rows of the `kubiq-agents` tools: the caller's project always, another one only while a
    /// window holds it.
    #[test]
    fn an_agent_of_another_project_is_answered_only_while_a_window_holds_it() {
        let (mut coordinator, client) = test_coordinator();
        let (here, project, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let (there, other, _) = seed_live_conversation_writing(&mut coordinator, &client, 0);
        let sees = |coordinator: &mut Coordinator, everywhere| {
            let (answer, answered) = flume::bounded(1);
            let ask = crate::mcp::AgentsAsk::Rows {
                caller: None,
                project,
                everywhere,
                answer,
            };
            coordinator.agents_asks.0.send(ask).unwrap();
            coordinator.collect_agents_asks();
            let mut ids: Vec<String> =
                answered.recv().unwrap().rows.into_iter().map(|row| row.id).collect();
            ids.sort();
            ids
        };
        let both = {
            let mut ids = vec![here.to_string(), there.to_string()];
            ids.sort();
            ids
        };
        let hold = |coordinator: &mut Coordinator, projects| {
            coordinator.dispatch(
                client.id(),
                Message::ProjectsHeld {
                    projects,
                    session_id: SessionId::generate(),
                    remotes: Vec::new(),
                },
            );
        };
        assert_eq!(sees(&mut coordinator, true), [here.to_string()]);
        hold(&mut coordinator, vec![project, other]);
        assert_eq!(sees(&mut coordinator, true), both);
        assert_eq!(sees(&mut coordinator, false), [here.to_string()]);
        hold(&mut coordinator, vec![project]);
        assert_eq!(sees(&mut coordinator, true), [here.to_string()]);
        hold(&mut coordinator, vec![other]);
        coordinator.client_gone(client.id());
        assert!(!coordinator.is_held(other), "a window that goes holds nothing");
    }

    #[test]
    fn a_bound_tool_create_waits_for_the_provision_of_the_same_task() {
        let (mut coordinator, client) = test_coordinator();
        let (project, task) = project_with_a_task(&mut coordinator, &client);
        let binding = kubiq_proto::workspace::WorkspaceBinding::Task(task);

        // The mission asks first. Its launch is not pending in the missions state.
        coordinator.provision(a_provision(client.id(), project, binding));
        let (answer, answered) = flume::unbounded();
        coordinator
            .workspace_asks
            .0
            .send(crate::mcp::WorkspaceAsk::Create {
                project,
                spec: kubiq_proto::workspace::NewWorkspace {
                    branch: kubiq_proto::workspace::BranchSpec::New {
                        name: "feat/tool".to_string(),
                        base: None,
                    },
                    binding: Some(binding),
                    item: None,
                },
                answer,
            })
            .unwrap();
        coordinator.collect_workspace_asks();
        assert_eq!(
            coordinator.provisioning[&(project, binding)].len(),
            2,
            "the tool waits with the launch"
        );

        settle_workspaces(&mut coordinator);
        let record = answered
            .try_recv()
            .unwrap()
            .expect("the tool gets the record");
        assert_eq!(record.binding, Some(binding));
        assert_eq!(record.branch.as_deref(), Some("kubiq/bound"));
        let workspaces = &coordinator.projects.record(project).unwrap().workspaces;
        assert_eq!(workspaces.len(), 1, "one worktree between them");
        assert!(coordinator.provisioning.is_empty());
        // The launch was abandoned before the workspace was ready: it is not sent.
        assert!(
            !drain_all(&client)
                .iter()
                .any(|m| matches!(m, Message::Ping { nonce: 7 })),
            "a launch no longer pending is dropped"
        );
    }

    fn plain_project(coordinator: &mut Coordinator) -> ProjectId {
        let dir = tempfile::TempDir::new().unwrap().keep();
        let replies = coordinator.projects.add(
            &dir.to_string_lossy(),
            None,
            None,
            None,
            false,
            Default::default(),
        );
        replies
            .iter()
            .find_map(|reply| match reply.message() {
                Message::ProjectAdded { project } => Some(project.record.id),
                _ => None,
            })
            .expect("the project was added")
    }

    #[test]
    fn switching_away_schedules_a_git_release_and_returning_cancels_it() {
        let (mut coordinator, client) = test_coordinator();
        let (a, b) = (
            plain_project(&mut coordinator),
            plain_project(&mut coordinator),
        );
        coordinator.watch_project(client.id(), a);
        assert!(!coordinator.git_releases.pending(a));
        coordinator.watch_project(client.id(), b);
        assert!(coordinator.git_releases.pending(a), "a is unwatched now");
        assert!(!coordinator.git_releases.pending(b));
        coordinator.watch_project(client.id(), a);
        assert!(!coordinator.git_releases.pending(a), "returning cancels");
        assert!(coordinator.git_releases.pending(b));
    }

    #[test]
    fn a_project_another_window_watches_is_not_released() {
        let (mut coordinator, client) = test_coordinator();
        let other = kubiq_proto::bus::HOST_VOICE;
        let (a, b) = (
            plain_project(&mut coordinator),
            plain_project(&mut coordinator),
        );
        coordinator.watch_project(client.id(), a);
        coordinator.watch_project(other, a);
        coordinator.watch_project(client.id(), b);
        assert!(!coordinator.git_releases.pending(a));
        coordinator.client_gone(other);
        assert!(coordinator.git_releases.pending(a), "the last window left");
    }

    #[test]
    fn a_git_job_for_an_unwatched_project_arms_the_release_again() {
        let (mut coordinator, client) = test_coordinator();
        let a = plain_project(&mut coordinator);
        coordinator.git_job(client.id(), a, String::new(), git::Request::Overview);
        assert!(coordinator.git_releases.pending(a));
        coordinator.git_releases.cancel(a);
        coordinator.watch_project(client.id(), a);
        coordinator.git_job(client.id(), a, String::new(), git::Request::Overview);
        assert!(
            !coordinator.git_releases.pending(a),
            "a watched project is left alone"
        );
    }

    #[test]
    fn forgetting_a_projects_git_handles_clears_the_pending_release() {
        let (mut coordinator, client) = test_coordinator();
        let a = plain_project(&mut coordinator);
        coordinator.git_releases.arm(a, Instant::now());
        coordinator.git_forget(client.id(), a);
        assert!(!coordinator.git_releases.pending(a));
    }

    #[test]
    fn a_gone_windows_launches_stop_waiting_for_their_workspace() {
        let (mut coordinator, client) = test_coordinator();
        let owner = ProjectId::generate();
        let binding =
            kubiq_proto::workspace::WorkspaceBinding::Task(kubiq_proto::ids::TaskId::generate());
        let other = kubiq_proto::bus::HOST_VOICE;
        coordinator.provisioning.insert(
            (owner, binding),
            vec![
                BoundWaiter::Launch(Box::new(a_provision(client.id(), owner, binding))),
                BoundWaiter::Launch(Box::new(a_provision(other, owner, binding))),
            ],
        );
        coordinator.client_gone(client.id());
        let left = &coordinator.provisioning[&(owner, binding)];
        assert_eq!(left.len(), 1);
        assert!(matches!(&left[0], BoundWaiter::Launch(p) if p.client == other));
    }

    #[test]
    fn a_bound_workspace_being_removed_or_without_its_folder_is_not_answered() {
        let (mut coordinator, client) = test_coordinator();
        let (project, task) = project_with_a_task(&mut coordinator, &client);
        let binding = kubiq_proto::workspace::WorkspaceBinding::Task(task);
        coordinator.workspace_job(
            client.id(),
            project,
            git::worktree::Op::Create(kubiq_proto::workspace::NewWorkspace {
                branch: kubiq_proto::workspace::BranchSpec::New {
                    name: "feat/bound".to_string(),
                    base: None,
                },
                binding: Some(binding),
                item: None,
            }),
            git::worktree::Then::Answer,
        );
        settle_workspaces(&mut coordinator);
        let record = coordinator
            .bound_workspace(project, binding)
            .cloned()
            .expect("the bound workspace is answered");

        coordinator.removing.insert(record.id);
        assert!(coordinator.bound_workspace(project, binding).is_none());
        coordinator.removing.remove(&record.id);

        std::fs::remove_dir_all(&record.path).unwrap();
        assert!(coordinator.bound_workspace(project, binding).is_none());

        // A provision now makes a fresh one. The old worktree still holds the branch.
        let mut provision = a_provision(client.id(), project, binding);
        provision.branch = "feat/bound".to_string();
        coordinator.provision(provision);
        settle_workspaces(&mut coordinator);
        let fresh = coordinator
            .bound_workspace(project, binding)
            .expect("a fresh workspace is bound");
        assert_ne!(fresh.id, record.id);
        assert_eq!(fresh.branch.as_deref(), Some("feat/bound-2"));
    }
}
