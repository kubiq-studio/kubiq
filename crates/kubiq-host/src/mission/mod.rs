//! A project's missions, as the host runs them.
//!
//! **A mission is its parent task.** Everything here is keyed by the `(ProjectId, TaskId)` of a
//! task carrying [`Level::Mission`]: the phase is its status ([`Phase::of`]), the settings are
//! [`TaskRecord::mission`], and the log is the [`RunEvent`] comments on the tasks concerned. There
//! is no record of its own and no journal; what a window draws ([`MissionSnapshot`]) is derived
//! on every pass and never stored.
//!
//! **The runner is deterministic Kubiq code** ([`runner`]): a pure pass over the tree, carried out
//! here on the coordinator's thread — no thread, no timer, no LLM coordinator. It touches no
//! conversation: a launch is a [`Launch`] and a message to an agent is a [`Notice`]. The
//! coordinator does both with the code that serves agents that work with other agents (`D320`,
//! `coordinator/crew.rs`), and answers a launch with [`Missions::launched`].
//!
//! What lives only in memory — the launches in flight, the window to address them to, the tasks
//! whose launch failed and the last snapshot sent — is lost on a restart by design: nothing
//! relaunches on its own.
//!
//! Like [`crate::plan::Plans`] this is held behind a [`Handle`] so the coordinator and the
//! `kubiq-mission` MCP listener share one instance (`D120`). Only the coordinator runs passes; the
//! listener writes the tree and says [`Message::MissionSchedule`] to wake it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use kubiq_proto::bus::{ClientId, Voice};
use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::{
    AgentDefinition, Message, TAG_COORDINATOR, TAG_PLANNER, TAG_WORKER, TaskField,
};
use kubiq_proto::mission::{
    Driver, HistoryEntry, HistoryKind, InitialPlan, LaunchRole,
    MissionAction, MissionField, MissionSnapshot, MissionTaskAction, MissionWorkspace, NewMission,
    Phase, RunEvent, is_human,
};
use kubiq_proto::work::{AgentId, Attachment, Level, Status, TaskRecord};
use kubiq_proto::workspace::WorkspaceBinding;

use crate::mcp::catalogue;
use crate::plan::{Saver, Target};
use crate::reply::Reply;
use crate::store::plan::FilePlanStore;
use crate::tasksrc::store::RemoteText;
use crate::work;

pub mod prompts;
pub mod runner;

use runner::{AUTO_FAIL_CAP, Step, World, settings_of};

/// The mission document the guidance composer appends to.
pub const GUIDANCE: &str = "guidance";

/// How many times a pass may re-run over its own writes before it stops — a verdict or a phase
/// move changes what the next pass sees, and a bound keeps a bug from looping the run loop.
const MAX_PASSES: usize = 6;

/// One launch, from the moment the runner decides it until [`Missions::launched`] hears how it
/// went. A launch that needs a workspace waits for git in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LaunchId(u64);

impl LaunchId {
    pub fn next() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// An agent that the runner wants. The coordinator starts it as it starts the agent of another
/// agent (`D320`), and answers with [`Missions::launched`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub id: LaunchId,
    pub project: ProjectId,
    pub mission: TaskId,
    pub role: LaunchRole,
    /// What to assign the agent to: the parent for the planner, the coordinator and the mission
    /// reviewer, else the task itself.
    pub task: TaskId,
    /// The definition to start from. `None` is the project's default for the role.
    pub definition: Option<String>,
    pub mcps: Vec<String>,
    pub prompt: String,
    /// The conversation to bring back instead of a new one.
    pub resume: Option<AgentId>,
    /// The mission's coordinator, which gets the reports of this agent.
    pub parent: Option<AgentId>,
    /// The linked workspace it runs in (D252). `None` is the main one.
    pub root: Option<ProjectId>,
}

impl Launch {
    /// Whether the conversation stays loaded between turns.
    pub fn persistent(&self) -> bool {
        matches!(self.role, LaunchRole::Planner | LaunchRole::Coordinator)
    }
}

/// The definition a role runs when the mission names none: the planner tag, then the old
/// coordinator tag, then anything ticked as a mission assistant. A coordinator takes the
/// coordinator tag, then the planner one. Workers and reviewers take the worker tag.
pub fn default_definition(
    definitions: &[AgentDefinition],
    role: LaunchRole,
) -> Option<&AgentDefinition> {
    let live = || definitions.iter().filter(|definition| !definition.disabled);
    match role {
        LaunchRole::Planner | LaunchRole::MissionReviewer => live()
            .find(|d| d.has_tag(TAG_PLANNER))
            .or_else(|| live().find(|d| d.has_tag(TAG_COORDINATOR)))
            .or_else(|| live().find(|d| d.mission_assistant == Some(true))),
        LaunchRole::Coordinator => live()
            .find(|d| d.has_tag(TAG_COORDINATOR))
            .or_else(|| live().find(|d| d.has_tag(TAG_PLANNER))),
        LaunchRole::Worker | LaunchRole::Reviewer => live().find(|d| d.has_tag(TAG_WORKER)),
    }
}

/// What became of a [`Launch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchOutcome {
    Launched(AgentId),
    /// The sentence is the reason.
    Failed(String),
}

/// A message of the mission to one of its agents. It goes to the agent's inbox, as the message of
/// another agent does (`D320`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub project: ProjectId,
    pub mission: TaskId,
    pub to: AgentId,
    pub text: String,
    pub from: Origin,
}

/// Whose act a [`Notice`] follows from. It decides what a stopped agent does with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The user's: it starts an agent again that the user stopped.
    User,
    /// The runner's: an agent that the user stopped keeps it for later.
    Runner,
    /// The restart scan's: it starts nothing.
    Restart,
}

/// A launch asked for and not answered yet.
struct PendingLaunch {
    project: ProjectId,
    mission: TaskId,
    task: TaskId,
    role: LaunchRole,
    retry: bool,
    client: ClientId,
}

/// What the coordinator was last told about a mission: each task's status, the ready set and the
/// phase. The next update is the difference. In memory: after a restart the first pass only
/// records it, and the `Gone` lines the scan writes are what is told.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Reported {
    statuses: Vec<(TaskId, Status)>,
    ready: Vec<TaskId>,
    phase: Phase,
}

/// What a caller on the coordinator's thread knows that this module cannot: which agents are
/// live, and which window a launch can be addressed to.
pub struct Ctx<'a> {
    pub live: &'a dyn Fn(AgentId) -> bool,
    pub client: Option<ClientId>,
}

/// What a mission operation wants done. [`Reply`]s are addressed as usual; a launch goes to the
/// window named beside it; an unload is the coordinator's to perform through the agent's
/// owner, and it empties the agent's inbox.
#[derive(Default)]
pub struct Effects {
    pub replies: Vec<Reply>,
    /// A coordinator that takes over from another one: it gets the inbox and the workers.
    pub handovers: Vec<(AgentId, AgentId)>,
    pub mail: Vec<Notice>,
    /// Agents whose waiting mail is of no use any more.
    pub forget: Vec<AgentId>,
    pub launches: Vec<(ClientId, Launch)>,
    /// Launches that run in a linked workspace (D252). The coordinator sends each one once the
    /// workspace exists.
    pub provisions: Vec<Provision>,
    pub unload: Vec<AgentId>,
}

/// A launch that waits for a workspace (D252). The coordinator takes the workspace bound to
/// `binding`, or creates one on `branch`, and then starts `launch` with
/// [`Launch::root`] set to it. A refused creation is answered as a failed launch.
#[derive(Debug)]
pub struct Provision {
    pub client: ClientId,
    pub binding: WorkspaceBinding,
    /// The branch a new workspace takes.
    pub branch: String,
    /// The launch, with no root yet.
    pub launch: Launch,
}

/// The branch of a mission's workspace: [`kubiq_proto::workspace::mission_branch`]. A title whose
/// slug is `workspace` takes the last six characters of the mission's id too, so two such
/// missions do not ask for one branch.
pub fn mission_branch(parent: &TaskRecord) -> String {
    let branch = kubiq_proto::workspace::mission_branch(&parent.title);
    if branch != "kubiq/workspace" {
        return branch;
    }
    let id = parent.id.to_string();
    format!(
        "{branch}-{}",
        id[id.len().saturating_sub(6)..].to_lowercase()
    )
}

/// The branch of a task's workspace: [`kubiq_proto::workspace::task_branch`], the name the
/// window asks for too.
pub fn task_branch(task: &TaskRecord) -> String {
    kubiq_proto::workspace::task_branch(task.key.as_deref(), task.id, &task.title)
}

impl Effects {
    fn error(project: ProjectId, task: Option<TaskId>, error: String) -> Self {
        Self {
            replies: vec![Reply::Asker(self::error(project, task, error))],
            ..Self::default()
        }
    }
}

/// One project's missions.
pub struct Missions {
    work: work::Handle,
    /// Reads of a plan body and its sidecar (open threads, revision log) — a path calculator.
    plan_store: FilePlanStore,
    /// Writes through the plan service: the first revision of a plan, the guidance document.
    plans: crate::plan::Handle,
    /// The config root: where the docs directory and the agent definitions are read from.
    root: PathBuf,
    /// Which tasks have the text of a work item, so a prompt shows it as data.
    remote: RemoteText,
    /// How the MCP listener's half wakes the runner: [`Message::MissionSchedule`] said into the
    /// host's own inbox (`D138`).
    voice: Voice,
    launches: HashMap<LaunchId, PendingLaunch>,
    /// The window that last sent a mission message for each mission.
    launch_client: HashMap<(ProjectId, TaskId), ClientId>,
    /// Tasks whose launch failed, until a manual Start or Retry.
    launch_failed: HashSet<(ProjectId, TaskId)>,
    /// The last snapshot broadcast per mission, so an unchanged one is not sent again.
    sent: HashMap<(ProjectId, TaskId), MissionSnapshot>,
    /// Projects whose restart scan has run.
    scanned: HashSet<ProjectId>,
    /// The agent definition ids each project can see, read once and dropped by
    /// [`Missions::definitions_changed`].
    definitions: HashMap<ProjectId, Vec<String>>,
    /// The baseline each coordinator-driven mission's next update is read against.
    reported: HashMap<(ProjectId, TaskId), Reported>,
    /// Updates of a mission that has no coordinator yet. In memory: a new coordinator reads the
    /// state of the mission itself, so a restart costs it only the wording.
    unheard: HashMap<(ProjectId, TaskId), Vec<String>>,
}

