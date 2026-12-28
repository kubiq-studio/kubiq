//! The MCP surface Kubiq exposes to the agents it hosts.
//!
//! An agent Kubiq starts knows nothing about Kubiq. It has a folder and a harness and no way to ask
//! what it is, where it is working, or how to tell the person watching that something happened.
//! This module is the answer: a small set of MCP servers Kubiq injects into a run, so the harness
//! reaches back through the one protocol every harness already speaks.
//!
//! ```text
//! one loopback port, bound once at startup
//!   POST /mcps/<agent-or-pane-id>/<mcp-name>
//!                    │              └── catalogue: which built-in answers
//!                    └── registry:  which agent is asking
//! ```
//!
//! **One server for every agent, not one server per agent.** A harness is handed a URL, and a URL
//! is the cheapest possible identity: the port is bound once, the listener holds no per-agent
//! state, and starting an agent costs a row in a map rather than a thread and a socket. Nothing is
//! remembered between two requests — the path says who is calling on every call — which is what
//! makes the whole of the lifecycle "register at launch, forget at retirement".
//!
//! **The path names the agent. A token proves it** (`D246`). Each run's injected servers carry
//! `Authorization: Bearer <token>`, minted per agent by the registry. The listener checks it, and
//! the library's `Host` and `Origin` rules, before it reads a body.
//!
//! - `catalogue`: which servers this build offers and what tools each answers — the one table the
//!   settings panel, `tools/list` and the composer all read
//! - `registry`: what the host knows about each running agent, keyed by the segment its URL
//!   carries, and the bearer token each agent's requests must present
//! - `server`: the listener, the routing and the JSON-RPC
//! - `tools`: what the built-in tools actually do
//! - `tasks`: the `manage-kubiq-tasks` server, talking to [`crate::work::Work`] through a shared
//!   handle
//! - `mission`: the `kubiq-mission` server the planner (and the final reviewer) works through,
//!   reaching a mission's brief, documents and tasks through [`crate::mission::Missions`] — the
//!   mission is resolved from who is calling rather than from an argument
//! - `plan`: the `kubiq-doc` server, reading and writing an annotated document — a project file by
//!   `path`, or a task's plan by `task_id` (`D229`) — through [`crate::plan::Plans`] on the same
//!   shape
//! - `kb`: the `kubiq-kb` server, reaching the project's knowledge base through [`crate::kb`] and
//!   its `ops` on the same shape
//! - `help`: the `kubiq-help` server, reaching Kubiq's own documentation through [`crate::help`] —
//!   an agent's read of the same manual a person opens with the `?` in the titlebar
//! - `ask`: the `kubiq-ask` server, one tool, `ask_user_question`, which files a dialog in
//!   [`crate::armed::Armed`] and returns at once, to be raised when the turn ends (`D175`, `D210`);
//!   the parked mode on [`crate::ask::Asks`] (`D138`) is retired but kept in the source
//! - `sql`: the `kubiq-sql-read` / `kubiq-sql-write` pair, reaching a project's database connections
//!   through [`crate::db::agent::AgentDb`] and answering in TOON — each call on a thread of its own,
//!   at most eight at once, like the other threaded calls (`D202`)
//!
//! - `store`: the `kubiq-store-read` / `kubiq-store-write` pair, reaching a project's object stores
//!   through [`crate::data::agent::AgentData`] as a `ServiceReach`, TOON answers, destructive
//!   changes confirmed (`D262`)
//!
//! - `testing`: the `kubiq-tests` server, a project's tests through [`crate::tests::Tests`] —
//!   the configuration, the tree, runs and their failures — answered on the call's own thread
//!
//! - `discovery`: the `kubiq-discovery` server, a project discovery's draft through
//!   [`crate::discovery::Discoveries`], injected only into the agent a discovery started
//!
//! - `figure`: the `kubiq-figure` server, one tool, `draw_figure`, for every hosted agent unless
//!   `HostSettings::figures` is off. The host draws and checks a figure and files it in
//!   [`crate::figures::Figures`]. A format only the interface draws, and every preview, is a round
//!   trip to one window ([`kubiq_proto::messages::Message::FigureRender`]) that waits in
//!   [`crate::browser::Commands`]
//!
//! - `canvas`: the `kubiq-canvas` server for the agent of a chat while `HostSettings::canvas` is on,
//!   and the `kubiq-canvas-page` server for the background agent that writes the page, both over
//!   [`crate::canvas::Canvases`]
//!
//! - `ext`: the servers an edition contributes (`D268`), served as a `ServiceReach` with the
//!   caller's facts, the SQL servers' reach and `DbReach`
//!
//! - `workspaces`: `project-info`'s `list_workspaces` and `create_workspace` (D252), answered by a
//!   round trip to the run loop on a thread of their own; `create_workspace` only for a definition
//!   that grants `may_create_workspace`
//!
//! - `agents`: the `kubiq-agents` server, how one agent sees the others: a list, and one agent's
//!   runtime, context, tasks and transcript, inside its definition's reach
//! - `code_nav`: the `kubiq-nav` server, code navigation for every hosted agent —
//!   `find_definition`, `find_references` and `project_symbols` — answered on the call's own thread
//!   by [`crate::nav`]'s lookups, against the scope the run loop resolves for the agent's folder
//!
//! - `cli`: the `kubiq-cli` server and `kubiq mcp-tool`, the command that calls a run's tools from its
//!   shell (`D333`)
//!
//! - `browser`: the `kubiq-browser` server, driving the project's internal browser tabs: each call
//!   says [`kubiq_proto::messages::Message::BrowserCommand`], parks on [`crate::browser::Commands`]
//!   on a thread of its own, and returns what the window replied — or a timeout
//! - `remote`: the `kubiq-remote` server, an agent bound to a drone working on the far machine on
//!   the browser's shape: each call says [`kubiq_proto::messages::Message::RemoteToolCall`], parks
//!   on [`RemoteCalls`], and returns the drone's relayed result as compact text (`D226`)
//! - `proxy`, `relay`, `auth`, `sign_in`: a remote MCP server that needs an OAuth sign-in (`D248`) —
//!   the `/proxy/<agent>/<server>` route, the stdio relay for an ACP agent, the grants and the
//!   composition rewrite, and the sign-in flow
//!
//! - `space_user`: how a handler asks the user of a space, when a space is the caller
//!
//! The boundary this sits inside is the ordinary one: nothing here draws. A notification a tool
//! raised goes through [`kubiq_proto::bus::Voice`] as
//! [`kubiq_proto::messages::Message::RaiseNotification`]; a task a tool created, changed or deleted
//! is posted to every window as the same work-family message a click would have produced, so the
//! board redraws without the coordinator answering a question.

