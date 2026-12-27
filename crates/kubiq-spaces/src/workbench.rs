//! What a space may see and change of Kubiq itself: projects, tasks and agents.
//!
//! The types here are the types of the space API, and not the ones of Kubiq. The application gives a
//! [`Workbench`], and a test gives a [`Fake`]. **This file makes every decision**: which permission a
//! call needs, which project it may name, how much text comes back and how often. An implementation
//! of the trait only answers. An event is a list that the host reads through the same checks as a
//! call, so it can say nothing that a call would refuse.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::grants::{AGENTS_CHAT, AGENTS_HEADLESS, agents_key, projects_key, tasks_key, tools_key};
use crate::manifest::{Access, AgentAccess, Kubiq, Scope, hidden};
use crate::picks::Kind;
use crate::powers::{CallError, Code, Env};
use crate::runtime::cut;

/// Two events of one list are this far apart, at least.
pub const EVENT_GAP: Duration = Duration::from_millis(100);
/// How often the host looks at a list that somebody listens to, when nothing says that it changed.
/// Kubiq does not tell one client what another one changed, so without this a change of the user
/// would stay unseen.
pub const LOOK_EVERY: Duration = Duration::from_secs(1);
/// An answer serves every call that comes in this time after it.
const FRESH: Duration = Duration::from_millis(100);
/// Two questions of one space to Kubiq are this far apart, at least.
const ASK_GAP: Duration = Duration::from_millis(50);
/// The lists that one space may listen to at one time.
pub const WATCH_CAP: usize = 16;
/// The changes that a space may make at once, and each second after that.
pub const CHANGE_BURST: f64 = 20.;
pub const CHANGES_PER_SECOND: f64 = 2.;

pub const PROJECTS_CAP: usize = 1_000;
pub const TASKS_CAP: usize = 2_000;
pub const AGENTS_CAP: usize = 500;
/// The projects whose agents one dialog lists.
const PICK_PROJECTS: usize = 40;
/// The longest text of a record that comes from Kubiq, in bytes.
const TEXT_CAP: usize = 1_000;
/// The labels of one task, and the tasks that one task waits for.
const LIST_CAP: usize = 64;
/// The longest title and the longest comment that a space may write, in characters.
pub const TITLE_CHARS: usize = 300;
pub const COMMENT_CHARS: usize = 4_000;

const NONE_BEHIND: &str = "kubiq: This host has no Kubiq behind it.";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// Kubiq can read the folder of the project.
    pub healthy: bool,
    pub open_panes: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Backlog,
    Ready,
    Blocked,
    InProgress,
    InReview,
    Done,
    Abandoned,
}

impl Status {
    /// For a person.
    fn words(self) -> &'static str {
        match self {
            Status::Backlog => "Backlog",
            Status::Ready => "Ready",
            Status::Blocked => "Blocked",
            Status::InProgress => "In progress",
            Status::InReview => "In review",
            Status::Done => "Done",
            Status::Abandoned => "Abandoned",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    Low,
    Normal,
    High,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub priority: Priority,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub parent: Option<String>,
    /// The tasks that must be finished first and are not.
    #[serde(default)]
    pub waits_on: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Activity {
    Thinking,
    Writing,
    Tools,
    NeedsYou,
    Ended,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    pub activity: Activity,
    pub harness: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub context_percent: u8,
}

/// The tasks and the agents of one project.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Work {
    pub tasks: Vec<Task>,
    pub agents: Vec<Agent>,
}

/// One change of a task.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Create {
        title: String,
    },
    Move {
        task: String,
        status: Status,
    },
    SetTitle {
        task: String,
        title: String,
    },
    /// `by` is the name of the space. Kubiq shows it as the author.
    Comment {
        task: String,
        by: String,
        text: String,
    },
}

/// Kubiq, as the host half of the spaces sees it. A call may wait, because each one runs on a thread
/// of its own.
pub trait Workbench: Send + Sync {
    /// The project that the window of the spaces shows now.
    fn current(&self) -> Option<String>;
    fn projects(&self) -> Result<Vec<Project>, String>;
    fn work(&self, project: &str) -> Result<Work, String>;
    /// Make one change, and answer with the task as it is after it. The host has checked that the
    /// task is one of the project.
    fn change(&self, project: &str, change: &Change) -> Result<Task, String>;
    /// Call `wake.try_send(())` when something may have changed. A receiver that is gone ends it.
    fn wake(&self, wake: flume::Sender<()>);
}