/// A cloneable handle to [`Missions`], on [`crate::plan::Handle`]'s own footing.
#[derive(Clone)]
pub struct Handle(Arc<Mutex<Missions>>);

impl Handle {
    pub fn new(missions: Missions) -> Self {
        Self(Arc::new(Mutex::new(missions)))
    }

    /// A poisoned lock is taken back rather than propagated — [`crate::work::Handle::lock`]'s own
    /// reasoning.
    pub fn lock(&self) -> MutexGuard<'_, Missions> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Missions {
    pub fn open(
        work: work::Handle,
        plans: crate::plan::Handle,
        root: PathBuf,
        voice: Voice,
    ) -> Self {
        Self {
            work,
            plan_store: FilePlanStore::new(root.clone()),
            plans,
            remote: RemoteText::new(root.clone()),
            root,
            voice,
            launches: HashMap::new(),
            launch_client: HashMap::new(),
            launch_failed: HashSet::new(),
            sent: HashMap::new(),
            scanned: HashSet::new(),
            definitions: HashMap::new(),
            reported: HashMap::new(),
            unheard: HashMap::new(),
        }
    }

    // ── reading ─────────────────────────────────────────────────────────

    fn tasks(&self, project: ProjectId) -> Vec<TaskRecord> {
        self.work.lock().tasks(project).1
    }