pub mod agents;
mod archify;
mod ask;
pub mod auth;
mod browser;
mod canvas;
pub mod catalogue;
pub mod cli;
#[cfg(feature = "index")]
pub mod code_nav;
pub mod cross;
mod discovery;
pub mod ext;
mod figure;
mod help;
mod kb;
mod mission;
mod notebook;
mod plan;
pub mod projects;
pub mod proxy;
pub mod registry;
pub mod relay;
pub mod remote;
mod runbook;
pub mod server;
pub mod sign_in;
pub mod space_user;
#[cfg(feature = "spaces")]
pub(crate) mod format;
#[cfg(feature = "spaces")]
mod space_channel;
#[cfg(feature = "spaces")]
mod spaces;
#[cfg(feature = "db")]
pub mod sql;
#[cfg(feature = "data")]
pub mod store;
mod tasks;
mod testing;
mod tools;
pub mod workspaces;

use std::sync::Arc;

use kubiq_proto::bus::Mailbox;

use crate::work;

#[cfg(feature = "db")]
pub use sql::SqlReach;

/// How the SQL servers reach the databases. Without the `db` feature there is nothing to reach and
/// no value of this type: a build that lacks it passes `None` and the two servers answer that this
/// host has no databases for agents.
#[cfg(not(feature = "db"))]
pub enum SqlReach {}