/// The senders of [`Workbench::wake`], for an implementation.
#[derive(Default)]
pub struct Wakes(Mutex<Vec<flume::Sender<()>>>);

impl Wakes {
    pub fn add(&self, wake: flume::Sender<()>) {
        self.0.lock().unwrap().push(wake);
    }
    pub fn all(&self) {
        let gone = |r| matches!(r, Err(flume::TrySendError::Disconnected(())));
        self.0.lock().unwrap().retain(|w| !gone(w.try_send(())));
    }
}

type Kept<T> = Option<(Instant, Result<Arc<T>, String>)>;

/// What one runtime knows of the workbench, and how fast it may ask.
#[derive(Default)]
pub struct Desk {
    bench: Option<Arc<dyn Workbench>>,
    asked: Mutex<Asked>,
    /// The changes that the space may still make, and when that was counted.
    budget: Mutex<Option<(f64, Instant)>>,
}

#[derive(Default)]
struct Asked {
    at: Option<Instant>,
    projects: Kept<Vec<Project>>,
    work: BTreeMap<String, Kept<Work>>,
}

impl fmt::Debug for Desk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Desk({})", self.bench.is_some())
    }
}

impl Desk {
    pub fn new(bench: Option<Arc<dyn Workbench>>) -> Desk {
        Desk {
            bench,
            ..Desk::default()
        }
    }

    fn bench(&self) -> Result<&Arc<dyn Workbench>, CallError> {
        self.bench
            .as_ref()
            .ok_or_else(|| CallError::fail(NONE_BEHIND))
    }

    /// One question at a time, and not faster than `ASK_GAP`. The calls that wait take the answer of
    /// the one before, so a space that asks in a loop cannot hold Kubiq.
    pub(crate) fn projects(&self) -> Result<Arc<Vec<Project>>, CallError> {
        let bench = self.bench()?;
        let mut asked = self.asked.lock().unwrap();
        if let Some(kept) = fresh(&asked.projects) {
            return kept;
        }
        pause(&mut asked.at);
        let found = bench.projects().map(|mut all| {
            all.truncate(PROJECTS_CAP);
            all.iter_mut().for_each(|p| trim(&mut p.name));
            Arc::new(all)
        });
        asked.projects = Some((Instant::now(), found.clone()));
        found.map_err(failed)
    }

    fn work(&self, project: &str) -> Result<Arc<Work>, CallError> {
        let bench = self.bench()?;
        let mut asked = self.asked.lock().unwrap();
        if let Some(kept) = asked.work.get(project).and_then(fresh) {
            return kept;
        }
        pause(&mut asked.at);
        let found = bench.work(project).map(|work| Arc::new(sized(work)));
        asked.work.retain(|_, kept| fresh(kept).is_some());
        asked
            .work
            .insert(project.into(), Some((Instant::now(), found.clone())));
        found.map_err(failed)
    }

    fn change(&self, project: &str, change: &Change) -> Result<Task, CallError> {
        let bench = self.bench()?;
        {
            let mut budget = self.budget.lock().unwrap();
            let now = Instant::now();
            let (left, at) = budget.unwrap_or((CHANGE_BURST, now));
            let passed = now.duration_since(at).as_secs_f64();
            let left = (left + passed * CHANGES_PER_SECOND).min(CHANGE_BURST);
            *budget = Some((left, now));
            if left < 1. {
                return Err(CallError::fail(format!(
                    "tasks: this space made {CHANGE_BURST} changes in a short time. It may make {CHANGES_PER_SECOND} more each second."
                )));
            }
            *budget = Some((left - 1., now));
        }
        // One change at a time, and no question while it runs. The next question sees it.
        let mut asked = self.asked.lock().unwrap();
        let done = bench.change(project, change);
        asked.work.remove(project);
        let mut task = done.map_err(failed)?;
        size_task(&mut task);
        Ok(task)
    }
}

fn failed(why: String) -> CallError {
    CallError::fail(format!("kubiq: {}", cut(&why, TEXT_CAP)))
}

fn fresh<T>(kept: &Kept<T>) -> Option<Result<Arc<T>, CallError>> {
    let (at, found) = kept.as_ref()?;
    (at.elapsed() < FRESH).then(|| found.clone().map_err(failed))
}

