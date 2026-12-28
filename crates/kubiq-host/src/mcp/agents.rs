//! The `kubiq-agents` server: how one agent sees the others, starts one, and talks to it.
//!
//! Each call asks the run loop for the rows of the caller's scope ([`AgentsAsk`]), as
//! [`super::workspaces`] does, and does the slow part on its own thread: the process table, git and
//! the reach. What an agent does now comes from its [`crate::digest`].
//!
//! # The reach
//!
//! The definition of the caller's run says which agents it sees
//! ([`kubiq_proto::messages::AgentReach`]): its family, its project, or each project that a window
//! holds. An agent outside it is answered as one that does not exist. The transcript is narrower
//! than the rest: only the agent itself, an agent that started it, and the widest reach read it. The
//! title of a tool call follows the same rule, because it can hold a whole command.
//!
//! # The acts
//!
//! `agent_start`, `agent_send`, `agent_report` and `agent_stop` go to the coordinator as an [`Act`]
//! (`coordinator/crew.rs`), which checks the limits and asks the user where that is due. No call
//! waits for the user or for another agent.
//!
//! # What is never answered
//!
//! The arguments and the environment of a process, because either can hold a secret. The run
//! directory, because the harness's login is in it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use kubiq_proto::bus::Voice;
use kubiq_proto::conversation::{PlanEntry, PlanStatus, StopReason, ToolKind, ToolStatus};
use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::{AgentReach, Message};
use kubiq_proto::work::{AgentId, AgentInspection, AgentProcess, ChildProcess, OpenTool, Status};
use serde_json::{Map, Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_AGENTS;
use super::registry::AgentFacts;
use crate::crew::MAX_MESSAGE;
use crate::digest::{Digest, Entry, Shared, Speaker};

/// The longest a call waits for the run loop.
const WAIT: Duration = Duration::from_secs(30);
/// The most child processes one answer lists.
const MAX_CHILDREN: usize = 40;
/// The transcript entries a call gets when it names no number.
const DEFAULT_ENTRIES: usize = 10;

/// One call, as the coordinator receives it.
pub enum AgentsAsk {
    Rows {
        /// The caller, when it is a conversation or a pane with an id of its own.
        caller: Option<AgentId>,
        /// The caller's project.
        project: ProjectId,
        /// Also every other project that a window holds.
        everywhere: bool,
        answer: flume::Sender<Listing>,
    },
    Act {
        caller: AgentId,
        act: Act,
        answer: flume::Sender<Result<Value, String>>,
    },
    /// A call in another open project ([`super::cross`]).
    Enter {
        caller: AgentId,
        named: super::cross::Named,
        answer: flume::Sender<Result<super::cross::Entry, String>>,
    },
    /// Every project of the catalogue ([`super::projects`]).
    Projects {
        answer: flume::Sender<Vec<super::projects::ProjectRow>>,
    },
}

pub struct Listing {
    pub rows: Vec<AgentRow>,
    /// The definitions that the caller may ask to start, each with its description.
    pub can_start: Vec<(String, Option<String>)>,
}

/// What a call asks the coordinator to do. The agents it names are in the caller's reach.
#[derive(Clone, Debug)]
pub enum Act {
    Send {
        to: AgentId,
        text: String,
    },
    Report {
        status: String,
        message: String,
    },
    Stop {
        agent: AgentId,
        unload: bool,
    },
    Start {
        definition: String,
        /// By name or id. `None` is where the caller works.
        project: Option<String>,
        prompt: String,
        title: Option<String>,
        background: bool,
        task: Option<TaskId>,
    },
    /// Propose to open a project from history.
    Open {
        project: ProjectId,
        reason: String,
    },
    /// Propose a new project.
    Create(super::projects::Proposal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Chat,
    /// A harness in a terminal pane. Its bytes are opaque, so it has no state and no transcript.
    Terminal,
}

/// What the host holds about one agent.
#[derive(Clone, Debug)]
pub struct AgentRow {
    pub id: String,
    pub kind: Kind,
    pub handle: String,
    pub title: Option<String>,
    pub summary: Option<String>,
    /// The project, also for an agent in a linked workspace.
    pub project: ProjectId,
    pub project_name: String,
    pub parent: Option<String>,
    pub task: Option<(TaskId, String, Status)>,
    pub mission: Option<TaskId>,
    pub definition: Option<String>,
    pub harness: String,
    pub account: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub mode: Option<String>,
    /// The servers and the skills that the start added to the definition's own.
    pub mcps: Vec<String>,
    pub skills: Vec<String>,
    pub policies: Vec<String>,
    pub cwd: String,
    pub workspace: Option<String>,
    /// The harness's own session id.
    pub session: Option<String>,
    /// A harness process runs.
    pub live: bool,
    pub busy: bool,
    pub needs_permission: bool,
    /// A question of this agent is on screen, inside its turn.
    pub asks: bool,
    /// A dialog of this agent is registered. It is on screen from the end of the turn.
    pub armed: bool,
    pub pid: Option<u32>,
    pub digest: Option<Shared>,
}

/// The server as a service: the rows come from the coordinator through `asks`, and `wake` tells the
/// run loop to look.
pub fn reach(asks: flume::Sender<AgentsAsk>, wake: Voice) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_AGENTS,
        call: Arc::new(move |tool, arguments, facts| {
            let listing = || {
                rows(facts, &asks, &wake).map(|it| (visible(facts, it.rows), it.can_start))
            };
            match tool {
                "agent_list" => {
                    let (rows, can_start) = listing()?;
                    list(arguments, facts, &rows, &can_start)
                }
                "agent_inspect" => inspect(arguments, facts, &listing()?.0),
                "agent_send" => {
                    let text = message(arguments, "message")?;
                    let to = named(arguments, facts, &listing()?.0)?;
                    act(facts, &asks, &wake, Act::Send { to, text })
                }
                "agent_stop" => {
                    let agent = named(arguments, facts, &listing()?.0)?;
                    let unload = arguments.get("unload").and_then(Value::as_bool) == Some(true);
                    act(facts, &asks, &wake, Act::Stop { agent, unload })
                }
                "agent_report" => {
                    let status = text(arguments, "status").unwrap_or("done");
                    if !matches!(status, "done" | "blocked" | "question" | "progress") {
                        return Err(format!(
                            "unknown status '{status}': use done, blocked, question or progress"
                        ));
                    }
                    let report = Act::Report {
                        status: status.to_string(),
                        message: message(arguments, "message")?,
                    };
                    act(facts, &asks, &wake, report)
                }
                "agent_start" => act(facts, &asks, &wake, start(arguments)?),
                _ => Err(format!("unknown tool '{tool}'")),
            }
        }),
    }
}