    /// The mission's parent and the project's tasks, or why `task` is not a mission.
    fn refusal(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<(TaskRecord, Vec<TaskRecord>), String> {
        let tasks = self.tasks(project);
        let Some(parent) = tasks.iter().find(|t| t.id == task).cloned() else {
            return Err("no such task".to_string());
        };
        if parent.level != Some(Level::Mission) {
            return Err("that task is not a mission".to_string());
        }
        Ok((parent, tasks))
    }

    /// The mission a task belongs to: itself when it is one, else its parent when that is.
    pub fn mission_of_task(&self, project: ProjectId, task: TaskId) -> Option<TaskId> {
        let tasks = self.tasks(project);
        mission_in(&tasks, task)
    }

    /// Whether this task carries a mission.
    pub fn is_mission(&self, project: ProjectId, task: TaskId) -> bool {
        self.tasks(project)
            .iter()
            .any(|t| t.id == task && t.level == Some(Level::Mission))
    }

    /// The names of a mission's documents, without the `.md`, sorted.
    pub fn documents(&self, project: ProjectId, task: TaskId) -> Vec<String> {
        let dir = crate::store::project_dir::ProjectData::resolved(&self.root, project)
            .mission_docs(task);
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_string();
                name.strip_suffix(".md").map(str::to_string)
            })
            .collect();
        names.sort();
        names
    }

    /// A document was written from the MCP listener: wake the runner so the snapshot (and its
    /// document list) goes out again.
    pub fn document_written(&self, project: ProjectId, task: TaskId) {
        self.voice.say(Message::MissionSchedule {
            project_id: project,
            task_id: task,
        });
    }

    /// The planner's conversation, for a comment addressed to the agent on a mission's plan.
    pub fn planner_of(&self, project: ProjectId, task: TaskId) -> Option<AgentId> {
        self.tasks(project)
            .iter()
            .find(|t| t.id == task && t.level == Some(Level::Mission))
            .and_then(|t| settings_of(t).planner_agent)
    }

    /// What a message to an agent calls the mission. The title of a work item is a text of the
    /// provider, so it is not used.
    pub fn label(&self, project: ProjectId, mission: TaskId) -> String {
        let tasks = self.tasks(project);
        let Some(parent) = tasks.iter().find(|t| t.id == mission) else {
            return mission.to_string();
        };
        match (&parent.key, settings_of(parent).from_item) {
            (Some(key), _) => key.clone(),
            (None, true) => "a work item".to_string(),
            (None, false) => parent.title.clone(),
        }
    }

    /// Every mission an agent is the planner, a worker or the final reviewer of.
    pub fn missions_of_agent(&self, project: ProjectId, agent: AgentId) -> Vec<TaskId> {
        let tasks = self.tasks(project);
        let mut out = Vec::new();
        for t in &tasks {
            let mission = if t.worker == Some(agent) {
                mission_in(&tasks, t.id)
            } else if t.level == Some(Level::Mission)
                && (settings_of(t).planner_agent == Some(agent)
                    || settings_of(t).coordinator_agent == Some(agent)
                    || runner::mission_reviewer(t, &|a| a == agent).is_some())
            {
                Some(t.id)
            } else {
                None
            };
            if let Some(mission) = mission
                && !out.contains(&mission)
            {
                out.push(mission);
            }
        }
        out
    }

    /// Whether a mission that is still open has this agent. The mission decides then when the agent
    /// stops: the runner reads a worker that goes on its own as *Worker gone*.
    pub fn holds_agent(&self, project: ProjectId, agent: AgentId) -> bool {
        let held = self.missions_of_agent(project, agent);
        !held.is_empty()
            && self.tasks(project).iter().any(|t| {
                held.contains(&t.id) && !matches!(t.status, Status::Done | Status::Abandoned)
            })
    }

    /// Every agent the mission has launched, live or not — what the coordinator looks an owner
    /// window up from when no window has spoken for the mission yet.
    pub fn agents_of(&self, project: ProjectId, mission: TaskId) -> Vec<AgentId> {
        let tasks = self.tasks(project);
        let mut out: Vec<AgentId> = tasks
            .iter()
            .filter(|t| t.parent == Some(mission))
            .filter_map(|t| t.worker)
            .collect();
        if let Some(parent) = tasks.iter().find(|t| t.id == mission) {
            out.extend(settings_of(parent).planner_agent);
            out.extend(settings_of(parent).coordinator_agent);
            out.extend(runner::mission_reviewer(parent, &|_| true));
        }
        out
    }

    /// Remember which window spoke for a mission last — where its launches go.
    pub fn note_client(&mut self, project: ProjectId, mission: TaskId, client: ClientId) {
        if !client.is_host_voice() {
            self.launch_client.insert((project, mission), client);
        }
    }

    /// Whether the launch `id` is still wanted. A launch that was
    /// abandoned, answered or whose window went is not.
    pub fn launch_pending(&self, id: LaunchId) -> bool {
        self.launches.contains_key(&id)
    }

    /// The window that last spoke for the mission.
    pub fn client_of(&self, project: ProjectId, mission: TaskId) -> Option<ClientId> {
        self.launch_client.get(&(project, mission)).copied()
    }

    /// A window has gone: its launches will never be answered, and it can be addressed no more.
    pub fn client_gone(&mut self, client: ClientId) {
        self.launches.retain(|_, launch| launch.client != client);
        self.launch_client.retain(|_, held| *held != client);
    }

    /// Why this mission may not be demoted, if there is a reason.
    pub fn demotion_refusal(
        &self,
        project: ProjectId,
        task: TaskId,
        live: &dyn Fn(AgentId) -> bool,
    ) -> Option<String> {
        let (parent, tasks) = self.refusal(project, task).ok()?;
        if tasks.iter().any(|t| t.parent == Some(task)) {
            return Some(
                "this mission has tasks in it — move them out before it stops being a mission"
                    .to_string(),
            );
        }
        let no = HashSet::new();
        let world = World {
            parent: &parent,
            tasks: &tasks,
            live,
            in_flight: &no,
            launch_failed: &no,
            definitions: &[],
        };
        if !runner::agents(&world).is_empty() {
            return Some(
                "this mission has a live agent — stop it before it stops being a mission"
                    .to_string(),
            );
        }
        None
    }

    /// A mission was demoted (its settings are cleared) or deleted (its docs directory goes too).
    pub fn gone(&mut self, project: ProjectId, task: TaskId, deleted: bool) -> Vec<Reply> {
        let mut replies = Vec::new();
        if deleted {
            let dir = crate::store::project_dir::ProjectData::resolved(&self.root, project)
                .missions()
                .join(task.to_string());
            let _ = std::fs::remove_dir_all(dir);
        } else {
            replies.extend(
                self.work
                    .lock()
                    .edit(project, task, |t| t.mission.take().is_some()),
            );
        }
        self.sent.remove(&(project, task));
        self.launches
            .retain(|_, l| !(l.project == project && l.mission == task));
        replies.push(Reply::Everyone(Message::MissionDeleted {
            project_id: project,
            task_id: task,
        }));
        replies
    }

    /// The definition ids a project can see — what tells a definition from a person in
    /// `assigned_to` — cached per project.
    fn definition_ids(&mut self, project: ProjectId) -> Vec<String> {
        let root = &self.root;
        self.definitions
            .entry(project)
            .or_insert_with(|| crate::agent::Agents::definition_ids(root, project))
            .clone()
    }

    /// An agent definition was saved, cloned or deleted: read the ids again next time.
    pub fn definitions_changed(&mut self) {
        self.definitions.clear();
    }

    // ── the listing and the restart scan ────────────────────────────────

    /// Every mission in the project, as snapshots — answered to the asker. The first listing of
    /// a project after a start is the restart scan (contract §3.5): a pass with launches off over
    /// every mission, which writes the `Gone` lines and derives *Worker gone* and *Planner
    /// stopped*; nothing is launched. A coordinator's `Gone` lines go to its inbox and wait there for
    /// **Start coordinator** or for the next pass that may launch.
    pub fn list(&mut self, project: ProjectId, ctx: &Ctx) -> Effects {
        let mut eff = Effects::default();
        let missions: Vec<TaskId> = self
            .tasks(project)
            .iter()
            .filter(|t| t.level == Some(Level::Mission))
            .map(|t| t.id)
            .collect();
        if self.scanned.insert(project) {
            for mission in &missions {
                self.run_into(&mut eff, project, *mission, ctx, false);
            }
        }
        let tasks = self.tasks(project);
        let mut snapshots = Vec::new();
        for mission in missions {
            if let Some(parent) = tasks.iter().find(|t| t.id == mission) {
                let snapshot = self.snapshot_of(project, parent, &tasks, ctx);
                self.sent.insert((project, mission), snapshot.clone());
                snapshots.push(snapshot);
            }
        }
        eff.replies.push(Reply::Asker(Message::MissionList {
            project_id: project,
            missions: snapshots,
        }));
        eff
    }

    // ── the pass ────────────────────────────────────────────────────────

    /// Run the mission's runner now, and broadcast the snapshot if it changed.
    pub fn run(&mut self, project: ProjectId, mission: TaskId, ctx: &Ctx) -> Effects {
        let mut eff = Effects::default();
        self.run_into(&mut eff, project, mission, ctx, true);
        eff
    }

    fn sets(&self, project: ProjectId, mission: TaskId) -> (HashSet<TaskId>, HashSet<TaskId>) {
        let in_flight = self
            .launches
            .values()
            .filter(|l| l.project == project && l.mission == mission)
            .map(|l| l.task)
            .collect();
        let failed = self
            .launch_failed
            .iter()
            .filter(|(p, _)| *p == project)
            .map(|(_, t)| *t)
            .collect();
        (in_flight, failed)
    }

    fn run_into(
        &mut self,
        eff: &mut Effects,
        project: ProjectId,
        mission: TaskId,
        ctx: &Ctx,
        launch: bool,
    ) {
        let definitions = self.definition_ids(project);
        let mut unloaded: HashSet<AgentId> = HashSet::new();
        // What the coordinator is told beside the pass's diff: a worker that stopped leaves its
        // task's status as it was, so only its `Gone` line says it.
        let mut extra = Vec::new();
        for _ in 0..MAX_PASSES {
            let Ok((parent, tasks)) = self.refusal(project, mission) else {
                return;
            };
            let (in_flight, failed) = self.sets(project, mission);
            let steps = runner::pass(&World {
                parent: &parent,
                tasks: &tasks,
                live: ctx.live,
                in_flight: &in_flight,
                launch_failed: &failed,
                definitions: &definitions,
            });
            if steps.is_empty() {
                break;
            }
            let mut again = false;
            for step in steps {
                match step {
                    Step::Launch { task, role } => {
                        if !launch {
                            continue;
                        }
                        let Some(record) = tasks.iter().find(|t| t.id == task) else {
                            continue;
                        };
                        let settings = settings_of(&parent);
                        let prompt = self.task_prompt(project, &parent, record, &tasks, false);
                        let definition = runner::definition_for(record, &settings, &definitions);
                        self.launch(
                            eff, ctx, project, mission, task, role, prompt, definition, None, false,
                        );
                    }
                    Step::ParentTo(status) => {
                        self.set_phase(eff, project, mission, Phase::of(status));
                        again = true;
                    }
                    Step::Verdict {
                        review,
                        pass,
                        findings,
                    } => {
                        self.apply_verdict(eff, ctx, project, &tasks, review, pass, findings);
                        again = true;
                    }
                    Step::Finished { task, agent } => self.event(
                        eff,
                        project,
                        task,
                        String::new(),
                        RunEvent::Finished { agent: Some(agent) },
                    ),
                    Step::Gone { task, agent } => {
                        self.event(eff, project, task, String::new(), RunEvent::Gone { agent });
                        if let Some(record) = tasks.iter().find(|t| t.id == task) {
                            extra.push(prompts::gone_line(record, &self.remote.of(project)));
                        }
                    }
                    Step::Unload { task, agent } => {
                        if unloaded.insert(agent) {
                            self.stop(eff, project, task, agent);
                        }
                    }
                    Step::Abandon { task } => {
                        self.move_to(eff, project, task, Status::Abandoned);
                        again = true;
                    }
                }
            }
            if !again {
                break;
            }
        }
        self.observe(eff, ctx, project, mission, extra, launch);
        self.announce(eff, project, mission, ctx);
    }

    /// Recompute the snapshot and broadcast it if it differs from the last one sent.
    fn announce(&mut self, eff: &mut Effects, project: ProjectId, mission: TaskId, ctx: &Ctx) {
        let Ok((parent, tasks)) = self.refusal(project, mission) else {
            return;
        };
        let snapshot = self.snapshot_of(project, &parent, &tasks, ctx);
        if self.sent.get(&(project, mission)) != Some(&snapshot) {
            self.sent.insert((project, mission), snapshot.clone());
            eff.replies.push(Reply::Everyone(Message::MissionChanged {
                project_id: project,
                mission: Box::new(snapshot),
            }));
        }
    }

    fn snapshot_of(
        &mut self,
        project: ProjectId,
        parent: &TaskRecord,
        tasks: &[TaskRecord],
        ctx: &Ctx,
    ) -> MissionSnapshot {
        let (in_flight, failed) = self.sets(project, parent.id);
        let definitions = self.definition_ids(project);
        runner::snapshot(
            project,
            &World {
                parent,
                tasks,
                live: ctx.live,
                in_flight: &in_flight,
                launch_failed: &failed,
                definitions: &definitions,
            },
            self.documents(project, parent.id),
            self.open_threads(project, parent.id),
        )
    }

    fn open_threads(&self, project: ProjectId, task: TaskId) -> usize {
        self.plan_store
            .load_sidecar(project, task)
            .ok()
            .flatten()
            .map_or(0, |sidecar| {
                sidecar
                    .annotations
                    .iter()
                    .filter(|annotation| annotation.is_open())
                    .count()
            })
    }

    fn plan_body(&self, project: ProjectId, task: TaskId) -> String {
        self.plan_store
            .load(project, task)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn guidance_body(&self, project: ProjectId, task: TaskId) -> String {
        std::fs::read_to_string(crate::plan::mission_doc_path(
            &self.root, project, task, GUIDANCE,
        ))
        .unwrap_or_default()
    }

    // ── writing ─────────────────────────────────────────────────────────

    /// Hand the board's replies on: every change to every window (a runner write has no asker),
    /// a refusal to the log.
    fn spread(eff: &mut Effects, replies: Vec<Reply>) {
        for reply in replies {
            match reply.into_message() {
                Message::WorkError { error, .. } => tracing::warn!("mission runner: {error}"),
                Message::PlanError { error, .. } => tracing::warn!("mission runner: {error}"),
                message @ (Message::TaskCreated { .. }
                | Message::TaskChanged { .. }
                | Message::TaskDeleted { .. }
                | Message::AgentChanged { .. }
                | Message::PlanChanged { .. }
                | Message::PlanAnnotationsChanged { .. }) => {
                    eff.replies.push(Reply::Everyone(message));
                }
                _ => {}
            }
        }
    }

    fn move_to(&self, eff: &mut Effects, project: ProjectId, task: TaskId, status: Status) {
        let replies = self.work.lock().move_task(project, task, status, None);
        Self::spread(eff, replies);
    }

    fn event(
        &self,
        eff: &mut Effects,
        project: ProjectId,
        task: TaskId,
        text: String,
        event: RunEvent,
    ) {
        let replies = self.work.lock().add_event(project, task, text, event);
        Self::spread(eff, replies);
    }

    fn edit(
        &self,
        eff: &mut Effects,
        project: ProjectId,
        task: TaskId,
        change: impl FnOnce(&mut TaskRecord) -> bool,
    ) {
        let replies = self.work.lock().edit(project, task, change);
        Self::spread(eff, replies);
    }

    /// Move the mission to a phase: the parent's status and the `Phase` line.
    fn set_phase(&self, eff: &mut Effects, project: ProjectId, mission: TaskId, phase: Phase) {
        self.move_to(eff, project, mission, phase.status());
        self.event(
            eff,
            project,
            mission,
            String::new(),
            RunEvent::Phase { to: phase },
        );
    }

    /// Stop an agent: the `Stopped` line, and the unload the coordinator performs.
    fn stop(&self, eff: &mut Effects, project: ProjectId, task: TaskId, agent: AgentId) {
        self.event(
            eff,
            project,
            task,
            String::new(),
            RunEvent::Stopped { agent },
        );
        eff.unload.push(agent);
    }

    /// Ask for an agent. Nothing happens without a window that shows it: the task stays ready and the
    /// next message from a window retries.
    #[allow(clippy::too_many_arguments)]
    fn launch(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        mission: TaskId,
        task: TaskId,
        role: LaunchRole,
        prompt: String,
        definition: Option<String>,
        resume: Option<AgentId>,
        retry: bool,
    ) -> bool {
        let Some(client) = ctx.client else {
            tracing::debug!(%project, %task, "no window to launch a mission agent in");
            return false;
        };
        let id = LaunchId::next();
        let mcps = match role {
            LaunchRole::Planner => catalogue::LAUNCH_PLANNER_MCPS,
            LaunchRole::Coordinator => catalogue::LAUNCH_COORDINATOR_MCPS,
            LaunchRole::Worker | LaunchRole::Reviewer => catalogue::LAUNCH_WORKER_MCPS,
            LaunchRole::MissionReviewer => catalogue::LAUNCH_MISSION_REVIEWER_MCPS,
        };
        self.launches.insert(
            id,
            PendingLaunch {
                project,
                mission,
                task,
                role,
                retry,
                client,
            },
        );
        let tasks = self.tasks(project);
        let parent = tasks
            .iter()
            .find(|t| t.id == mission)
            .map(settings_of)
            .filter(|it| {
                it.driver == Driver::Coordinator
                    && !matches!(role, LaunchRole::Planner | LaunchRole::Coordinator)
            })
            .and_then(|it| it.coordinator_agent);
        let launch = Launch {
            id,
            project,
            mission,
            role,
            task,
            definition,
            mcps: mcps.iter().map(|m| (*m).to_string()).collect(),
            prompt,
            resume,
            parent,
            root: None,
        };
        match self.placement(project, mission, task, role) {
            Some((binding, branch)) => eff.provisions.push(Provision {
                client,
                binding,
                branch,
                launch,
            }),
            None => eff.launches.push((client, launch)),
        }
        true
    }

    /// The workspace a launch runs in (D252), as the binding to find it by and the branch to
    /// create it on. `None` is the main workspace.
    ///
    /// `PerMission` puts every role in the mission's workspace. `PerTask` puts a worker in its
    /// task's workspace and a reviewer in the workspace of the task it reviews. The planner, the
    /// coordinator and the mission reviewer of a `PerTask` mission run in the main workspace.
    fn placement(
        &self,
        project: ProjectId,
        mission: TaskId,
        task: TaskId,
        role: LaunchRole,
    ) -> Option<(WorkspaceBinding, String)> {
        let tasks = self.tasks(project);
        let parent = tasks.iter().find(|t| t.id == mission)?;
        match settings_of(parent).workspace {
            MissionWorkspace::Main => None,
            MissionWorkspace::PerMission => {
                Some((WorkspaceBinding::Mission(mission), mission_branch(parent)))
            }
            MissionWorkspace::PerTask => {
                let record = tasks.iter().find(|t| t.id == task)?;
                let worked = match role {
                    LaunchRole::Worker => record,
                    LaunchRole::Reviewer => match record.review_of {
                        Some(of) => tasks.iter().find(|t| t.id == of)?,
                        None => record,
                    },
                    LaunchRole::Planner | LaunchRole::Coordinator | LaunchRole::MissionReviewer => {
                        return None;
                    }
                };
                Some((WorkspaceBinding::Task(worked.id), task_branch(worked)))
            }
        }
    }

    /// A launch whose workspace could not be made (D252): answered as a launch that
    /// failed, so it is a `LaunchFailed` line and, under the coordinator driver, an update to it.
    pub fn provision_failed(
        &mut self,
        project: ProjectId,
        mission: TaskId,
        id: LaunchId,
        reason: String,
        ctx: &Ctx,
    ) -> Effects {
        self.launched(
            project,
            mission,
            id,
            LaunchOutcome::Failed(format!(
                "the workspace could not be made: {}",
                reason.trim().trim_end_matches('.')
            )),
            ctx,
        )
    }

    /// A worker's or reviewer's prompt; `retry` wraps it in the "continue…" prompt with the
    /// feedback since the last launch.
    fn task_prompt(
        &self,
        project: ProjectId,
        parent: &TaskRecord,
        task: &TaskRecord,
        tasks: &[TaskRecord],
        retry: bool,
    ) -> String {
        let plan = self.plan_body(project, parent.id);
        let guidance = self.guidance_body(project, parent.id);
        let remote = self.remote.of(project);
        let opening = match task.review_of {
            Some(of) => {
                let reviewed = tasks.iter().find(|t| t.id == of);
                prompts::reviewer(task, reviewed, &plan, &guidance, &remote)
            }
            None => prompts::worker(task, &plan, &guidance, &remote),
        };
        if retry {
            prompts::continuing(&opening, task)
        } else {
            opening
        }
    }

    fn brief(&self, project: ProjectId, parent: &TaskRecord, tasks: &[TaskRecord]) -> String {
        let included: Vec<&TaskRecord> = tasks
            .iter()
            .filter(|t| t.parent == Some(parent.id))
            .collect();
        let has_plan = !self.plan_body(project, parent.id).trim().is_empty();
        prompts::planner(parent, &included, has_plan, &self.remote.of(project))
    }

    fn launch_planner(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        parent: &TaskRecord,
        prompt: String,
        resume: bool,
    ) {
        let settings = settings_of(parent);
        let resume = if resume { settings.planner_agent } else { None };
        self.launch_failed.remove(&(project, parent.id));
        if !self.launch(
            eff,
            ctx,
            project,
            parent.id,
            parent.id,
            LaunchRole::Planner,
            prompt,
            settings.planner,
            resume,
            false,
        ) {
            eff.replies.push(Reply::Asker(error(
                project,
                Some(parent.id),
                "no window to start the planner in".to_string(),
            )));
        }
    }

    /// Say something to the planner: as its next turn when it is live, else by reviving it (or
    /// starting a fresh one with the brief) with the same line.
    fn tell_planner(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        parent: &TaskRecord,
        tasks: &[TaskRecord],
        line: String,
    ) {
        match settings_of(parent).planner_agent.filter(|a| (ctx.live)(*a)) {
            Some(to) => eff.mail.push(Notice {
                project,
                mission: parent.id,
                to,
                text: line,
                from: Origin::User,
            }),
            None => {
                let brief = self.brief(project, parent, tasks);
                let prompt = prompts::planner_with_brief(&line, &brief);
                self.launch_planner(eff, ctx, project, parent, prompt, true);
            }
        }
    }

    // ── the coordinator ─────────────────────────────────────────────────

    fn coordinator_launch_pending(&self, project: ProjectId, mission: TaskId) -> bool {
        self.launches.values().any(|l| {
            l.project == project && l.mission == mission && l.role == LaunchRole::Coordinator
        })
    }

    /// Open the coordinator with its brief: bring back (and assign) the one that the mission has, an
    /// open agent that the user assigned included. A launch in flight is not asked again. False when
    /// no window could be addressed.
    fn launch_coordinator(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        parent: &TaskRecord,
    ) -> bool {
        if self.coordinator_launch_pending(project, parent.id) {
            return true;
        }
        let settings = settings_of(parent);
        self.launch_failed.remove(&(project, parent.id));
        self.launch(
            eff,
            ctx,
            project,
            parent.id,
            parent.id,
            LaunchRole::Coordinator,
            prompts::coordinator(parent),
            settings.coordinator,
            settings.coordinator_agent,
            false,
        )
    }

    /// Drop the coordinator launch in flight, if any: its answer is then an orphan and unloaded.
    fn drop_coordinator_launch(&mut self, project: ProjectId, mission: TaskId) {
        self.launches.retain(|_, l| {
            !(l.project == project && l.mission == mission && l.role == LaunchRole::Coordinator)
        });
    }

    /// Send one update to a mission's coordinator. A mission that has none yet keeps it for the first
    /// one. Nothing for any other driver.
    fn post(
        &mut self,
        eff: &mut Effects,
        project: ProjectId,
        mission: TaskId,
        lines: Vec<String>,
        from: Origin,
    ) {
        let Ok((parent, _)) = self.refusal(project, mission) else {
            return;
        };
        let settings = settings_of(&parent);
        if lines.is_empty() || settings.driver != Driver::Coordinator {
            return;
        }
        let text = prompts::coordinator_update(&lines);
        match settings.coordinator_agent {
            Some(to) => eff.mail.push(Notice {
                project,
                mission,
                to,
                text,
                from,
            }),
            None => self
                .unheard
                .entry((project, mission))
                .or_default()
                .push(text),
        }
    }

    /// The last word of every pass over a coordinator-driven mission that is running, paused or
    /// in review: what changed since the coordinator was last told — a task's status, the ready
    /// set, the phase — plus `extra` (the pass's own lines), sent to it. With `launch` on, a
    /// coordinator that is not live is then brought back to hear it.
    fn observe(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        mission: TaskId,
        extra: Vec<String>,
        launch: bool,
    ) {
        let Ok((parent, tasks)) = self.refusal(project, mission) else {
            return;
        };
        let phase = Phase::of(parent.status);
        if settings_of(&parent).driver != Driver::Coordinator
            || !matches!(phase, Phase::Running | Phase::Paused | Phase::Review)
        {
            self.reported.remove(&(project, mission));
            return;
        }
        let (in_flight, failed) = self.sets(project, mission);
        let definitions = self.definition_ids(project);
        let world = World {
            parent: &parent,
            tasks: &tasks,
            live: ctx.live,
            in_flight: &in_flight,
            launch_failed: &failed,
            definitions: &definitions,
        };
        let now = Reported {
            statuses: world.children().map(|t| (t.id, t.status)).collect(),
            ready: runner::ready(&world),
            phase,
        };
        let named = |id: TaskId| tasks.iter().find(|t| t.id == id);
        let remote = self.remote.of(project);
        let mut lines = extra;
        if let Some(before) = self.reported.get(&(project, mission)) {
            for (id, status) in &now.statuses {
                let Some(was) = before
                    .statuses
                    .iter()
                    .find(|(held, _)| held == id)
                    .map(|(_, s)| *s)
                else {
                    continue;
                };
                // A start is the coordinator's own doing, not news.
                let started =
                    *status == Status::InProgress && matches!(was, Status::Ready | Status::Backlog);
                if was != *status
                    && !started
                    && let Some(task) = named(*id)
                {
                    lines.push(prompts::status_line(task, was, *status, &remote));
                }
            }
            let newly: Vec<&TaskRecord> = now
                .ready
                .iter()
                .filter(|id| !before.ready.contains(id))
                .filter_map(|id| named(*id))
                .collect();
            if !newly.is_empty() {
                lines.push(prompts::ready_line(&newly, &remote));
            }
            if before.phase != phase {
                lines.push(prompts::phase_line(phase));
            }
        }
        self.reported.insert((project, mission), now);
        let news = !lines.is_empty() || self.unheard.contains_key(&(project, mission));
        let from = match launch {
            true => Origin::Runner,
            false => Origin::Restart,
        };
        self.post(eff, project, mission, lines, from);
        if launch && news {
            self.revive(eff, ctx, project, mission);
        }
    }

    /// A coordinator that has news and no live conversation comes back, or a new one opens, unless a
    /// launch is in flight or the last one failed, which waits for **Start coordinator**.
    fn revive(&mut self, eff: &mut Effects, ctx: &Ctx, project: ProjectId, mission: TaskId) {
        let Ok((parent, _)) = self.refusal(project, mission) else {
            return;
        };
        if settings_of(&parent)
            .coordinator_agent
            .is_some_and(|a| (ctx.live)(a))
            || self.launch_failed.contains(&(project, mission))
        {
            return;
        }
        self.launch_coordinator(eff, ctx, project, &parent);
    }

    /// The one rule (note §Reject): the feedback is a comment on the target, the target goes back
    /// in progress, and a live worker gets it as its next turn. A gone worker reads as *Worker
    /// gone*, and Retry carries the feedback in its prompt.
    #[allow(clippy::too_many_arguments)]
    fn one_rule(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        target: &TaskRecord,
        feedback: String,
        event: RunEvent,
        reset: bool,
    ) {
        self.event(eff, project, target.id, feedback.clone(), event);
        self.move_to(eff, project, target.id, Status::InProgress);
        if reset {
            self.edit(eff, project, target.id, |t| {
                let changed = t.auto_fails != 0;
                t.auto_fails = 0;
                changed
            });
        }
        if let Some(agent) = target.worker.filter(|a| (ctx.live)(*a)) {
            let text = prompts::feedback(target, &feedback, &self.remote.of(project));
            eff.mail.push(Notice {
                project,
                mission: target.parent.unwrap_or(target.id),
                to: agent,
                text,
                from: match reset {
                    true => Origin::User,
                    false => Origin::Runner,
                },
            });
        }
    }

    /// Contract §3.6.
    #[allow(clippy::too_many_arguments)]
    fn apply_verdict(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        tasks: &[TaskRecord],
        review: TaskId,
        pass: bool,
        findings: String,
    ) {
        let Some(review) = tasks.iter().find(|t| t.id == review).cloned() else {
            return;
        };
        let reviewed = review
            .review_of
            .and_then(|of| tasks.iter().find(|t| t.id == of).cloned());
        // The verdict is consumed: the reviewer is done with this task either way.
        let worker = review.worker;
        self.edit(eff, project, review.id, |t| t.worker.take().is_some());
        if let Some(agent) = worker.filter(|a| (ctx.live)(*a)) {
            self.stop(eff, project, review.id, agent);
        }
        if pass {
            self.move_to(eff, project, review.id, Status::Done);
            if let Some(t) = reviewed {
                self.edit(eff, project, t.id, |t| {
                    let changed = t.auto_fails != 0;
                    t.auto_fails = 0;
                    changed
                });
                if t.status == Status::InReview && !t.approve {
                    self.move_to(eff, project, t.id, Status::Done);
                }
            }
            return;
        }
        if let Some(t) = reviewed {
            let fails = t.auto_fails.saturating_add(1);
            self.edit(eff, project, t.id, |t| {
                t.auto_fails = fails;
                true
            });
            if fails < AUTO_FAIL_CAP {
                self.one_rule(
                    eff,
                    ctx,
                    project,
                    &t,
                    findings,
                    RunEvent::ReviewVerdict { pass: false },
                    false,
                );
            }
        }
        // The review task waits to run again once the reviewed task is back in review.
        self.move_to(eff, project, review.id, Status::Ready);
    }

    // ── the messages ────────────────────────────────────────────────────

    /// `CreateMission`: the parent, the adopted tasks, the first plan and the planner's launch
    /// (contract §3.4). `file_plan` is the initial plan file as the coordinator read it.
    pub fn create(
        &mut self,
        project: ProjectId,
        new: NewMission,
        file_plan: Option<Result<String, String>>,
        ctx: &Ctx,
    ) -> Effects {
        let mut eff = Effects::default();
        let title = new.title.trim().to_string();
        if title.is_empty() {
            return Effects::error(project, None, "a mission needs a title".to_string());
        }
        let replies = self.work.lock().create(project, title, None);
        let Some(id) = replies.iter().find_map(|r| match r.message() {
            Message::TaskCreated { task, .. } => Some(task.id),
            _ => None,
        }) else {
            eff.replies.extend(replies);
            return eff;
        };
        Self::spread(&mut eff, replies);

        let mut attachments: Vec<Attachment> = new
            .attachments
            .iter()
            .map(|target| Attachment {
                target: target.clone(),
                label: None,
            })
            .collect();
        if let InitialPlan::File { target } = &new.initial_plan
            && !attachments.iter().any(|a| &a.target == target)
        {
            attachments.push(Attachment {
                target: target.clone(),
                label: None,
            });
        }
        let mut settings = new.settings.clone();
        settings.parallel = settings.parallelism();
        settings.planner_agent = None;
        {
            let mut work = self.work.lock();
            let mut replies = work.set_field(project, id, TaskField::Level(Some(Level::Mission)));
            if !new.description.trim().is_empty() {
                replies.extend(work.update(project, id, None, Some(new.description.clone()), None));
            }
            if !attachments.is_empty() {
                replies.extend(work.set_field(project, id, TaskField::Attachments(attachments)));
            }
            replies.extend(work.edit(project, id, |t| {
                t.mission = Some(settings);
                true
            }));
            for included in &new.include {
                if *included == id {
                    continue;
                }
                replies.extend(work.set_field(project, *included, TaskField::Parent(Some(id))));
                let status = work
                    .tasks(project)
                    .1
                    .iter()
                    .find(|t| t.id == *included)
                    .map(|t| t.status);
                // Kept as it is unless it had not started: never reopen done or running work.
                if status == Some(Status::Ready) {
                    replies.extend(work.move_task(project, *included, Status::Backlog, None));
                }
            }
            drop(work);
            Self::spread(&mut eff, replies);
        }
        self.event(
            &mut eff,
            project,
            id,
            String::new(),
            RunEvent::Phase {
                to: Phase::Planning,
            },
        );

        let body = match (&new.initial_plan, file_plan) {
            (InitialPlan::Paste { body }, _) => Some(body.clone()),
            (InitialPlan::File { .. }, Some(Ok(body))) => Some(body),
            (InitialPlan::File { target }, Some(Err(reason))) => {
                eff.replies.push(Reply::Asker(error(
                    project,
                    Some(id),
                    format!("the initial plan `{target}` could not be read: {reason}"),
                )));
                None
            }
            _ => None,
        };
        if let Some(body) = body.filter(|b| !b.trim().is_empty()) {
            let replies =
                self.plans
                    .lock()
                    .save(&Target::plan(project, id), body, &Saver::human(), None);
            Self::spread(&mut eff, replies);
        }

        if let Some(client) = ctx.client {
            self.note_client(project, id, client);
        }
        if let Ok((parent, tasks)) = self.refusal(project, id) {
            let brief = self.brief(project, &parent, &tasks);
            self.launch_planner(&mut eff, ctx, project, &parent, brief, false);
        }
        self.run_into(&mut eff, project, id, ctx, true);
        eff
    }

    /// `SetMissionField`.
    pub fn set_field(
        &mut self,
        project: ProjectId,
        task: TaskId,
        field: MissionField,
        ctx: &Ctx,
    ) -> Effects {
        let (parent, _) = match self.refusal(project, task) {
            Ok(found) => found,
            Err(reason) => return Effects::error(project, Some(task), reason),
        };
        let mut eff = Effects::default();
        let mut settings = settings_of(&parent);
        let before = settings.clone();
        match field {
            MissionField::Driver(driver) => settings.driver = driver,
            MissionField::Coordinator(coordinator) => settings.coordinator = trimmed(coordinator),
            MissionField::CoordinatorAgent(agent) => settings.coordinator_agent = agent,
            MissionField::Planner(planner) => settings.planner = trimmed(planner),
            MissionField::Worker(worker) => settings.worker = trimmed(worker),
            MissionField::Parallel(parallel) => settings.parallel = parallel.max(1),
            MissionField::Approve(approve) => settings.approve = approve,
        }
        let coordinated = settings.driver == Driver::Coordinator;
        let switched_away = before.driver == Driver::Coordinator && !coordinated;
        let reassigned = coordinated && settings.coordinator_agent != before.coordinator_agent;
        // The coordinator being replaced — by another, or by another driver — is stopped, and a
        // launch in flight for it dropped, so two never coordinate one mission.
        if switched_away || reassigned {
            self.drop_coordinator_launch(project, task);
            if let Some(old) = before.coordinator_agent.filter(|a| {
                (ctx.live)(*a) && (switched_away || Some(*a) != settings.coordinator_agent)
            }) {
                self.stop(&mut eff, project, task, old);
            }
        }
        if switched_away {
            self.unheard.remove(&(project, task));
            self.reported.remove(&(project, task));
        } else if reassigned
            && let (Some(old), Some(new)) = (before.coordinator_agent, settings.coordinator_agent)
        {
            eff.handovers.push((old, new));
        }
        // A started mission switched to the coordinator, or handed a newly assigned one, briefs
        // it at once.
        let brief = coordinated
            && matches!(
                Phase::of(parent.status),
                Phase::Running | Phase::Paused | Phase::Review
            )
            && (before.driver != Driver::Coordinator
                || (reassigned && settings.coordinator_agent.is_some()));
        self.edit(&mut eff, project, task, |t| {
            let changed = t.mission.as_ref() != Some(&settings);
            t.mission = Some(settings);
            changed
        });
        if brief && let Ok((parent, _)) = self.refusal(project, task) {
            self.launch_coordinator(&mut eff, ctx, project, &parent);
        }
        self.run_into(&mut eff, project, task, ctx, true);
        eff
    }

    /// `MissionControl` (contract §3.4).
    pub fn control(
        &mut self,
        project: ProjectId,
        mission: TaskId,
        action: MissionAction,
        ctx: &Ctx,
    ) -> Effects {
        let (parent, tasks) = match self.refusal(project, mission) {
            Ok(found) => found,
            Err(reason) => return Effects::error(project, Some(mission), reason),
        };
        let mut eff = Effects::default();
        let phase = Phase::of(parent.status);
        let refuse = |what: &str| Effects::error(project, Some(mission), what.to_string());
        match action {
            MissionAction::ApprovePlan => {
                if phase != Phase::Planning {
                    return refuse("the plan is approved while the mission is planning");
                }
                if self.plan_body(project, mission).trim().is_empty() {
                    return refuse(
                        "this mission's plan is empty — the plan is what the work is approved from",
                    );
                }
                // Open annotation threads only warn (they show on *Plan ready*); they no longer
                // block the gate.
                self.set_phase(&mut eff, project, mission, Phase::Breakdown);
                self.tell_planner(
                    &mut eff,
                    ctx,
                    project,
                    &parent,
                    &tasks,
                    prompts::PLAN_APPROVED.to_string(),
                );
            }
            MissionAction::StartMission => {
                if phase != Phase::Breakdown {
                    return refuse("a mission is started from its breakdown");
                }
                for child in tasks.iter().filter(|t| t.parent == Some(mission)) {
                    if child.status == Status::Backlog {
                        self.move_to(&mut eff, project, child.id, Status::Ready);
                    }
                }
                self.set_phase(&mut eff, project, mission, Phase::Running);
                let settings = settings_of(&parent);
                // A planner the user also assigned as the coordinator stays: it is needed now.
                if let Some(planner) =
                    settings
                        .planner_agent
                        .filter(|a| (ctx.live)(*a))
                        .filter(|a| {
                            settings.driver != Driver::Coordinator
                                || settings.coordinator_agent != Some(*a)
                        })
                {
                    self.stop(&mut eff, project, mission, planner);
                }
                if settings.driver == Driver::Coordinator
                    && let Ok((parent, _)) = self.refusal(project, mission)
                    && !self.launch_coordinator(&mut eff, ctx, project, &parent)
                {
                    eff.replies.push(Reply::Asker(error(
                        project,
                        Some(mission),
                        "no window to start the coordinator in".to_string(),
                    )));
                }
            }
            MissionAction::RedoBreakdown { note } => {
                if phase != Phase::Breakdown {
                    return refuse("the breakdown is redone while the mission is in breakdown");
                }
                // A fresh `Phase` line clears the stale *Tasks drafted*.
                self.event(
                    &mut eff,
                    project,
                    mission,
                    note.trim().to_string(),
                    RunEvent::Phase {
                        to: Phase::Breakdown,
                    },
                );
                self.tell_planner(
                    &mut eff,
                    ctx,
                    project,
                    &parent,
                    &tasks,
                    prompts::redo_breakdown(&note),
                );
            }
            MissionAction::Pause => {
                if phase != Phase::Running {
                    return refuse("only a running mission can be paused");
                }
                self.set_phase(&mut eff, project, mission, Phase::Paused);
            }
            MissionAction::Resume => {
                if phase != Phase::Paused {
                    return refuse("only a paused mission can be resumed");
                }
                self.set_phase(&mut eff, project, mission, Phase::Running);
            }
            MissionAction::Replan { note } => {
                if !matches!(phase, Phase::Running | Phase::Paused | Phase::Review) {
                    return refuse("a mission is replanned once it has started");
                }
                self.replan(&mut eff, ctx, project, &parent, &tasks, &note);
            }
            MissionAction::RejectMission { feedback } => {
                if phase != Phase::Review {
                    return refuse("a mission is rejected from its review");
                }
                self.event(
                    &mut eff,
                    project,
                    mission,
                    feedback.trim().to_string(),
                    RunEvent::Rejected,
                );
                self.replan(&mut eff, ctx, project, &parent, &tasks, &feedback);
            }
            MissionAction::RunAgentReview => {
                if phase != Phase::Review {
                    return refuse("the agent review runs in the mission's review");
                }
                let settings = settings_of(&parent);
                if !self.launch(
                    &mut eff,
                    ctx,
                    project,
                    mission,
                    mission,
                    LaunchRole::MissionReviewer,
                    prompts::mission_reviewer(&parent),
                    settings.worker,
                    None,
                    false,
                ) {
                    return refuse("no window to start the reviewer in");
                }
            }
            MissionAction::Complete => {
                self.stop_all(&mut eff, ctx, project, &parent, &tasks);
                self.set_phase(&mut eff, project, mission, Phase::Done);
            }
            MissionAction::Abandon => {
                self.stop_all(&mut eff, ctx, project, &parent, &tasks);
                for child in tasks.iter().filter(|t| t.parent == Some(mission)) {
                    if !matches!(child.status, Status::Done | Status::Abandoned) {
                        self.move_to(&mut eff, project, child.id, Status::Abandoned);
                    }
                }
                self.set_phase(&mut eff, project, mission, Phase::Abandoned);
            }
            MissionAction::ResumePlanner => {
                if !matches!(phase, Phase::Planning | Phase::Breakdown) {
                    return refuse("the planner is resumed while planning or in breakdown");
                }
                let brief = self.brief(project, &parent, &tasks);
                let prompt = prompts::planner_with_brief(prompts::RESTARTED, &brief);
                self.launch_planner(&mut eff, ctx, project, &parent, prompt, true);
            }
            MissionAction::StartCoordinator => {
                if settings_of(&parent).driver != Driver::Coordinator {
                    return refuse("only a mission driven by a coordinator has one");
                }
                if !matches!(phase, Phase::Running | Phase::Paused | Phase::Review) {
                    return refuse("the coordinator is started once the mission is running");
                }
                if !self.launch_coordinator(&mut eff, ctx, project, &parent) {
                    return refuse("no window to start the coordinator in");
                }
            }
        }
        self.run_into(&mut eff, project, mission, ctx, true);
        eff
    }

    /// Replan and reject-mission: unstarted tasks back to backlog, the mission back to
    /// breakdown, and the planner told why.
    fn replan(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        parent: &TaskRecord,
        tasks: &[TaskRecord],
        note: &str,
    ) {
        for child in tasks.iter().filter(|t| t.parent == Some(parent.id)) {
            if child.status == Status::Ready && child.worker.is_none() {
                self.move_to(eff, project, child.id, Status::Backlog);
            }
        }
        self.set_phase(eff, project, parent.id, Phase::Breakdown);
        self.tell_planner(eff, ctx, project, parent, tasks, prompts::replan(note));
    }

    /// Stop every live agent of the mission.
    fn stop_all(
        &mut self,
        eff: &mut Effects,
        ctx: &Ctx,
        project: ProjectId,
        parent: &TaskRecord,
        tasks: &[TaskRecord],
    ) {
        let no = HashSet::new();
        let world = World {
            parent,
            tasks,
            live: ctx.live,
            in_flight: &no,
            launch_failed: &no,
            definitions: &[],
        };
        for agent in runner::agents(&world) {
            let task = tasks
                .iter()
                .find(|t| t.parent == Some(parent.id) && t.worker == Some(agent))
                .map_or(parent.id, |t| t.id);
            self.stop(eff, project, task, agent);
        }
        self.launches
            .retain(|_, l| !(l.project == project && l.mission == parent.id));
    }

    /// `MissionTask` (contract §3.4) — `task` is the subtask.
    pub fn task_action(
        &mut self,
        project: ProjectId,
        task: TaskId,
        action: MissionTaskAction,
        ctx: &Ctx,
    ) -> Effects {
        let tasks = self.tasks(project);
        let Some(record) = tasks.iter().find(|t| t.id == task).cloned() else {
            return Effects::error(project, Some(task), "no such task".to_string());
        };
        let Some(mission) = record.parent.filter(|p| {
            tasks
                .iter()
                .any(|t| t.id == *p && t.level == Some(Level::Mission))
        }) else {
            return Effects::error(
                project,
                Some(task),
                "that task is not in a mission".to_string(),
            );
        };
        let Some(parent) = tasks.iter().find(|t| t.id == mission).cloned() else {
            return Effects::default();
        };
        if let Some(client) = ctx.client {
            self.note_client(project, mission, client);
        }
        let mut eff = Effects::default();
        let refuse = |what: &str| Effects::error(project, Some(task), what.to_string());
        let definitions = self.definition_ids(project);
        let in_flight = self.sets(project, mission).0.contains(&task);
        let worker_live = record.worker.is_some_and(|a| (ctx.live)(a));

        match action {
            MissionTaskAction::Start | MissionTaskAction::Retry => {
                let retry = matches!(action, MissionTaskAction::Retry);
                if in_flight || worker_live {
                    return refuse("that task already has an agent");
                }
                if is_human(&record, &definitions) {
                    return refuse("that task is a person's — mark it done instead");
                }
                if !retry && record.status != Status::Ready {
                    return refuse("only a ready task can be started");
                }
                if matches!(record.status, Status::Done | Status::Abandoned) {
                    return refuse("that task is closed");
                }
                self.launch_failed.remove(&(project, task));
                let settings = settings_of(&parent);
                let prompt = self.task_prompt(project, &parent, &record, &tasks, retry);
                let definition = runner::definition_for(&record, &settings, &definitions);
                if !self.launch(
                    &mut eff,
                    ctx,
                    project,
                    mission,
                    task,
                    runner::role_for(&record),
                    prompt,
                    definition,
                    None,
                    retry,
                ) {
                    return refuse("no window to start the agent in");
                }
            }
            MissionTaskAction::Confirm => {
                let capped = record.auto_fails >= AUTO_FAIL_CAP;
                if record.status != Status::InReview || !(record.approve || capped) {
                    return refuse("only a task waiting in review can be confirmed");
                }
                self.event(&mut eff, project, task, String::new(), RunEvent::Confirmed);
                self.move_to(&mut eff, project, task, Status::Done);
                self.edit(&mut eff, project, task, |t| {
                    let changed = t.auto_fails != 0;
                    t.auto_fails = 0;
                    changed
                });
                if capped {
                    // *Confirm anyway*: the review that kept failing is closed with it.
                    for review in tasks.iter().filter(|t| {
                        t.review_of == Some(task)
                            && !matches!(t.status, Status::Done | Status::Abandoned)
                    }) {
                        self.move_to(&mut eff, project, review.id, Status::Done);
                    }
                }
            }
            MissionTaskAction::Reject { feedback } => {
                if feedback.trim().is_empty() {
                    return refuse("a rejection needs feedback");
                }
                if matches!(record.status, Status::Done | Status::Abandoned) {
                    return refuse("that task is closed");
                }
                self.one_rule(
                    &mut eff,
                    ctx,
                    project,
                    &record,
                    feedback.trim().to_string(),
                    RunEvent::Rejected,
                    true,
                );
            }
            MissionTaskAction::Done => {
                if !is_human(&record, &definitions) {
                    return refuse("only a task assigned to a person is marked done by hand");
                }
                self.event(&mut eff, project, task, String::new(), RunEvent::HumanDone);
                self.move_to(&mut eff, project, task, Status::Done);
                if let Some(target) = record
                    .review_of
                    .and_then(|of| tasks.iter().find(|t| t.id == of))
                    && target.status == Status::InReview
                    && !target.approve
                {
                    self.move_to(&mut eff, project, target.id, Status::Done);
                }
            }
            MissionTaskAction::Fail { feedback } => {
                if !is_human(&record, &definitions) {
                    return refuse("only a task assigned to a person can be failed by hand");
                }
                let Some(target) = record
                    .review_of
                    .and_then(|of| tasks.iter().find(|t| t.id == of))
                    .cloned()
                else {
                    return refuse("this check reviews no task — mark it done instead");
                };
                if feedback.trim().is_empty() {
                    return refuse("a fail needs feedback");
                }
                self.one_rule(
                    &mut eff,
                    ctx,
                    project,
                    &target,
                    feedback.trim().to_string(),
                    RunEvent::HumanFailed,
                    true,
                );
                if record.status != Status::Ready {
                    self.move_to(&mut eff, project, task, Status::Ready);
                }
            }
            MissionTaskAction::AddReview { human } => {
                let replies =
                    self.work
                        .lock()
                        .create(project, format!("Review: {}", record.title), None);
                let Some(id) = replies.iter().find_map(|r| match r.message() {
                    Message::TaskCreated { task, .. } => Some(task.id),
                    _ => None,
                }) else {
                    eff.replies.extend(replies);
                    return eff;
                };
                Self::spread(&mut eff, replies);
                let replies =
                    self.work
                        .lock()
                        .set_field(project, id, TaskField::Parent(Some(mission)));
                Self::spread(&mut eff, replies);
                self.edit(&mut eff, project, id, |t| {
                    t.review_of = Some(task);
                    t.prerequisites = vec![task];
                    if human {
                        t.assigned_to = Some("human".to_string());
                    }
                    true
                });
                if matches!(
                    Phase::of(parent.status),
                    Phase::Running | Phase::Paused | Phase::Review
                ) {
                    self.move_to(&mut eff, project, id, Status::Ready);
                }
            }
        }
        self.run_into(&mut eff, project, mission, ctx, true);
        eff
    }

    /// Why `caller` may not `start_task` this task now, as far as the listener's thread can tell
    /// — every rule except liveness and the window, which the host checks and reports as an
    /// update. `None` lets the start go.
    pub fn start_refusal(
        &mut self,
        project: ProjectId,
        mission: TaskId,
        task: TaskId,
        caller: Option<AgentId>,
        retry: bool,
    ) -> Option<String> {
        let tasks = self.tasks(project);
        let parent = tasks.iter().find(|t| t.id == mission)?;
        let settings = settings_of(parent);
        if settings.driver != Driver::Coordinator {
            return Some("this mission is not driven by a coordinator".to_string());
        }
        if caller.is_none() || caller != settings.coordinator_agent {
            return Some("only the mission's coordinator starts its tasks".to_string());
        }
        let phase = Phase::of(parent.status);
        if phase != Phase::Running {
            return Some(format!(
                "the mission is {}: tasks are started while it is running",
                phase.label()
            ));
        }
        let Some(record) = tasks
            .iter()
            .find(|t| t.id == task && t.parent == Some(mission))
        else {
            return Some("that task is not in this mission".to_string());
        };
        let definitions = self.definition_ids(project);
        if is_human(record, &definitions) {
            return Some("that task is a person's — the user marks it done".to_string());
        }
        if self.sets(project, mission).0.contains(&task) {
            return Some("that task's agent is starting".to_string());
        }
        match (retry, record.status) {
            (_, Status::Done | Status::Abandoned) => Some("that task is closed".to_string()),
            (false, Status::Ready) if !record.ready(&tasks) => {
                Some("that task still waits on a prerequisite".to_string())
            }
            (false, Status::Ready) => None,
            (true, Status::InProgress | Status::Ready) => None,
            (false, status) => Some(format!(
                "only a ready task can be started; this one is {} — retry a task whose worker \
                 stopped with retry true",
                status.label()
            )),
            (true, status) => Some(format!(
                "only a task in progress whose worker stopped can be retried; this one is {}",
                status.label()
            )),
        }
    }

    /// `kubiq-mission`'s `start_task`, said into the host's inbox as `MissionTask` — the
    /// coordinator's ▶. Only a coordinator-driven mission that is running takes it; and because
    /// the tool answered before the host decided, a refusal is not an error to nobody but an
    /// update in the coordinator's inbox.
    pub fn coordinator_task_action(
        &mut self,
        project: ProjectId,
        task: TaskId,
        action: MissionTaskAction,
        ctx: &Ctx,
    ) -> Effects {
        let tasks = self.tasks(project);
        let Some(mission) = mission_in(&tasks, task).filter(|m| *m != task) else {
            return Effects::default();
        };
        let (Some(parent), Some(record)) = (
            tasks.iter().find(|t| t.id == mission),
            tasks.iter().find(|t| t.id == task),
        ) else {
            return Effects::default();
        };
        let mut eff = if settings_of(parent).driver != Driver::Coordinator
            || Phase::of(parent.status) != Phase::Running
        {
            Effects::error(
                project,
                Some(task),
                "the mission is not running under a coordinator".to_string(),
            )
        } else {
            self.task_action(project, task, action, ctx)
        };
        let remote = self.remote.of(project);
        let mut refusals = Vec::new();
        eff.replies.retain(|reply| match reply.message() {
            Message::MissionError { error, .. } => {
                refusals.push(prompts::refused_line(record, error, &remote));
                false
            }
            _ => true,
        });
        self.post(&mut eff, project, mission, refusals, Origin::Runner);
        eff
    }

    /// `AddGuidance`: appended to `guidance.md` as a person's save, a `Guidance` line on the
    /// parent, and — when asked — a turn for every live worker.
    pub fn guidance(
        &mut self,
        project: ProjectId,
        mission: TaskId,
        text: String,
        send_to_running: bool,
        ctx: &Ctx,
    ) -> Effects {
        let (_, tasks) = match self.refusal(project, mission) {
            Ok(found) => found,
            Err(reason) => return Effects::error(project, Some(mission), reason),
        };
        let text = text.trim().to_string();
        if text.is_empty() {
            return Effects::error(
                project,
                Some(mission),
                "guidance needs some text".to_string(),
            );
        }
        let mut eff = Effects::default();
        let target = Target::MissionDoc {
            project,
            task: mission,
            name: GUIDANCE.to_string(),
        };
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M");
        let replies = {
            let mut plans = self.plans.lock();
            let current = plans.body(&target).unwrap_or_default();
            let head = if current.trim().is_empty() {
                "# Guidance".to_string()
            } else {
                current.trim_end().to_string()
            };
            plans.save(
                &target,
                format!("{head}\n\n### {stamp}\n{text}\n"),
                &Saver::human(),
                None,
            )
        };
        Self::spread(&mut eff, replies);
        self.event(
            &mut eff,
            project,
            mission,
            text.clone(),
            RunEvent::Guidance {
                sent_to_running: send_to_running,
            },
        );
        if send_to_running {
            for child in tasks.iter().filter(|t| {
                t.parent == Some(mission)
                    && matches!(t.status, Status::InProgress | Status::InReview)
            }) {
                if let Some(agent) = child.worker.filter(|a| (ctx.live)(*a)) {
                    eff.mail.push(Notice {
                        project,
                        mission,
                        to: agent,
                        text: prompts::guidance(&text),
                        from: Origin::User,
                    });
                }
            }
        }
        self.run_into(&mut eff, project, mission, ctx, true);
        eff
    }

    /// How a launch went (contract §3.3, 3).
    pub fn launched(
        &mut self,
        project: ProjectId,
        mission: TaskId,
        id: LaunchId,
        outcome: LaunchOutcome,
        ctx: &Ctx,
    ) -> Effects {
        let mut eff = Effects::default();
        // An agent nobody is waiting for any more — a launch dropped by a Complete, an Abandon or
        // a closed window — is stopped rather than left loaded with nothing to do.
        let orphan = |eff: &mut Effects| {
            if let LaunchOutcome::Launched(agent) = &outcome {
                eff.unload.push(*agent);
            }
        };
        let Some(launch) = self.launches.remove(&id) else {
            orphan(&mut eff);
            return eff;
        };
        if launch.project != project || launch.mission != mission {
            tracing::warn!(%project, %mission, "a launch answered for another mission");
            orphan(&mut eff);
            return eff;
        }
        // Never reopen what moved on while a workspace was being made: a task back in backlog or
        // closed, or a mission that is over.
        let tasks = self.tasks(project);
        let status = |id: TaskId| tasks.iter().find(|t| t.id == id).map(|t| t.status);
        let stale = match launch.role {
            LaunchRole::Worker | LaunchRole::Reviewer => !matches!(
                status(launch.task),
                Some(Status::Ready | Status::InProgress | Status::InReview | Status::Blocked)
            ),
            LaunchRole::Planner | LaunchRole::Coordinator | LaunchRole::MissionReviewer => {
                matches!(
                    status(mission),
                    None | Some(Status::Done | Status::Abandoned)
                )
            }
        };
        if stale {
            if let LaunchOutcome::Launched(agent) = &outcome {
                self.stop(&mut eff, project, launch.task, *agent);
            }
            self.run_into(&mut eff, project, mission, ctx, true);
            return eff;
        }
        match outcome {
            LaunchOutcome::Launched(agent) => {
                match launch.role {
                    LaunchRole::Planner => self.edit(&mut eff, project, mission, |t| {
                        let mut settings = settings_of(t);
                        settings.planner_agent = Some(agent);
                        t.mission = Some(settings);
                        true
                    }),
                    LaunchRole::Coordinator => {
                        let before = tasks
                            .iter()
                            .find(|t| t.id == mission)
                            .and_then(|t| settings_of(t).coordinator_agent);
                        if let Some(old) = before.filter(|old| *old != agent) {
                            eff.handovers.push((old, agent));
                        }
                        self.edit(&mut eff, project, mission, |t| {
                            let mut settings = settings_of(t);
                            settings.coordinator_agent = Some(agent);
                            t.mission = Some(settings);
                            true
                        });
                        let unheard = self.unheard.remove(&(project, mission));
                        eff.mail
                            .extend(unheard.into_iter().flatten().map(|text| Notice {
                                project,
                                mission,
                                to: agent,
                                text,
                                from: Origin::Runner,
                            }));
                    }
                    LaunchRole::MissionReviewer => {}
                    LaunchRole::Worker | LaunchRole::Reviewer => {
                        // A retry replaces the worker that is gone, and its mail with it.
                        let before = tasks.iter().find(|t| t.id == launch.task);
                        eff.forget
                            .extend(before.and_then(|t| t.worker).filter(|it| *it != agent));
                        self.edit(&mut eff, project, launch.task, |t| {
                            t.worker = Some(agent);
                            true
                        });
                        self.move_to(&mut eff, project, launch.task, Status::InProgress);
                    }
                }
                self.event(
                    &mut eff,
                    project,
                    launch.task,
                    String::new(),
                    RunEvent::Spawned {
                        agent,
                        role: launch.role,
                        retry: launch.retry,
                    },
                );
            }
            LaunchOutcome::Failed(reason) => {
                // A worker the coordinator asked for that could not start is the coordinator's
                // to hear about; its own failed launch keeps the inbox for Start coordinator.
                if matches!(launch.role, LaunchRole::Worker | LaunchRole::Reviewer)
                    && let Some(record) = tasks.iter().find(|t| t.id == launch.task)
                {
                    let line =
                        prompts::launch_failed_line(record, &reason, &self.remote.of(project));
                    self.post(&mut eff, project, mission, vec![line], Origin::Runner);
                }
                self.event(
                    &mut eff,
                    project,
                    launch.task,
                    reason,
                    RunEvent::LaunchFailed,
                );
                self.launch_failed.insert((project, launch.task));
            }
        }
        self.run_into(&mut eff, project, mission, ctx, true);
        eff
    }

    /// The planner's `request_phase` (MCP): a `PhaseRequested` line on the parent. Never moves
    /// the phase. Returns the board's replies for the caller to broadcast.
    pub fn request_phase(
        &self,
        project: ProjectId,
        mission: TaskId,
        to: Phase,
        summary: String,
    ) -> Result<Vec<Reply>, String> {
        let (parent, _) = self.refusal(project, mission)?;
        let now = Phase::of(parent.status);
        match (now, to) {
            (Phase::Planning, Phase::Breakdown) | (Phase::Breakdown, Phase::Running) => {}
            _ => {
                return Err(format!(
                    "the mission is in {}: ask for 'breakdown' while planning, or 'running' in breakdown",
                    now.label()
                ));
            }
        }
        let summary = summary.trim().to_string();
        let replies = self.work.lock().add_event(
            project,
            mission,
            summary.clone(),
            RunEvent::PhaseRequested { to, summary },
        );
        self.voice.say(Message::MissionSchedule {
            project_id: project,
            task_id: mission,
        });
        Ok(replies)
    }

    /// `LoadHistory`: the mission's timeline, computed — the parent's and the subtasks' comments
    /// and the plan's revision log, newest first.
    pub fn history(&self, project: ProjectId, mission: TaskId) -> Vec<Reply> {
        let (parent, tasks) = match self.refusal(project, mission) {
            Ok(found) => found,
            Err(reason) => return vec![Reply::Asker(error(project, Some(mission), reason))],
        };
        let mut entries: Vec<HistoryEntry> = Vec::new();
        for task in
            std::iter::once(&parent).chain(tasks.iter().filter(|t| t.parent == Some(mission)))
        {
            let child = task.id != mission;
            for comment in &task.comments {
                let (kind, agent, line) = describe(comment);
                let text = if child {
                    format!("{}: {line}", prompts::name(task))
                } else {
                    line
                };
                entries.push(HistoryEntry {
                    at: comment.created_at,
                    kind,
                    task: Some(task.id),
                    agent,
                    plan_revision: None,
                    text,
                });
            }
        }
        if let Some(sidecar) = self
            .plan_store
            .load_sidecar(project, mission)
            .ok()
            .flatten()
        {
            for revision in &sidecar.history {
                let who = revision.author.as_deref().unwrap_or("you");
                entries.push(HistoryEntry {
                    at: revision.at,
                    kind: HistoryKind::Plan,
                    task: Some(mission),
                    agent: revision.author.as_deref().and_then(|a| a.parse().ok()),
                    plan_revision: Some(revision.revision),
                    text: format!(
                        "Plan revision {} by {who} (+{} −{} ~{})",
                        revision.revision, revision.added, revision.removed, revision.modified
                    ),
                });
            }
        }
        entries.sort_by_key(|b| std::cmp::Reverse(b.at));
        vec![Reply::Asker(Message::MissionHistory {
            project_id: project,
            task_id: mission,
            entries,
        })]
    }
}