fn pause(at: &mut Option<Instant>) {
    if let Some(at) = at {
        std::thread::sleep(ASK_GAP.saturating_sub(at.elapsed()));
    }
    *at = Some(Instant::now());
}

fn trim(text: &mut String) {
    if text.len() > TEXT_CAP {
        *text = cut(text, TEXT_CAP);
    }
}

fn size_task(task: &mut Task) {
    trim(&mut task.title);
    task.labels.truncate(LIST_CAP);
    task.labels.iter_mut().for_each(trim);
    task.waits_on.truncate(LIST_CAP);
}

fn sized(mut work: Work) -> Work {
    work.tasks.truncate(TASKS_CAP);
    work.tasks.iter_mut().for_each(size_task);
    work.agents.truncate(AGENTS_CAP);
    for agent in &mut work.agents {
        trim(&mut agent.name);
        trim(&mut agent.harness);
        trim(&mut agent.model);
        trim(&mut agent.branch);
        agent.title.iter_mut().for_each(trim);
    }
    work
}

// ── the checks ──────────────────────────────────────────────────────────────────────────────────

/// A list that a space can read and listen to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum List {
    Projects,
    Tasks,
    Agents,
}

impl List {
    fn named(name: &str) -> Option<List> {
        Some(match name {
            "projects" => List::Projects,
            "tasks" => List::Tasks,
            "agents" => List::Agents,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            List::Projects => "projects",
            List::Tasks => "tasks",
            List::Agents => "agents",
        }
    }
}

/// Did the user allow this row? `what` says what the space wanted, `line` what to write for it.
fn granted(env: &Env, key: Option<&str>, what: &str, line: &str) -> Result<(), CallError> {
    match key {
        Some(key) if env.grants.allowed(key) => Ok(()),
        Some(_) => Err(CallError::denied(
            "kubiq",
            format!("kubiq: the user does not let this space {what}."),
        )),
        None => Err(CallError::not_granted(
            "kubiq",
            format!(
                "kubiq: this space may not {what}. Add `{line}` to `[permissions.kubiq]` in space.toml."
            ),
        )),
    }
}

/// The scope of the space, after the check of the list.
fn may_read(env: &Env, list: List) -> Result<Scope, CallError> {
    let asks = env.manifest.permissions.kubiq.clone().unwrap_or_default();
    let Kubiq {
        projects,
        tasks,
        agents,
    } = asks;
    let (what, line) = ("see your projects", "projects = \"current\"");
    granted(env, projects.map(projects_key), what, line)?;
    match list {
        List::Projects => {}
        List::Tasks => {
            let (what, line) = ("see your tasks", "tasks = \"read\"");
            granted(env, tasks.map(tasks_key), what, line)?;
        }
        List::Agents => {
            let (what, line) = ("see your agents", "agents = \"read\"");
            granted(env, agents.map(agents_key), what, line)?;
        }
    }
    Ok(projects.unwrap_or(Scope::Current))
}

fn may_write(env: &Env) -> Result<Scope, CallError> {
    let scope = may_read(env, List::Tasks)?;
    let access = env
        .manifest
        .permissions
        .kubiq
        .as_ref()
        .and_then(|k| k.tasks);
    let key = access.filter(|a| *a == Access::Write).map(tasks_key);
    granted(env, key, "change your tasks", "tasks = \"write\"")?;
    Ok(scope)
}

/// The projects that the user selected for a space that sees only the current one.
fn picked(env: &Env, scope: Scope) -> Vec<String> {
    let row = projects_key(scope);
    env.live.picks.ids(&env.grants, Kind::Project, row)
}

/// What a selected project gives, for the dialog, and the consent row behind it.
pub(crate) fn may_pick_project(env: &Env) -> Result<(String, &'static str), CallError> {
    let scope = may_read(env, List::Projects)?;
    let asks = env.manifest.permissions.kubiq.as_ref();
    let tasks = asks.and_then(|k| k.tasks);
    let tasks = tasks.filter(|t| env.grants.allowed(tasks_key(*t)));
    let mut gives = vec!["see its name"];
    match tasks {
        Some(Access::Read) => gives.push("see its tasks"),
        Some(Access::Write) => gives.push("see and change its tasks"),
        None => {}
    }
    if may_read(env, List::Agents).is_ok() {
        gives.push("see its agents");
    }
    let on = |key: &str| env.grants.allowed(key);
    if on(AGENTS_CHAT) || on(AGENTS_HEADLESS) {
        gives.push("start agents in it");
    }
    let mut tools = env.manifest.permissions.tools.iter();
    if tools.any(|t| on(&tools_key(&t.server, true)) || on(&tools_key(&t.server, false))) {
        gives.push("use its tools of Kubiq in it");
    }
    let text = format!("The space can then {}.", gives.join(", "));
    Ok((text, projects_key(scope)))
}

/// The consent row that lets the space write to an agent, when the user allows it.
pub(crate) fn may_message(env: &Env) -> Result<&'static str, CallError> {
    may_read(env, List::Projects)?;
    let access = env.manifest.permissions.kubiq.as_ref();
    let access = access.and_then(|k| k.agents);
    let key = access.filter(|a| *a == AgentAccess::Message);
    let key = key.map(agents_key);
    granted(
        env,
        key,
        "send texts to your agents",
        "agents = \"message\"",
    )?;
    Ok(key.unwrap_or_default())
}