/// A text of an agent for an agent, inside the limit.
fn message(arguments: &Value, name: &str) -> Result<String, String> {
    let found = text(arguments, name).ok_or(format!("needs a non-empty '{name}' argument"))?;
    match found.chars().count() > MAX_MESSAGE {
        true => Err(format!(
            "'{name}' is longer than {MAX_MESSAGE} characters: write a file and name it"
        )),
        false => Ok(found.to_string()),
    }
}

/// The conversation that the `agent` argument names.
fn named(arguments: &Value, facts: &AgentFacts, rows: &[AgentRow]) -> Result<AgentId, String> {
    let name = text(arguments, "agent").ok_or("needs a non-empty 'agent' argument")?;
    let row = resolve(name, facts, rows)?;
    if row.kind == Kind::Terminal {
        return Err("that agent runs in a terminal pane: Kubiq cannot send to it".to_string());
    }
    row.id.parse().map_err(|_| "that agent has no id".to_string())
}

fn start(arguments: &Value) -> Result<Act, String> {
    let background = match text(arguments, "interaction").unwrap_or("background") {
        "background" => true,
        "interactive" => false,
        other => {
            return Err(format!(
                "unknown interaction '{other}': use background or interactive"
            ));
        }
    };
    let task = match text(arguments, "task") {
        Some(id) => Some(id.parse().map_err(|_| format!("'{id}' is not a task id"))?),
        None => None,
    };
    Ok(Act::Start {
        definition: text(arguments, "definition")
            .ok_or("needs a non-empty 'definition' argument: agent_list names them")?
            .to_string(),
        project: text(arguments, "project").map(str::to_string),
        prompt: message(arguments, "prompt")?,
        title: text(arguments, "title").map(|it| it.chars().take(80).collect()),
        background,
        task,
    })
}

/// Hand an act to the run loop and wait for what became of it. It never waits for the user.
pub(super) fn act(
    facts: &AgentFacts,
    asks: &flume::Sender<AgentsAsk>,
    wake: &Voice,
    act: Act,
) -> Result<Value, String> {
    let caller = facts
        .key
        .parse()
        .map_err(|_| "this run is not an agent of Kubiq".to_string())?;
    let (answer, answered) = flume::bounded(1);
    asks.send(AgentsAsk::Act {
        caller,
        act,
        answer,
    })
    .map_err(|_| "this host has no agents for agents to reach".to_string())?;
    wake.say(Message::Ping { nonce: 0 });
    answered
        .recv_timeout(WAIT)
        .map_err(|_| "the host did not answer in time. The action can still happen.".to_string())?
}