pub use agents::{AgentRow, AgentsAsk, reach as agents_reach};
pub use archify::slug;
pub use canvas::reach as canvas_reach;
pub use catalogue::{canonical, catalogue, knows};
#[cfg(feature = "index")]
pub use code_nav::{CodeAsk, reach as code_reach};
pub use discovery::reach as discovery_reach;
pub use figure::{
    FORMATS as FIGURE_FORMATS, Window as FigureWindow, answered as figure_answered, brief_files,
    reach as figure_reach,
};
pub use registry::{AgentFacts, ProjectFacts, Registry};
pub use remote::RemoteCalls;
pub use notebook::reach as notebook_reach;
pub use runbook::reach as runbook_reach;
#[cfg(feature = "spaces")]
pub use spaces::reach as spaces_reach;
pub(crate) use tasks::mutate;
pub use testing::reach as tests_reach;
pub use cross::CrossReach;
pub use projects::reach as projects_reach;
pub use server::{Serving, start};
pub use workspaces::{WorkspaceAsk, reach as workspaces_reach};

/// How the task tools reach the board, and how they tell every window what they changed.
///
/// Held by the listener for the life of the process. The handle is the same [`work::Handle`] the
/// coordinator uses, so an agent and a window never disagree about what the file holds.
#[derive(Clone)]
pub struct WorkAccess {
    pub work: work::Handle,
    pub everyone: Mailbox,
    /// How a board change reaches the host's own run loop.
    ///
    /// **The mission runner is why this is here.** It runs on the coordinator's thread with no
    /// timer, and `use-task::change_state` — a worker saying it has finished — happens on this
    /// listener's thread instead. The tool says
    /// [`kubiq_proto::messages::Message::MissionSchedule`] into the host's own inbox and the run
    /// loop does the deciding, exactly as `kubiq-ask` says
    /// [`kubiq_proto::messages::Message::AskUser`] (`D138`). It names the task, not the mission:
    /// nothing here has to know whether the task is in one.
    pub wake: kubiq_proto::bus::Voice,
    /// Which tasks have the text of a work item, so a tool says that it is data.
    pub remote: crate::tasksrc::store::RemoteText,
}

impl WorkAccess {
    /// Tell the mission runner that this task moved.
    pub fn schedule(&self, project_id: kubiq_proto::ids::ProjectId, task_id: kubiq_proto::ids::TaskId) {
        let message = kubiq_proto::messages::Message::MissionSchedule {
            project_id,
            task_id,
        };
        self.wake.say(message);
    }
}

/// How the `kubiq-doc` tools reach a task's plan or a project file, and how they tell every window what changed.
///
/// **Just the plan store, deliberately.** The level check every plan operation needs — a plan
/// belongs to any task carrying a [`kubiq_proto::work::Level`], not to an ordinary task — happens
/// inside [`crate::plan::Plans`] itself, which holds its own [`work::Handle`] for exactly that.
/// The tool handlers in [`super::plan`] never see a work handle at all: they call
/// [`crate::plan::Plans::load`] / [`crate::plan::Plans::save`] and read the refusal, if any, back
/// out of the [`crate::reply::Reply`] list those already return. On the decision recorded in
/// `_docs/wip/planning-system.md` — `PlanReach` holds the plan store, not the work handle.
#[derive(Clone)]
pub struct PlanReach {
    pub plans: crate::plan::Handle,
    pub everyone: Mailbox,
    /// The running agents, so a refusal on a document bound to another agent (`D207`) can name
    /// that agent the way the interface does rather than by id.
    pub agents: Registry,
}

/// How the mission tools reach the mission the caller is in, and how they tell every window what
/// they changed.
///
/// **Just the missions**, on [`PlanReach`]'s own footing and for its reason: the parent-task check
/// every mission operation needs lives inside [`crate::mission::Missions`], which holds its own
/// [`work::Handle`] for exactly that. The tools that reach past the mission — the task writes for
/// the board, `write_document` and `read_document` for the plan store — are handed the
/// [`WorkAccess`] and [`PlanReach`] the listener already carries.
pub struct MissionReach {
    pub missions: crate::mission::Handle,
    pub everyone: Mailbox,
}

/// How the knowledge-base tools reach a project's documents, and how they tell every window what
/// they changed.
///
/// Named for the reach rather than for access, because [`kubiq_proto::kb::KbAccess`] already means
/// something else in this family — whether a source may be written to — and two types spelled the
/// same in one call chain is a confusion nobody should have to hold.
///
/// [`crate::kb::Kb`] is shared rather than copied: it owns the in-memory `Syncing`/`Failed`
/// overrides a fetch writes, so a listener holding its own would answer a state the coordinator
/// has never heard of. Mutations go through [`crate::kb::ops`], which needs no handle at all —
/// only the source and the base path [`crate::kb::Kb`] resolves.
#[derive(Clone)]
pub struct KbReach {
    pub kb: Arc<crate::kb::Kb>,
    pub everyone: Mailbox,
}