/// The agents that run in the projects that the space sees, each with its project.
pub(crate) fn agents_to_pick(env: &Env) -> Result<Vec<(Project, Agent)>, CallError> {
    let scope = may_read(env, List::Agents)?;
    let current = env.desk.bench()?.current();
    let picked = picked(env, scope);
    let seen = |p: &&Project| {
        scope == Scope::All || Some(&p.id) == current.as_ref() || picked.contains(&p.id)
    };
    let all = env.desk.projects()?;
    let mut projects: Vec<&Project> = all.iter().filter(seen).collect();
    // The current one first, because each project is one more question to Kubiq.
    projects.sort_by_key(|p| Some(&p.id) != current.as_ref());
    projects.truncate(PICK_PROJECTS);
    let mut out = Vec::new();
    for project in projects {
        // A project that does not answer has no agent to select.
        let Ok(work) = env.desk.work(&project.id) else {
            continue;
        };
        let runs = |a: &&Agent| !matches!(a.activity, Activity::Ended | Activity::Failed);
        let agents = work.agents.iter().filter(runs);
        out.extend(agents.map(|a| (project.clone(), a.clone())));
    }
    Ok(out)
}

/// The project of a call of another power: the one that `project` names, when the space sees it, or
/// the current one. A space without `[permissions.kubiq]` can name only the current one.
pub(crate) fn project_for(env: &Env, args: &Value) -> Result<Option<String>, CallError> {
    let asked = project_arg(args)?;
    let scope = match may_read(env, List::Projects) {
        Ok(scope) => scope,
        Err(_) => Scope::Current,
    };
    in_scope(env, scope, asked)
}

/// Is this one of the projects that a call may name?
pub(crate) fn sees(env: &Env, project: &str) -> bool {
    let scope = may_read(env, List::Projects).unwrap_or(Scope::Current);
    in_scope(env, scope, Some(project)).is_ok()
}

/// The project that a call may use: the one it names, or the current one when it names none.
fn in_scope(env: &Env, scope: Scope, asked: Option<&str>) -> Result<Option<String>, CallError> {
    let current = env.desk.bench()?.current();
    match (asked, scope) {
        (None, _) => Ok(current),
        (Some(id), _) if current.as_deref() == Some(id) => Ok(current),
        (Some(id), Scope::Current) if picked(env, scope).iter().any(|p| p == id) => {
            Ok(Some(id.to_string()))
        }
        // The answer is the same for a project that exists and for one that does not.
        (Some(_), Scope::Current) => Err(CallError::not_granted(
            "kubiq",
            "kubiq: this space sees only the project that its window shows and the ones that you selected for it, and this is another one.",
        )),
        (Some(id), Scope::All) => {
            if !env.desk.projects()?.iter().any(|p| p.id == id) {
                return Err(CallError::new(
                    Code::NotFound,
                    format!("kubiq: there is no project `{}`.", cut(id, 64)),
                ));
            }
            Ok(Some(id.to_string()))
        }
    }
}

/// `project` of the arguments: a string, or nothing.
fn project_arg(args: &Value) -> Result<Option<&str>, CallError> {
    match args.get("project") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => Ok(Some(id)),
        Some(_) => Err(CallError::fail("kubiq: `project` must be a string.")),
    }
}