/// Ask the run loop for the rows of the caller's scope.
pub(super) fn rows(
    facts: &AgentFacts,
    asks: &flume::Sender<AgentsAsk>,
    wake: &Voice,
) -> Result<Listing, String> {
    let project = facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent is not in a project".to_string())?;
    let (answer, answered) = flume::bounded(1);
    asks.send(AgentsAsk::Rows {
        caller: facts.key.parse().ok(),
        project,
        everywhere: facts.reach == AgentReach::Kubiq,
        answer,
    })
    .map_err(|_| "this host has no agents for agents to reach".to_string())?;
    wake.say(Message::Ping { nonce: 0 });
    answered
        .recv_timeout(WAIT)
        .map_err(|_| "the host did not answer in time".to_string())
}

/// The agents that started `id`, from its parent up.
fn ancestors(id: &str, rows: &[AgentRow]) -> HashSet<String> {
    let parents: HashMap<&str, &str> = rows
        .iter()
        .filter_map(|row| Some((row.id.as_str(), row.parent.as_deref()?)))
        .collect();
    let mut found = HashSet::new();
    let mut at = id;
    while let Some(parent) = parents.get(at) {
        if !found.insert(parent.to_string()) {
            break;
        }
        at = parent;
    }
    found
}

/// The rows inside the caller's reach.
fn visible(facts: &AgentFacts, rows: Vec<AgentRow>) -> Vec<AgentRow> {
    let family = |row: &AgentRow| {
        row.id == facts.key
            || ancestors(&facts.key, &rows).contains(&row.id)
            || ancestors(&row.id, &rows).contains(&facts.key)
    };
    let keep: Vec<bool> = rows
        .iter()
        .map(|row| match facts.reach {
            AgentReach::Family => family(row),
            AgentReach::Project => row.project.to_string() == facts.project.id,
            AgentReach::Kubiq => true,
        })
        .collect();
    rows.into_iter()
        .zip(keep)
        .filter_map(|(row, keep)| keep.then_some(row))
        .collect()
}

/// Whether the caller reads what this agent said and the titles of its tool calls.
fn reads_transcript(facts: &AgentFacts, row: &AgentRow, rows: &[AgentRow]) -> bool {
    facts.reach == AgentReach::Kubiq
        || row.id == facts.key
        || ancestors(&row.id, rows).contains(&facts.key)
}

pub(super) fn state(row: &AgentRow, digest: Option<&Digest>) -> &'static str {
    if row.kind == Kind::Terminal {
        return "terminal";
    }
    let turn = digest.is_some_and(|it| it.turn_since.is_some());
    let works = row.live && (row.busy || turn || digest.is_some_and(|it| !it.open.is_empty()));
    if row.needs_permission || row.asks || (row.armed && !works) {
        return "needs_you";
    }
    match (row.live, digest) {
        (true, digest) if digest.is_none_or(|it| it.started_at.is_none()) => match works {
            true => "starting",
            false => "idle",
        },
        (true, _) if works => "working",
        (_, Some(digest)) if digest.last_stop == Some(StopReason::Failed) => "failed",
        (true, _) => "idle",
        (false, Some(digest)) if digest.started_at.is_some() => "unloaded",
        // Not run since Kubiq started, and it has a session to go back to.
        (false, _) if row.session.is_some() => "unloaded",
        (false, _) => "not_started",
    }
}

/// The name another call takes for this agent.
fn address(row: &AgentRow, facts: &AgentFacts) -> String {
    match row.project.to_string() == facts.project.id {
        true => row.handle.clone(),
        false => format!("{}/{}", row.project_name, row.handle),
    }
}

/// An object without its nulls and its empty lists: a value that nobody reported is absent.
fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter(|(_, value)| match value {
                Value::Null => false,
                Value::Array(list) => !list.is_empty(),
                Value::Object(fields) => !fields.is_empty(),
                _ => true,
            })
            .map(|(key, value)| (key.to_string(), value))
            .collect::<Map<_, _>>(),
    )
}

fn seconds_since(at: i64) -> i64 {
    (crate::coordinator::now_ms() - at).max(0) / 1000
}