/// How the help tools reach Kubiq's own documentation.
///
/// No `everyone` mailbox: nothing a help tool does changes anything a window would need to
/// re-draw for — every tool here only reads a catalogue [`crate::help::Help`] has already
/// resolved, on the same standing [`crate::help`]'s module doc gives for why that resolution
/// itself needs no thread either. `Arc` for the reason [`KbReach`]'s does: the coordinator holds
/// one clone, the listener thread another, and both must see the one cached outcome.
pub struct HelpReach {
    pub help: Arc<crate::help::Help>,
}

/// How the diagram tools reach the windows: the one mailbox their two broadcasts go through
/// ([`kubiq_proto::messages::Message::ArchifyShow`], [`kubiq_proto::messages::Message::ArchifyToolCall`]).
/// Everything else a diagram tool does is a read or a write under the agent's own project folder.
#[derive(Clone)]
pub struct ArchifyReach {
    pub everyone: Mailbox,
}

/// A built-in server whose tools a host service answers: `call(tool, arguments, facts)`, run on a
/// thread of its own per call ([`server::start`]'s `services`). The generic shape of a server that
/// needs nothing from the listener but the caller's [`AgentFacts`] — the service closes over its own
/// handle. The server's tools are still a row in [`catalogue`], which `tools/list` reads. An object
/// that carries `png_base64` is answered as MCP image content, with its `text` beside it.
#[derive(Clone)]
pub struct ServiceReach {
    /// The catalogue slug it answers (`kubiq-runbook`).
    pub slug: &'static str,
    #[allow(clippy::type_complexity)]
    pub call: Arc<dyn Fn(&str, &serde_json::Value, &AgentFacts) -> Result<serde_json::Value, String> + Send + Sync>,
}

/// How the browser tools reach a window: the table a call waits in until the window's
/// [`kubiq_proto::messages::Message::BrowserReply`] arrives. The command itself goes out through
/// the listener's [`kubiq_proto::bus::Voice`], and the coordinator addresses it — the tool knows
/// nothing about clients. `Arc` for [`AskReach`]'s reason: the coordinator releases into the same
/// table the call thread waits in.
///
/// Every clone shares one count of calls in flight, capped at [`browser::MAX_CALLS`] — the SQL
/// servers' discipline (`D202`): each call holds a thread for up to the timeout, so the next one
/// past the cap is refused as busy rather than queued.
#[derive(Clone)]
pub struct BrowserReach {
    pub commands: Arc<crate::browser::Commands>,
    inflight: Arc<std::sync::atomic::AtomicUsize>,
}

/// How the remote tools reach a drone: the table a call waits in until the window relays the
/// drone's [`kubiq_proto::messages::Message::RemoteToolResult`]. [`BrowserReach`]'s shape and cap
/// ([`remote::MAX_CALLS`]), for its reasons.
#[derive(Clone)]
pub struct RemoteReach {
    pub calls: Arc<RemoteCalls>,
    inflight: Arc<std::sync::atomic::AtomicUsize>,
}

/// How the ask tools reach the user: the table a parked call waits in, and the table a registered
/// dialog waits in.
///
/// Two tables and no sink: the question goes out to the coordinator through the
/// [`kubiq_proto::bus::Voice`] the listener already holds — the same route a notification takes —
/// so nothing extra is needed to *raise* an ask, only somewhere to hold it while it waits. `Arc`
/// for the reason [`KbReach`]'s is: the coordinator answers into the same tables the serving
/// thread parked in, and two copies would be two different waits.
///
/// [`crate::armed::Armed`] holds `ask_user_question`'s registration, which parks nothing and is
/// raised when the turn ends (`D175`). [`crate::ask::Asks`] held the retired parked mode's call
/// (`D210`) and is still reached by a handed-over row.
pub struct AskReach {
    pub asks: Arc<crate::ask::Asks>,
    pub armed: Arc<crate::armed::Armed>,
}