/// Read one list, with every check. A call and an event both come from here.
pub fn read(env: &Env, list: List, asked: Option<&str>) -> Result<Value, CallError> {
    let scope = may_read(env, list)?;
    if list == List::Projects {
        let current = env.desk.bench()?.current();
        let all = env.desk.projects()?;
        let picked = match scope {
            Scope::All => Vec::new(),
            Scope::Current => picked(env, scope),
        };
        let seen: Vec<&Project> = all
            .iter()
            .filter(|p| {
                scope == Scope::All || Some(&p.id) == current.as_ref() || picked.contains(&p.id)
            })
            .collect();
        return Ok(json!({ "current": current, "projects": seen }));
    }
    let project = in_scope(env, scope, asked)?;
    let work = match &project {
        Some(id) => env.desk.work(id)?,
        None => Arc::default(),
    };
    Ok(match list {
        List::Agents => json!({ "project": project, "agents": work.agents }),
        _ => json!({ "project": project, "tasks": work.tasks }),
    })
}

/// A text that a space wants to write into Kubiq.
fn words(args: &Value, key: &str, max: usize, lines: bool) -> Result<String, CallError> {
    let text = args.get(key).and_then(Value::as_str).unwrap_or_default();
    let text = text.trim();
    if text.is_empty() {
        return Err(CallError::fail(format!("tasks: `{key}` is empty.")));
    }
    if text.chars().count() > max {
        return Err(CallError::new(
            Code::TooLarge,
            format!("tasks: `{key}` has more than {max} characters."),
        ));
    }
    if text
        .chars()
        // U+FE0F is a part of many emoji.
        .any(|c| hidden(c) && c != '\u{fe0f}' && !(lines && matches!(c, '\n' | '\t')))
    {
        return Err(CallError::fail(format!(
            "tasks: `{key}` holds a character that nobody can see."
        )));
    }
    Ok(text.to_string())
}

/// One call that changes a task.
fn change(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    let scope = may_write(env)?;
    let asked = project_arg(args)?
        .ok_or_else(|| CallError::fail("tasks: a change needs the id of a project."))?;
    let project = in_scope(env, scope, Some(asked))?.unwrap_or_default();
    let task = || {
        let id = args.get("task").and_then(Value::as_str).unwrap_or_default();
        // The task must be one of this project. Its id alone opens nothing.
        let work = env.desk.work(&project)?;
        let found = work.tasks.iter().find(|t| t.id == id).cloned();
        found.ok_or_else(|| {
            CallError::new(
                Code::NotFound,
                format!("tasks: this project has no task `{}`.", cut(id, 64)),
            )
        })
    };
    let by = &env.manifest.space.name;
    let (wanted, trail) = match op {
        "kubiq.create" => {
            let title = words(args, "title", TITLE_CHARS, false)?;
            (Change::Create { title }, "created this task.".to_string())
        }
        "kubiq.move" => {
            let status: Status = args
                .get("status")
                .and_then(|s| Status::deserialize(s).ok())
                .ok_or_else(|| CallError::fail("tasks: `status` is not a status of a task."))?;
            let old = task()?;
            if old.status == status {
                return Ok(json!(old));
            }
            let trail = format!(
                "moved this task from {} to {}.",
                old.status.words(),
                status.words()
            );
            (
                Change::Move {
                    task: old.id,
                    status,
                },
                trail,
            )
        }
        "kubiq.setTitle" => {
            let title = words(args, "title", TITLE_CHARS, false)?;
            let old = task()?;
            if old.title == title {
                return Ok(json!(old));
            }
            let trail = format!("changed the title. It was \u{201c}{}\u{201d}.", old.title);
            (
                Change::SetTitle {
                    task: old.id,
                    title,
                },
                trail,
            )
        }
        "kubiq.comment" => {
            let text = words(args, "text", COMMENT_CHARS, true)?;
            let (task, by) = (task()?.id, by.clone());
            let done = env
                .desk
                .change(&project, &Change::Comment { task, by, text })?;
            return Ok(json!(done));
        }
        _ => return Err(CallError::fail(format!("unknown call `{op}`"))),
    };
    let done = env.desk.change(&project, &wanted)?;
    // The name of the space goes with each change, as a comment, so the user sees who made it.
    let signed = Change::Comment {
        task: done.id.clone(),
        by: by.clone(),
        text: trail,
    };
    let bench = env.desk.bench()?;
    if let Err(why) = bench.change(&project, &signed) {
        return Err(CallError::fail(format!(
            "tasks: the change was made, but the comment that names this space was not: {}",
            cut(&why, TEXT_CAP)
        )));
    }
    Ok(json!(done))
}