pub(super) fn text<'a>(arguments: &'a Value, name: &str) -> Option<&'a str> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|it| !it.is_empty())
}

fn task_of(row: &AgentRow) -> Value {
    match &row.task {
        Some((id, title, status)) => {
            json!({"id": id.to_string(), "title": title, "status": status.label()})
        }
        None => Value::Null,
    }
}

fn list(
    arguments: &Value,
    facts: &AgentFacts,
    rows: &[AgentRow],
    can_start: &[(String, Option<String>)],
) -> Result<Value, String> {
    let project = text(arguments, "project");
    let wanted = text(arguments, "state");
    let agents: Vec<Value> = rows
        .iter()
        .filter(|row| {
            project.is_none_or(|it| row.project_name == it || row.project.to_string() == it)
        })
        .filter_map(|row| {
            let digest = row.digest.as_ref().map(Shared::snapshot);
            let state = state(row, digest.as_ref());
            if wanted.is_some_and(|wanted| wanted != state) {
                return None;
            }
            let parent = row.parent.as_ref().map(|id| {
                rows.iter()
                    .find(|row| row.id == *id)
                    .map(|row| address(row, facts))
                    .unwrap_or_else(|| id.clone())
            });
            Some(object([
                ("agent", json!(address(row, facts))),
                (
                    "you",
                    if row.id == facts.key {
                        json!(true)
                    } else {
                        Value::Null
                    },
                ),
                ("id", json!(row.id)),
                ("title", json!(row.title)),
                ("project", json!(row.project_name)),
                ("harness", json!(row.harness)),
                ("definition", json!(row.definition)),
                ("state", json!(state)),
                ("parent", json!(parent)),
                ("task", task_of(row)),
                (
                    "turn_seconds",
                    json!(
                        digest
                            .as_ref()
                            .and_then(|it| it.turn_since)
                            .map(seconds_since)
                    ),
                ),
            ]))
        })
        .collect();
    let can_start: Vec<Value> = can_start
        .iter()
        .map(|(id, description)| {
            object([
                ("definition", json!(id)),
                ("description", json!(description)),
            ])
        })
        .collect();
    Ok(json!({
        "reach": facts.reach.as_str(),
        "agents": agents,
        "can_start": can_start,
    }))
}