/// The mission `task` belongs to, in a task list.
fn mission_in(tasks: &[TaskRecord], task: TaskId) -> Option<TaskId> {
    let record = tasks.iter().find(|t| t.id == task)?;
    if record.level == Some(Level::Mission) {
        return Some(record.id);
    }
    let parent = record.parent?;
    tasks
        .iter()
        .find(|t| t.id == parent && t.level == Some(Level::Mission))
        .map(|t| t.id)
}

fn trimmed(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// One comment as a history line: its kind, the agent it names, and the sentence.
fn describe(comment: &kubiq_proto::work::Comment) -> (HistoryKind, Option<AgentId>, String) {
    let text = comment.text.trim();
    let with = |head: &str| {
        if text.is_empty() {
            head.to_string()
        } else {
            format!("{head}: {text}")
        }
    };
    let role = |role: LaunchRole| match role {
        LaunchRole::Planner => "planner",
        LaunchRole::Coordinator => "coordinator",
        LaunchRole::Worker => "worker",
        LaunchRole::Reviewer => "reviewer",
        LaunchRole::MissionReviewer => "mission reviewer",
    };
    match &comment.event {
        None => (HistoryKind::Comment, None, with(&comment.signature())),
        Some(event) => match event {
            RunEvent::Phase { to } => (
                HistoryKind::Phase,
                None,
                with(&format!("Phase → {}", to.label())),
            ),
            RunEvent::PhaseRequested { to, .. } => (
                HistoryKind::Phase,
                None,
                with(&format!("Planner asked for {}", to.label())),
            ),
            RunEvent::Spawned {
                agent,
                role: r,
                retry,
            } => (
                HistoryKind::Agent,
                Some(*agent),
                format!(
                    "Started the {}{}",
                    role(*r),
                    if *retry { " (retry)" } else { "" }
                ),
            ),
            RunEvent::Finished { agent } => (
                HistoryKind::Agent,
                *agent,
                "Finished — in review".to_string(),
            ),
            RunEvent::Gone { agent } => {
                (HistoryKind::Agent, Some(*agent), "Worker gone".to_string())
            }
            RunEvent::Stopped { agent } => (
                HistoryKind::Agent,
                Some(*agent),
                "Agent stopped".to_string(),
            ),
            RunEvent::LaunchFailed => (HistoryKind::Agent, None, with("Launch failed")),
            RunEvent::Confirmed => (HistoryKind::Review, None, "Confirmed".to_string()),
            RunEvent::HumanDone => (HistoryKind::Review, None, "Checked and done".to_string()),
            RunEvent::ReviewVerdict { pass: true } => {
                (HistoryKind::Review, None, with("Review passed"))
            }
            RunEvent::ReviewVerdict { pass: false } => {
                (HistoryKind::Feedback, None, with("Review failed"))
            }
            RunEvent::Rejected => (HistoryKind::Feedback, None, with("Rejected")),
            RunEvent::HumanFailed => (HistoryKind::Feedback, None, with("Failed")),
            RunEvent::Guidance { .. } => (HistoryKind::Guidance, None, with("Guidance")),
            RunEvent::Moved { from, to } => (
                HistoryKind::Status,
                None,
                format!("{} → {}", from.label(), to.label()),
            ),
        },
    }
}

/// The family's one failure message.
fn error(project: ProjectId, task: Option<TaskId>, error: String) -> Message {
    Message::MissionError {
        project_id: project,
        task_id: task,
        error,
    }
}