/// Run one call of the family `kubiq`.
pub fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    match op.strip_prefix("kubiq.").and_then(List::named) {
        Some(list) => read(env, list, project_arg(args)?),
        None => change(env, op, args),
    }
}

// ── events ──────────────────────────────────────────────────────────────────────────────────────

/// One list that a script listens to: the list, and the project when it named one.
type Wanted = (List, Option<String>);

/// The lists that one runtime listens to. Its thread reads each one again when Kubiq says that
/// something changed, and once each second. It keeps only the newest list, so a space that is slow
/// gets fewer events and never a queue of them.
#[derive(Default)]
pub struct Watcher {
    shared: Arc<Shared>,
    wake: Option<flume::Sender<()>>,
}

#[derive(Default)]
struct Shared {
    /// With the text of the list that the script has.
    wanted: Mutex<BTreeMap<Wanted, Option<String>>>,
    ready: Mutex<Vec<(Wanted, Value)>>,
    stop: AtomicBool,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Watcher {
    /// `kubiq.watch`. `notice` says, from the thread, that `take` has something.
    pub fn watch(
        &mut self,
        env: &Arc<Env>,
        args: &Value,
        notice: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Value, CallError> {
        let list = args.get("list").and_then(Value::as_str);
        let list = list
            .and_then(List::named)
            .ok_or_else(|| CallError::fail("kubiq: there is no such list."))?;
        let project = project_arg(args)?.map(str::to_string);
        let key = (list, project);
        if args.get("on") == Some(&Value::Bool(false)) {
            self.shared.wanted.lock().unwrap().remove(&key);
            self.shared.ready.lock().unwrap().retain(|(k, _)| *k != key);
            return Ok(Value::Null);
        }
        // The same checks as for a call, now and again for each event.
        let scope = may_read(env, list)?;
        let bench = env.desk.bench()?.clone();
        if let Some(id) = &key.1
            && scope == Scope::Current
        {
            in_scope(env, scope, Some(id))?;
        }
        {
            let mut wanted = self.shared.wanted.lock().unwrap();
            if wanted.len() >= WATCH_CAP && !wanted.contains_key(&key) {
                return Err(CallError::fail(format!(
                    "kubiq: a space listens to {WATCH_CAP} lists at most."
                )));
            }
            // A new listener gets the list as it is now, also when an older one has it.
            wanted.insert(key, None);
        }
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
            return Ok(Value::Null);
        }
        let (wake, woken) = flume::bounded(1);
        bench.wake(wake.clone());
        let (shared, env) = (self.shared.clone(), env.clone());
        std::thread::Builder::new()
            .name("space-kubiq".into())
            .spawn(move || {
                while !shared.stop.load(Ordering::Relaxed) {
                    if shared.look(&env) {
                        notice();
                    }
                    std::thread::sleep(EVENT_GAP);
                    if let Err(flume::RecvTimeoutError::Disconnected) =
                        woken.recv_timeout(LOOK_EVERY)
                    {
                        break;
                    }
                }
            })
            .map_err(|_| CallError::fail("The host cannot start a worker thread."))?;
        self.wake = Some(wake);
        Ok(Value::Null)
    }

    /// The newest list of each kind that the script has not got, for its dispatch function.
    pub fn take(&self) -> Vec<Value> {
        let ready = std::mem::take(&mut *self.shared.ready.lock().unwrap());
        ready
            .into_iter()
            .map(|((list, asked), value)| {
                json!({ "list": list.name(), "asked": asked, "value": value })
            })
            .collect()
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.ready.lock().unwrap().clear();
        if let Some(wake) = self.wake.take() {
            let _ = wake.try_send(());
        }
    }
}

impl Shared {
    /// Read each list again. True when there is news.
    fn look(&self, env: &Env) -> bool {
        let keys: Vec<Wanted> = self.wanted.lock().unwrap().keys().cloned().collect();
        let mut news = false;
        for key in keys {
            // A project that left the scope, or that is gone, is silent.
            let Ok(value) = read(env, key.0, key.1.as_deref()) else {
                continue;
            };
            let text = value.to_string();
            let mut wanted = self.wanted.lock().unwrap();
            let Some(has) = wanted.get_mut(&key) else {
                continue;
            };
            if has.as_ref() == Some(&text) {
                continue;
            }
            *has = Some(text);
            drop(wanted);
            let mut ready = self.ready.lock().unwrap();
            ready.retain(|(k, _)| *k != key);
            ready.push((key, value));
            news = true;
        }
        news
    }
}

// ── the fake ────────────────────────────────────────────────────────────────────────────────────

/// A Kubiq out of a JSON file, for a run with no application: `current`, `projects`, and `work` with
/// the tasks and the agents of each project by its id. `connections` is
/// [`crate::connections::Scene`], and `secrets` is [`crate::secrets::Scene`].
#[derive(Default)]
pub struct Fake {
    now: Mutex<Scene>,
    wakes: Wakes,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Scene {
    current: Option<String>,
    projects: Vec<Project>,
    work: BTreeMap<String, Work>,
    /// The comments of each task, in order. No space can read them.
    comments: BTreeMap<String, Vec<String>>,
    /// What stands behind the powers of API 0.5. Each module has its own part.
    pub(crate) connections: crate::connections::Scene,
    pub(crate) secrets: crate::secrets::Scene,
    pub(crate) runs: crate::agent_runs::Scene,
    pub(crate) tools: crate::tools::Scene,
    pub(crate) instances: crate::instances::Scene,
}

impl Fake {
    /// Read or change the scene.
    pub(crate) fn scene<T>(&self, f: impl FnOnce(&mut Scene) -> T) -> T {
        f(&mut self.now.lock().unwrap())
    }