/// The one agent `name` says: an id, a handle in the caller's project, `<project>/<handle>`, or a
/// handle that one agent alone has.
fn resolve<'a>(
    name: &str,
    facts: &AgentFacts,
    rows: &'a [AgentRow],
) -> Result<&'a AgentRow, String> {
    let exact = |row: &&AgentRow| row.id == name || address(row, facts) == name;
    if let Some(row) = rows.iter().find(exact) {
        return Ok(row);
    }
    let same: Vec<&AgentRow> = rows
        .iter()
        .filter(|row| row.handle == name || format!("{}/{}", row.project_name, row.handle) == name)
        .collect();
    match same.as_slice() {
        [row] => Ok(row),
        [] => Err(format!(
            "no agent '{name}' in your reach ({}). Call agent_list.",
            facts.reach.as_str()
        )),
        several => Err(format!(
            "'{name}' names {} agents. Use the id of one: {}",
            several.len(),
            several
                .iter()
                .map(|row| format!("{} ({})", row.id, row.project_name))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn inspect(arguments: &Value, facts: &AgentFacts, rows: &[AgentRow]) -> Result<Value, String> {
    let name = text(arguments, "agent").ok_or("needs a non-empty 'agent' argument")?;
    let row = resolve(name, facts, rows)?;
    let sections: Vec<&str> = match arguments.get("sections").and_then(Value::as_array) {
        Some(named) if !named.is_empty() => named.iter().filter_map(Value::as_str).collect(),
        _ => vec!["runtime", "context", "tasks"],
    };
    let digest = row
        .digest
        .as_ref()
        .map(Shared::snapshot)
        .unwrap_or_default();
    let known = row.digest.is_some().then_some(&digest);
    let reads = reads_transcript(facts, row, rows);

    let mut answer = Map::new();
    answer.insert(
        "agent".to_string(),
        object([
            ("name", json!(address(row, facts))),
            ("id", json!(row.id)),
            ("title", json!(row.title)),
            ("summary", json!(row.summary)),
            ("project", json!(row.project_name)),
        ]),
    );
    for section in sections {
        let value = match section {
            "runtime" => runtime(row, known, &digest, reads),
            "context" => context(row, facts, &digest, rows),
            "tasks" => tasks(row, &digest),
            "transcript" if row.kind == Kind::Terminal => {
                return Err("an agent in a terminal pane has no transcript".to_string());
            }
            "transcript" if !reads => {
                return Err(
                    "you may read the transcript only of an agent that you started".to_string(),
                );
            }
            "transcript" => {
                let last = arguments
                    .get("entries")
                    .and_then(Value::as_u64)
                    .map_or(DEFAULT_ENTRIES, |it| it.max(1) as usize);
                transcript(&digest, last)
            }
            other => {
                return Err(format!(
                    "unknown section '{other}': use runtime, context, tasks or transcript"
                ));
            }
        };
        answer.insert(section.to_string(), value);
    }
    Ok(Value::Object(answer))
}

fn runtime(row: &AgentRow, known: Option<&Digest>, digest: &Digest, reads: bool) -> Value {
    let open: Vec<Value> = digest
        .open
        .iter()
        .map(|tool| {
            object([
                ("kind", json!(tool.kind.label())),
                ("title", json!(reads.then_some(&tool.title))),
                ("seconds", json!(seconds_since(tool.since))),
                (
                    "by_subagent",
                    if tool.by_subagent {
                        json!(true)
                    } else {
                        Value::Null
                    },
                ),
            ])
        })
        .collect();
    let subagents = digest
        .open
        .iter()
        .filter(|tool| tool.kind == ToolKind::Delegate)
        .count();
    let spend = digest.spend.map(|spend| {
        object([
            ("input", json!(spend.input)),
            ("output", json!(spend.output)),
            ("thinking", json!(spend.thinking)),
            ("cache_read", json!(spend.cache_read)),
            ("cache_creation", json!(spend.cache_creation)),
            ("total", json!(spend.total())),
        ])
    });
    object([
        ("state", json!(state(row, known))),
        ("turn_seconds", json!(digest.turn_since.map(seconds_since))),
        (
            "last_event_seconds",
            json!(digest.last_event.map(seconds_since)),
        ),
        ("open_tools", json!(open)),
        (
            "open_subagents",
            json!((subagents > 0).then_some(subagents)),
        ),
        ("last_stop", json!(digest.last_stop.map(stop_word))),
        ("last_error", json!(digest.last_error)),
        (
            "process",
            row.pid
                .and_then(process)
                .and_then(|it| serde_json::to_value(it).ok())
                .unwrap_or_default(),
        ),
        (
            "launch",
            object([
                ("harness", json!(row.harness)),
                ("account", json!(row.account)),
                ("definition", json!(row.definition)),
                ("model", json!(digest.model.as_ref().or(row.model.as_ref()))),
                ("thinking", json!(row.thinking)),
                ("mode", json!(digest.mode.as_ref().or(row.mode.as_ref()))),
                ("added_mcp_servers", json!(row.mcps)),
                ("added_skills", json!(row.skills)),
                ("policies", json!(row.policies)),
                ("harness_tools", json!(digest.tools)),
                ("harness_session", json!(row.session)),
            ]),
        ),
        (
            "spend",
            object([
                ("tokens", spend.unwrap_or_default()),
                ("cost_usd", json!(digest.cost_usd)),
                (
                    "rate_limit",
                    digest
                        .rate
                        .as_ref()
                        .and_then(|rate| serde_json::to_value(rate).ok())
                        .unwrap_or_default(),
                ),
            ]),
        ),
    ])
}

fn stop_word(stop: StopReason) -> &'static str {
    match stop {
        StopReason::EndTurn => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::MaxTurnRequests => "max_turn_requests",
        StopReason::Refusal => "refusal",
        StopReason::Cancelled => "cancelled",
        StopReason::Failed => "failed",
    }
}

/// The working tree that the agent runs in.
fn checkout(row: &AgentRow) -> Option<std::path::PathBuf> {
    let repo = git2::Repository::discover(&row.cwd).ok()?;
    repo.workdir().map(std::path::Path::to_path_buf)
}

/// What the Info panel of the interface shows, from the facts that `agent_inspect` reads.
pub fn inspection(row: &AgentRow) -> AgentInspection {
    let known = row.digest.as_ref().map(Shared::snapshot);
    let state = state(row, known.as_ref()).to_string();
    let digest = known.unwrap_or_default();
    let since = |at: i64| seconds_since(at) as u64;
    let checkout = checkout(row);
    let done = |entry: &&PlanEntry| entry.status == PlanStatus::Completed;
    AgentInspection {
        state,
        turn_seconds: digest.turn_since.map(since),
        last_event_seconds: digest.last_event.map(since),
        open_tools: digest
            .open
            .iter()
            .map(|tool| OpenTool {
                title: tool.title.clone(),
                seconds: since(tool.since),
                by_subagent: tool.by_subagent,
            })
            .collect(),
        last_error: digest.last_error.clone(),
        compactions: digest.compactions,
        cost_usd: digest.cost_usd,
        process: row.pid.and_then(process),
        folder: (!row.cwd.is_empty()).then(|| row.cwd.clone()),
        branch: checkout
            .as_deref()
            .and_then(crate::git::worktree::head_branch),
        uncommitted_files: checkout
            .as_deref()
            .and_then(crate::git::worktree::changes)
            .map(|it| it as u64),
        task: row.task.as_ref().map(|(_, title, _)| title.clone()),
        todo: (!digest.plan.is_empty()).then(|| {
            (
                digest.plan.iter().filter(done).count() as u32,
                digest.plan.len() as u32,
            )
        }),
    }
}

fn context(row: &AgentRow, facts: &AgentFacts, digest: &Digest, rows: &[AgentRow]) -> Value {
    let window = digest.context.map(|(used, size)| {
        let known = size > 0;
        object([
            ("used_tokens", json!(used)),
            ("window_tokens", json!(known.then_some(size))),
            (
                "percent",
                json!(known.then(|| (used as f64 / size as f64 * 100.0).round())),
            ),
        ])
    });
    let name_of = |id: &str| {
        rows.iter()
            .find(|row| row.id == id)
            .map(|row| address(row, facts))
            .unwrap_or_else(|| id.to_string())
    };
    let children: Vec<String> = rows
        .iter()
        .filter(|child| child.parent.as_deref() == Some(row.id.as_str()))
        .map(|child| address(child, facts))
        .collect();
    let checkout = checkout(row);
    object([
        ("context_window", window.unwrap_or_default()),
        (
            "compactions",
            json!((digest.compactions > 0).then_some(digest.compactions)),
        ),
        ("folder", json!((!row.cwd.is_empty()).then_some(&row.cwd))),
        (
            "workspace",
            json!(row.workspace.as_ref().filter(|it| !it.is_empty())),
        ),
        (
            "branch",
            json!(
                checkout
                    .as_deref()
                    .and_then(crate::git::worktree::head_branch)
            ),
        ),
        (
            "uncommitted_files",
            json!(checkout.as_deref().and_then(crate::git::worktree::changes)),
        ),
        ("parent", json!(row.parent.as_deref().map(name_of))),
        ("children", json!(children)),
    ])
}

fn tasks(row: &AgentRow, digest: &Digest) -> Value {
    let todo: Vec<Value> = digest
        .plan
        .iter()
        .map(|entry| {
            let status = match entry.status {
                PlanStatus::Pending => "pending",
                PlanStatus::InProgress => "in_progress",
                PlanStatus::Completed => "completed",
            };
            json!({"content": entry.content, "status": status})
        })
        .collect();
    json!({
        "task": task_of(row),
        "mission": row.mission.map(|id| id.to_string()),
        "todo": todo,
    })
}

fn transcript(digest: &Digest, last: usize) -> Value {
    let skip = digest.entries.len().saturating_sub(last);
    let entries: Vec<Value> = digest
        .entries
        .iter()
        .skip(skip)
        .map(|entry| match entry {
            Entry::Said {
                by, at, text, cut, ..
            } => object([
                (
                    match by {
                        Speaker::User => "user",
                        Speaker::Agent => "agent",
                    },
                    json!(text),
                ),
                ("cut", if *cut { json!(true) } else { Value::Null }),
                ("seconds_ago", json!(at.map(seconds_since))),
            ]),
            Entry::Tool {
                title,
                kind,
                status,
                ..
            } => json!({
                "tool": title,
                "kind": kind.label(),
                "status": match status {
                    ToolStatus::Pending => "pending",
                    ToolStatus::InProgress => "in_progress",
                    ToolStatus::Completed => "completed",
                    ToolStatus::Failed => "failed",
                },
            }),
            Entry::Compacted => json!({"compacted": true}),
        })
        .collect();
    json!({"earlier_entries": skip, "entries": entries})
}

/// The process tree below `root`, read now. Names only: an argument list or an environment can hold
/// a secret. `None` for a process that is gone.
fn process(root: u32) -> Option<AgentProcess> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let kind = ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .without_tasks();
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let root = Pid::from_u32(root);
    system.process(root)?;
    let mut tree = vec![root];
    let mut at = 0;
    while at < tree.len() {
        let parent = tree[at];
        for (pid, process) in system.processes() {
            if process.parent() == Some(parent) && !tree.contains(pid) {
                tree.push(*pid);
            }
        }
        at += 1;
    }
    // A CPU reading is the difference between two samples.
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&tree), true, kind);
    let cpu = |value: f32| (f64::from(value) * 10.0).round() / 10.0;
    let own = system.process(root)?;
    let found: Vec<_> = tree.iter().filter_map(|pid| system.process(*pid)).collect();
    let children = found
        .iter()
        .skip(1)
        .take(MAX_CHILDREN)
        .map(|child| ChildProcess {
            pid: child.pid().as_u32(),
            name: child.name().to_string_lossy().into_owned(),
            cpu_percent: cpu(child.cpu_usage()),
            memory_bytes: child.memory(),
        })
        .collect();
    Some(AgentProcess {
        pid: root.as_u32(),
        name: own.name().to_string_lossy().into_owned(),
        uptime_seconds: own.run_time(),
        cpu_percent: cpu(found.iter().map(|it| it.cpu_usage()).sum()),
        memory_bytes: found.iter().map(|it| it.memory()).sum(),
        child_count: found.len().saturating_sub(1),
        children,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::registry::ProjectFacts;
    use kubiq_proto::conversation::{ConvContent, ConvUpdate, ToolCallRecord};

    fn row(project: ProjectId, name: &str, handle: &str, parent: Option<&str>) -> AgentRow {
        AgentRow {
            id: format!("{name}:{handle}"),
            kind: Kind::Chat,
            handle: handle.to_string(),
            title: None,
            summary: None,
            project,
            project_name: name.to_string(),
            parent: parent.map(str::to_string),
            task: None,
            mission: None,
            definition: None,
            harness: "Claude Code".to_string(),
            account: None,
            model: None,
            thinking: None,
            mode: None,
            mcps: Vec::new(),
            skills: Vec::new(),
            policies: Vec::new(),
            cwd: String::new(),
            workspace: None,
            session: None,
            live: false,
            busy: false,
            needs_permission: false,
            asks: false,
            armed: false,
            pid: None,
            digest: None,
        }
    }

    fn caller(project: ProjectId, key: &str, reach: AgentReach) -> AgentFacts {
        AgentFacts {
            key: key.to_string(),
            project: ProjectFacts {
                id: project.to_string(),
                ..Default::default()
            },
            reach,
            ..Default::default()
        }
    }

    /// `web` holds a parent, its child, a grandchild and a stranger. `api` holds one agent.
    fn world() -> (ProjectId, Vec<AgentRow>) {
        let (web, api) = (ProjectId::generate(), ProjectId::generate());
        let rows = vec![
            row(web, "web", "boss", None),
            row(web, "web", "child", Some("web:boss")),
            row(web, "web", "grandchild", Some("web:child")),
            row(web, "web", "stranger", None),
            row(api, "api", "boss", None),
        ];
        (web, rows)
    }

    fn handles(rows: &[AgentRow]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    #[test]
    fn a_reach_covers_the_family_the_project_or_everything() {
        let (web, rows) = world();
        let sees = |key, reach| {
            let rows = visible(&caller(web, key, reach), rows.clone());
            handles(&rows)
                .iter()
                .map(|it| it.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sees("web:child", AgentReach::Family),
            ["web:boss", "web:child", "web:grandchild"]
        );
        assert_eq!(sees("web:stranger", AgentReach::Family), ["web:stranger"]);
        assert_eq!(sees("web:stranger", AgentReach::Project).len(), 4);
        assert_eq!(sees("web:stranger", AgentReach::Kubiq).len(), 5);
    }

    #[test]
    fn an_agent_out_of_reach_reads_as_one_that_does_not_exist() {
        let (web, rows) = world();
        let facts = caller(web, "web:stranger", AgentReach::Project);
        let rows = visible(&facts, rows);
        let refused = inspect(&json!({"agent": "api/boss"}), &facts, &rows).unwrap_err();
        let nobody = inspect(&json!({"agent": "api/nobody"}), &facts, &rows).unwrap_err();
        assert_eq!(refused.replace("boss", "nobody"), nobody);
    }

    #[test]
    fn a_handle_is_the_callers_project_first() {
        let (web, rows) = world();
        let facts = caller(web, "web:stranger", AgentReach::Kubiq);
        assert_eq!(resolve("boss", &facts, &rows).unwrap().id, "web:boss");
        assert_eq!(resolve("web/boss", &facts, &rows).unwrap().id, "web:boss");
        assert_eq!(resolve("api/boss", &facts, &rows).unwrap().id, "api:boss");
        let outside = caller(ProjectId::generate(), "x", AgentReach::Kubiq);
        assert!(
            resolve("boss", &outside, &rows)
                .unwrap_err()
                .contains("2 agents")
        );
    }

    #[test]
    fn only_an_agent_that_started_it_or_the_widest_reach_reads_a_transcript() {
        let (web, mut rows) = world();
        let digest = Shared::default();
        digest.lock().see(&ConvUpdate::AgentChunk {
            content: ConvContent::Text("found it".to_string()),
            message_id: None,
            subagent: None,
            at: None,
        });
        digest.lock().see(&ConvUpdate::ToolCall(ToolCallRecord {
            id: "t".to_string(),
            title: "curl -H secret".to_string(),
            kind: ToolKind::Execute,
            status: ToolStatus::InProgress,
            content: Vec::new(),
            locations: Vec::new(),
            subagent: None,
        }));
        rows[2].digest = Some(digest);
        rows[2].live = true;
        let ask = |key, reach, sections: &[&str]| {
            let facts = caller(web, key, reach);
            let rows = visible(&facts, rows.clone());
            inspect(
                &json!({"agent": "grandchild", "sections": sections}),
                &facts,
                &rows,
            )
            .map(|it| it.to_string())
        };
        for (key, reach) in [
            ("web:boss", AgentReach::Family),
            ("web:stranger", AgentReach::Kubiq),
        ] {
            let read = ask(key, reach, &["transcript", "runtime"]).unwrap();
            assert!(read.contains("found it") && read.contains("curl"), "{read}");
        }
        assert!(ask("web:stranger", AgentReach::Project, &["transcript"]).is_err());
        let runtime = ask("web:stranger", AgentReach::Project, &["runtime"]).unwrap();
        assert!(
            !runtime.contains("curl"),
            "a title can hold a command: {runtime}"
        );
        assert!(runtime.contains("open_tools"), "{runtime}");
    }

    #[test]
    fn the_state_says_what_the_agent_does() {
        let mut agent = row(ProjectId::generate(), "web", "a", None);
        assert_eq!(state(&agent, None), "not_started");
        let mut digest = Digest::default();
        agent.live = true;
        digest.prompted();
        assert_eq!(state(&agent, Some(&digest)), "starting");
        digest.started_at = Some(1);
        assert_eq!(state(&agent, Some(&digest)), "working");
        agent.armed = true;
        assert_eq!(state(&agent, Some(&digest)), "working", "not on screen yet");
        agent.needs_permission = true;
        assert_eq!(state(&agent, Some(&digest)), "needs_you");
        agent.needs_permission = false;
        digest.stopped(None);
        assert_eq!(state(&agent, Some(&digest)), "needs_you");
        agent.armed = false;
        assert_eq!(state(&agent, Some(&digest)), "idle");
        agent.live = false;
        assert_eq!(state(&agent, Some(&digest)), "unloaded");
        digest.stopped(Some("no login".to_string()));
        assert_eq!(state(&agent, Some(&digest)), "failed");
        agent.kind = Kind::Terminal;
        assert_eq!(state(&agent, None), "terminal");
    }

    #[test]
    fn what_nobody_reported_is_absent() {
        let agent = row(ProjectId::generate(), "web", "a", None);
        let read = runtime(&agent, None, &Digest::default(), true);
        assert!(
            read.get("spend").is_none() && read.get("process").is_none(),
            "{read}"
        );
    }

    /// The answer names a child process and never its arguments.
    #[cfg(unix)]
    #[test]
    fn a_process_answers_its_tree_without_the_arguments() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 20; : a-secret-argument"])
            .spawn()
            .unwrap();
        let mut read = Value::Null;
        for _ in 0..20 {
            read = serde_json::to_value(process(child.id()).unwrap()).unwrap();
            if read["child_count"] == json!(1) {
                break;
            }
        }
        // The shell's own child first, so that it does not outlive the test.
        if let Some(pid) = read["children"][0]["pid"].as_u64() {
            let _ = std::process::Command::new("kill")
                .arg(pid.to_string())
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(read["children"][0]["name"], "sleep", "{read}");
        assert!(read["memory_bytes"].as_u64().unwrap() > 0, "{read}");
        assert!(!read.to_string().contains("secret"), "{read}");
    }
}