    pub fn parse(text: &str) -> Result<Fake, String> {
        let fake = Fake::default();
        *fake.now.lock().unwrap() = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Ok(fake)
    }

    /// Replace each key that `with` has, as if somebody had changed it in Kubiq.
    pub fn set(&self, with: &Value) -> Result<(), String> {
        let mut now = self.now.lock().unwrap();
        let mut all = serde_json::to_value(&*now).map_err(|e| e.to_string())?;
        let with = with.as_object().ok_or("the change is not an object")?;
        for (key, value) in with {
            all[key] = value.clone();
        }
        *now = serde_json::from_value(all).map_err(|e| e.to_string())?;
        drop(now);
        self.wakes.all();
        Ok(())
    }

    pub fn comments(&self, task: &str) -> Vec<String> {
        let now = self.now.lock().unwrap();
        now.comments.get(task).cloned().unwrap_or_default()
    }
}

impl Workbench for Fake {
    fn current(&self) -> Option<String> {
        self.now.lock().unwrap().current.clone()
    }

    fn projects(&self) -> Result<Vec<Project>, String> {
        Ok(self.now.lock().unwrap().projects.clone())
    }

    fn work(&self, project: &str) -> Result<Work, String> {
        let now = self.now.lock().unwrap();
        Ok(now.work.get(project).cloned().unwrap_or_default())
    }

    fn change(&self, project: &str, change: &Change) -> Result<Task, String> {
        let mut now = self.now.lock().unwrap();
        let scene = &mut *now;
        let tasks = &mut scene.work.entry(project.into()).or_default().tasks;
        let id = match change {
            Change::Create { title } => {
                let id = format!("new-{}", tasks.len() + 1);
                tasks.push(Task {
                    id: id.clone(),
                    title: title.clone(),
                    status: Status::Backlog,
                    priority: Priority::Normal,
                    labels: Vec::new(),
                    parent: None,
                    waits_on: Vec::new(),
                });
                id
            }
            Change::Move { task, .. }
            | Change::SetTitle { task, .. }
            | Change::Comment { task, .. } => task.clone(),
        };
        let task = tasks.iter_mut().find(|t| t.id == id);
        let task = task.ok_or("the task is gone")?;
        match change {
            Change::Create { .. } => {}
            Change::Move { status, .. } => task.status = *status,
            Change::SetTitle { title, .. } => task.title = title.clone(),
            Change::Comment { by, text, .. } => {
                let said = format!("{by}: {text}");
                scene.comments.entry(id).or_default().push(said)
            }
        }
        let task = task.clone();
        drop(now);
        self.wakes.all();
        Ok(task)
    }

    fn wake(&self, wake: flume::Sender<()>) {
        self.wakes.add(wake);
    }
}
