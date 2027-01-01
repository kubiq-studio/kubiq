//! Notebooks: the host owns every open `.ipynb` and the kernel behind it.
//!
//! One worker thread on [`crate::watch`]'s shape — the coordinator hands it a [`Job`] and returns —
//! holds one [`kubiq_notebook::Notebook`] per (project, path), read with no size cap, and at most
//! one kernel for it ([`kernel`]). Every window showing the path, and every agent working on it
//! through `kubiq-notebook` ([`crate::mcp`]), works on that one document: an edit from any of them
//! reaches every window as one `NotebookEvent::Changed`, and lands on the notebook's undo stack
//! with its origin.
//!
//! **The worker never waits.** A kernel start (seconds; minutes when uv fetches `ipykernel`), an
//! environment resolve (it runs `python` and `uv`), a shutdown's grace period and an install all
//! run on threads of their own and report back on [`Internal`]. Kernel output arrives from the
//! socket reader threads as [`kernel::Tagged`] events and is applied in batches: everything that
//! has arrived is drained before the touched cells are sent, so a chatty cell costs one message
//! per batch, not one per line.
//!
//! **The file.** Saved the way Jupyter writes it (`kubiq_notebook::nbformat`), atomically, keeping
//! its mode. Checked for outside changes once a second: a clean document re-reads and matches its
//! cells by id; a dirty one raises `Conflict` and keeps the person's edits. A save compares the
//! file's bytes with the ones last read or written first, and overwrites another version only when
//! the person says so.
//!
//! **Where the kernel is** ([`Target`]): a process of this machine, or a kernel of a Jupyter Server
//! that a person listed ([`server`]). A server and its token are in memory only, and only a window
//! can name one.
//!
//! **The bound agent** is told at once about its own runs, the approvals and the questions. A
//! person's runs and edits are news ([`news`]): queued, or sent as they happen.
//!
//! **Agents run code under a policy** ([`RunPolicy`]), kept per notebook in the project's `local/`
//! data. `Ask` turns a run into a question in the notebook's header; `Allow` runs it; `Deny`
//! refuses. "Allow for this session" lasts until the kernel restarts.

pub mod kernel;
mod news;
#[cfg(feature = "jupyter-server")]
mod server;
#[cfg(not(feature = "jupyter-server"))]
#[path = "server_none.rs"]
mod server;
mod zmtp;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use kubiq_cells::DocEvent;
use kubiq_notebook::digest;
use kubiq_notebook::doc::Change;
use kubiq_notebook::env::Candidate;
use kubiq_notebook::json::{self as njson, Json};
use kubiq_notebook::nbformat::{Cell, output_from_message};
use kubiq_notebook::output;
use kubiq_notebook::widgets::{self, Widgets};
use kubiq_notebook::wire::JupyterMessage;
use kubiq_notebook::{CellKind, CellOp, Notebook, Origin};
use kubiq_proto::bus::{ClientId, Mailbox, Voice};
use kubiq_proto::ids::{NotebookRunId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{
    EnvAction, KernelChoice, KernelSpec, KernelState, NotebookEvent, NotebookRequest, RunPolicy,
    RunRange, RunStatus, ServerKernel, WidgetChange,
};
use kubiq_proto::work::AgentId;
use serde_json::{Value, json};

use crate::env_resolver::{self, MachineProbe};
use crate::store::project_dir::ProjectDirs;
use kernel::{Channel, Kernel, KernelEvent, Launch, Tagged};
use news::{News, Outline};
use server::Api;

/// The answer to a yes that is about something else now.
const CHANGED: &str =
    "Not run: the notebook or its kernel changed after the dialog opened. Call the tool again";
/// How often open files are checked for outside changes.
const TICK: Duration = Duration::from_secs(1);
/// The policy file's name in a project's `local/` directory.
const POLICY_FILE: &str = "notebook-policy.json";
/// The notebooks whose news goes to the bound agent as it happens, beside it.
const NOTIFY_FILE: &str = "notebook-notify.json";
/// Kernel events applied before the touched cells are sent.
const BATCH: usize = 256;
/// The longest an environment action (an install) may run.
const ENV_TIMEOUT: Duration = Duration::from_secs(600);

type Key = (ProjectId, String);

/// What an agent's tool asks. Answered on `reply` with the tool's JSON result or an error sentence.
pub enum AgentCall {
    List,
    Read {
        path: String,
        full: bool,
        cells: Option<Vec<String>>,
    },
    /// One output of a cell, whole, by its number from 1.
    Output {
        path: String,
        cell: String,
        number: usize,
    },
    Edit {
        path: String,
        ops: Vec<CellOp>,
    },
    Run {
        path: String,
        cells: Vec<String>,
    },
    /// Whether these runs have all ended; their cells' views when they have.
    Runs {
        path: String,
        runs: Vec<NotebookRunId>,
    },
    Kernel {
        path: String,
        action: String,
    },
    /// For a space: what a dialog shows before cells run, or before the kernel stops or restarts. It
    /// needs a kernel that runs, because a script can change the project that a new one starts from.
    Show {
        path: String,
        cells: Vec<String>,
    },
    /// For a space, after the user said yes: run these cells with these sources on this kernel, or
    /// nothing.
    RunShown {
        path: String,
        kernel: u64,
        shown: Vec<(String, String)>,
    },
    /// The same for `interrupt` and `restart`.
    KernelShown {
        path: String,
        kernel: u64,
        action: String,
    },
}

/// One thing the worker is asked to do.
pub enum Job {
    Request {
        client: ClientId,
        asker: Mailbox,
        project_id: ProjectId,
        root: PathBuf,
        path: String,
        request: NotebookRequest,
    },
    Agent {
        project_id: ProjectId,
        root: PathBuf,
        agent: String,
        call: AgentCall,
        reply: flume::Sender<Result<Value, String>>,
    },
    ClientGone(ClientId),
    /// A rename or a move of a file or a folder was asked for, `from` -> `to`, by project path. A
    /// notebook follows it once the file is there ([`Worker::follow`]).
    Moved {
        project_id: ProjectId,
        from: String,
        to: String,
    },
    /// The answer to an agent's armed run gate (`Message::ArmCellGate`). By run and not by path: the
    /// notebook can have moved since.
    Decide {
        project_id: ProjectId,
        run: NotebookRunId,
        allow: bool,
        session: bool,
    },
}

/// The gate dialog's options; the coordinator reads the chosen label back.
pub const GATE_ALLOW: &str = "Allow";
pub const GATE_SESSION: &str = "Allow for this session";
pub const GATE_DENY: &str = "Deny";

/// What the worker's own threads report.
// One message in flight per kernel start, so the size gap costs nothing.
#[allow(clippy::large_enum_variant)]
enum Internal {
    Started {
        key: Key,
        generation: u64,
        label: String,
        candidates: Vec<Candidate>,
        result: Result<(Kernel, Target), String>,
    },
    Listed {
        key: Key,
        asker: Mailbox,
        api: Arc<Api>,
        result: Result<Vec<ServerKernel>, String>,
    },
    Resolved {
        key: Key,
        candidates: Vec<Candidate>,
        asker: Mailbox,
    },
    EnvDone {
        key: Key,
        asker: Mailbox,
        ok: bool,
        log: String,
    },
}

/// The handle the coordinator (and the MCP listener) holds. Cloning shares the worker; dropping
/// every clone ends it, and its kernels with it.
#[derive(Clone)]
pub struct Notebooks {
    jobs: flume::Sender<Job>,
}

impl Notebooks {
    /// Start the worker over the config root. `everyone` is where a change is announced.
    pub fn start(config_root: PathBuf, everyone: Mailbox, voice: Voice) -> Self {
        let (jobs, inbox) = flume::unbounded::<Job>();
        let runtime = config_root.join("runtime").join("kernels");
        kernel::sweep(&runtime);
        let spawned = std::thread::Builder::new()
            .name("kubiq-notebook".to_string())
            .spawn(move || Worker::new(config_root, runtime, everyone, voice).run(inbox));
        if let Err(error) = spawned {
            tracing::error!("the notebook worker could not start: {error}");
        }
        Self { jobs }
    }

    pub fn submit(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Ask on behalf of an agent and wait for the answer, at most `timeout`.
    pub fn ask(
        &self,
        project_id: ProjectId,
        root: PathBuf,
        agent: String,
        call: AgentCall,
        timeout: Duration,
    ) -> Result<Value, String> {
        let (reply, answer) = flume::bounded(1);
        self.jobs
            .send(Job::Agent {
                project_id,
                root,
                agent,
                call,
                reply,
            })
            .map_err(|_| "the notebook worker is not running".to_string())?;
        answer
            .recv_timeout(timeout)
            .map_err(|_| "the notebook worker did not answer".to_string())?
    }
}

/// What a start starts, and a restart starts again.
#[derive(Clone)]
enum Target {
    Local(KernelSpec),
    Server { api: Arc<Api>, kernel: ServerKernel },
}

impl Target {
    fn language(&self) -> &str {
        match self {
            Target::Local(spec) => &spec.language,
            Target::Server { kernel, .. } => &kernel.language,
        }
    }

    /// What runs, for the dialog of a space.
    fn program(&self) -> String {
        match self {
            Target::Local(spec) => spec.argv.join(" "),
            Target::Server { api, kernel } => {
                format!("{} on the Jupyter Server {}", kernel.name, api.url())
            }
        }
    }
}

struct Run {
    run: NotebookRunId,
    cell: String,
    origin: Origin,
    /// The source a person approved, for an agent's run: run only if the cell still holds it.
    expected: Option<String>,
    /// The generation of the kernel that the user of a space saw. Another kernel does not run it.
    kernel: Option<u64>,
}

/// The open stdin question of a run.
struct Input {
    /// The header of the kernel's request, which the answer names.
    parent: Json,
    prompt: String,
    password: bool,
}

struct Current {
    run: NotebookRunId,
    origin: Origin,
    cell: String,
    msg_id: String,
    count: Option<i64>,
    status: RunStatus,
    idle: bool,
    replied: bool,
    clear_wait: bool,
    input: Option<Input>,
    /// An interrupt was sent for this run: an error after it is the interrupt's.
    interrupted: bool,
}

impl Current {
    fn input_request(&self) -> Option<NotebookEvent> {
        let input = self.input.as_ref()?;
        Some(NotebookEvent::InputRequest {
            run: self.run,
            cell: self.cell.clone(),
            prompt: input.prompt.clone(),
            password: input.password,
        })
    }
}

impl Run {
    fn by_a_person(cell: String) -> Run {
        Run {
            run: NotebookRunId::generate(),
            cell,
            origin: Origin::Human,
            expected: None,
            kernel: None,
        }
    }
}

struct Pending {
    run: NotebookRunId,
    agent: String,
    cells: Vec<String>,
    /// What the question showed: each cell and its source when the agent asked. An approval
    /// covers exactly these sources.
    shown: Vec<(String, String)>,
}

struct Doc {
    project_id: ProjectId,
    rel: String,
    abs: PathBuf,
    root: PathBuf,
    nb: Notebook,
    views: HashSet<ClientId>,
    disk: Option<(SystemTime, u64)>,
    /// The digest of the file's bytes as the host last read or wrote them; `None`: no file.
    accepted: Option<[u8; 32]>,
    conflict: bool,
    kernel: Option<Kernel>,
    generation: u64,
    state: KernelState,
    label: Option<String>,
    target: Option<(Target, String)>,
    /// The language of the kernel that runs or ran last.
    language: Option<String>,
    widgets: Widgets,
    candidates: Vec<Candidate>,
    queue: VecDeque<Run>,
    current: Option<Current>,
    pending: Vec<Pending>,
    /// Agents a person let run here "for this session", until the kernel restarts or exits.
    allow_session: HashSet<String>,
    finished: HashMap<NotebookRunId, RunStatus>,
    /// The agent this notebook's events are queued to.
    bound: Option<AgentId>,
    /// Whether the bound agent gets the news as it happens, what waits, and how much of it the
    /// windows know.
    auto_notify: bool,
    news: News,
    told_news: usize,
    /// The policy a notebook with none stored follows (the opening window's preference).
    default_policy: RunPolicy,
}

impl Doc {
    /// The kernel's language, else the file's; lower case.
    fn language(&self) -> Option<String> {
        let known = self.language.clone().or_else(|| self.nb.file.language());
        known.filter(|l| !l.is_empty()).map(|l| l.to_lowercase())
    }

    fn kernel_event(&self) -> NotebookEvent {
        NotebookEvent::Kernel {
            state: self.state.clone(),
            label: self
                .label
                .clone()
                .filter(|_| self.state != KernelState::Off),
            language: self.language(),
        }
    }

    fn comm_msg(&mut self, widget: &str, data: Json) -> Result<(), String> {
        match self.kernel.as_mut() {
            Some(kernel) => kernel.comm_msg(widget, data),
            None => Err("Widget not updated: no kernel runs".into()),
        }
    }

    fn interrupt(&mut self) -> Result<(), String> {
        if let Some(kernel) = self.kernel.as_mut() {
            kernel.interrupt()?;
            if let Some(current) = self.current.as_mut() {
                current.interrupted = true;
            }
        }
        Ok(())
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let md = std::fs::metadata(path).ok()?;
    Some((md.modified().ok()?, md.len()))
}

fn seed() -> u64 {
    u64::from_le_bytes(kernel::random_bytes(8).try_into().unwrap_or([7; 8]))
}

/// `rel` inside `root`, refusing anything that climbs out.
fn inside(root: &Path, rel: &str) -> Result<(String, PathBuf), String> {
    let given = Path::new(rel);
    let rel_path = if given.is_absolute() {
        given
            .strip_prefix(root)
            .map_err(|_| format!("Path outside the project: {rel}"))?
            .to_path_buf()
    } else {
        given.to_path_buf()
    };
    if rel_path
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!("Path outside the project: {rel}"));
    }
    let rel = rel_path.to_string_lossy().replace('\\', "/");
    Ok((rel, root.join(rel_path)))
}

struct Worker {
    dirs: ProjectDirs,
    runtime: PathBuf,
    everyone: Mailbox,
    voice: Voice,
    docs: HashMap<Key, Doc>,
    policies: HashMap<ProjectId, HashMap<String, RunPolicy>>,
    gens: HashMap<u64, Key>,
    next_gen: u64,
    probe: Arc<MachineProbe>,
    /// Projects whose own interpreters a person allowed to be run ("Detect kernels"), for this run
    /// of the host.
    consent: HashSet<ProjectId>,
    /// The Jupyter Servers that were listed, by address, each with its token and its kernels. Kept
    /// in memory only.
    servers: HashMap<String, (Arc<Api>, Vec<ServerKernel>)>,
    /// Each window's copied cells.
    clipboards: HashMap<ClientId, Vec<Cell>>,
    /// Where an open notebook was asked to move to, by its new key, until it is opened there.
    moves: HashMap<Key, Key>,
    events_tx: flume::Sender<Tagged>,
    events: flume::Receiver<Tagged>,
    internal_tx: flume::Sender<Internal>,
    internal: flume::Receiver<Internal>,
    touched: HashMap<Key, HashSet<String>>,
}

// Same reason as `Internal`: a wake is built and matched at once, never stored.
#[allow(clippy::large_enum_variant)]
enum Wake {
    Job(Result<Job, flume::RecvError>),
    Event(Tagged),
    Internal(Internal),
    Tick,
}

impl Worker {
    fn new(config_root: PathBuf, runtime: PathBuf, everyone: Mailbox, voice: Voice) -> Self {
        let (events_tx, events) = flume::unbounded();
        let (internal_tx, internal) = flume::unbounded();
        Worker {
            dirs: ProjectDirs::new(config_root),
            runtime,
            everyone,
            voice,
            docs: HashMap::new(),
            policies: HashMap::new(),
            gens: HashMap::new(),
            next_gen: 1,
            probe: Arc::new(MachineProbe::new()),
            consent: HashSet::new(),
            servers: HashMap::new(),
            clipboards: HashMap::new(),
            moves: HashMap::new(),
            events_tx,
            events,
            internal_tx,
            internal,
            touched: HashMap::new(),
        }
    }

    fn run(mut self, inbox: flume::Receiver<Job>) {
        let mut ticked = Instant::now();
        loop {
            let wake = flume::Selector::new()
                .recv(&inbox, Wake::Job)
                .recv(&self.events, |e| e.map_or(Wake::Tick, Wake::Event))
                .recv(&self.internal, |e| e.map_or(Wake::Tick, Wake::Internal))
                .wait_timeout(TICK)
                .unwrap_or(Wake::Tick);
            match wake {
                Wake::Job(Ok(job)) => self.job(job),
                Wake::Job(Err(_)) => break,
                Wake::Event(event) => {
                    self.kernel_event(event);
                    for _ in 0..BATCH {
                        match self.events.try_recv() {
                            Ok(event) => self.kernel_event(event),
                            Err(_) => break,
                        }
                    }
                }
                Wake::Internal(internal) => self.internal(internal),
                Wake::Tick => {}
            }
            // By the clock, not by an idle wait: a kernel that prints all the time leaves none.
            if ticked.elapsed() >= TICK {
                self.check_disk();
                self.settle();
                ticked = Instant::now();
            }
            self.flush();
        }
        // The host is going: no kernel outlives it.
        for (_, doc) in self.docs.drain() {
            if let Some(kernel) = doc.kernel {
                kernel.shutdown();
            }
        }
    }

    // ── sending ─────────────────────────────────────────────────────────────────────────────

    fn message(key: &Key, event: NotebookEvent) -> Message {
        Message::NotebookEvent {
            project_id: key.0,
            path: key.1.clone(),
            event: Box::new(event),
        }
    }

    fn tell(&self, key: &Key, event: NotebookEvent) {
        self.everyone.send(Self::message(key, event));
    }

    fn tell_all(&self, key: &Key, events: impl IntoIterator<Item = NotebookEvent>) {
        for event in events {
            self.tell(key, event);
        }
    }

    /// Queue `text` to the agent bound to the notebook, through the coordinator's doc queue.
    fn tell_agent(&self, key: &Key, text: String) {
        let Some(agent) = self.docs.get(key).and_then(|d| d.bound) else {
            return;
        };
        self.voice.say(Message::QueueDocEvent {
            project_id: key.0,
            agent_id: agent,
            event: DocEvent {
                doc: key.1.clone(),
                server: "kubiq-notebook".into(),
                text,
            },
        });
    }

    fn touch(&mut self, key: &Key, cell: &str) {
        self.touched
            .entry(key.clone())
            .or_default()
            .insert(cell.to_string());
    }

    /// Send what kernel output and widgets changed since the last flush.
    fn flush(&mut self) {
        let mut moved = Vec::new();
        for (key, doc) in &mut self.docs {
            if std::mem::take(&mut doc.widgets.refused) > 0 {
                tracing::warn!("a widget of {} is too large and was not kept", key.1);
            }
            for (widget, change) in doc.widgets.take_changes() {
                moved.push((key.clone(), widget_event(widget, change)));
            }
        }
        for (key, event) in moved {
            self.tell(&key, event);
        }
        for (key, cells) in std::mem::take(&mut self.touched) {
            if let Some(doc) = self.docs.get(&key) {
                let change = Change {
                    cells: cells.into_iter().collect(),
                    order: false,
                };
                let event = changed(doc, &change, Origin::Human);
                self.tell(&key, event);
            }
        }
    }

    // ── documents ───────────────────────────────────────────────────────────────────────────

    fn open(&mut self, project_id: ProjectId, root: &Path, path: &str) -> Result<Key, String> {
        let (rel, abs) = inside(root, path)?;
        let key = (project_id, rel.clone());
        if self.docs.contains_key(&key) {
            return Ok(key);
        }
        if let Some(from) = self.moves.remove(&key)
            && self.follow(&from, &key, &abs)
        {
            return Ok(key);
        }
        let disk = stamp(&abs);
        let mut accepted = None;
        let nb = match std::fs::read(&abs) {
            Ok(bytes) => {
                accepted = Some(digest(&bytes));
                let text = String::from_utf8(bytes)
                    .map_err(|_| format!("Notebook not read: {rel}: not UTF-8"))?;
                Notebook::parse(&text, seed())
                    .map_err(|e| format!("Notebook not read: {rel}: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Notebook::new_empty(seed()),
            Err(e) => return Err(format!("Notebook not read: {rel}: {e}")),
        };
        let auto_notify = self
            .kept::<bool>(project_id, NOTIFY_FILE)
            .get(&rel)
            .copied()
            .unwrap_or_default();
        self.docs.insert(
            key.clone(),
            Doc {
                project_id,
                rel,
                disk,
                accepted,
                abs,
                root: root.to_path_buf(),
                nb,
                views: HashSet::new(),
                conflict: false,
                kernel: None,
                generation: 0,
                state: KernelState::Off,
                label: None,
                target: None,
                language: None,
                widgets: Widgets::default(),
                candidates: Vec::new(),
                queue: VecDeque::new(),
                current: None,
                pending: Vec::new(),
                allow_session: HashSet::new(),
                finished: HashMap::new(),
                bound: None,
                auto_notify,
                news: News::default(),
                told_news: 0,
                default_policy: RunPolicy::Ask,
            },
        );
        Ok(key)
    }

    /// Take the open document of `from` to `to`, whose file is `abs`: its unsaved edits, its undo
    /// steps, its kernel and the choices kept for it. Only when the file did move, which the bytes
    /// at the new place show: the one who asked for the move does not tell the worker how it went.
    fn follow(&mut self, from: &Key, to: &Key, abs: &Path) -> bool {
        let moved = self.docs.get(from).is_some_and(|doc| {
            let found = std::fs::read(abs).ok().map(|bytes| digest(&bytes));
            // In a conflict the bytes are another version, and the time and the length tell.
            let same = found == doc.accepted || (doc.conflict && stamp(abs) == doc.disk);
            // Some disks find a file under its old name after a change of case.
            let gone = !doc.abs.exists() || from.1.to_lowercase() == to.1.to_lowercase();
            found.is_some() && same && gone
        });
        if !moved {
            return false;
        }
        self.flush();
        let policy = self.policy(from);
        let Some(mut doc) = self.docs.remove(from) else {
            return false;
        };
        doc.rel = to.1.clone();
        doc.abs = abs.to_path_buf();
        doc.disk = stamp(abs);
        for key in self.gens.values_mut().filter(|key| *key == from) {
            *key = to.clone();
        }
        let auto = doc.auto_notify;
        self.docs.insert(to.clone(), doc);
        self.set_policy(to, policy);
        let mut kept = self.kept(to.0, NOTIFY_FILE);
        if kept.insert(to.1.clone(), auto) != Some(auto)
            && let Err(error) = self.keep(to.0, NOTIFY_FILE, &kept)
        {
            tracing::warn!("the notebook setting was not saved: {error}");
        }
        true
    }

    /// One of the project's per-notebook choices, by path.
    fn kept<T: serde::de::DeserializeOwned>(
        &self,
        project: ProjectId,
        file: &str,
    ) -> HashMap<String, T> {
        let file = self.dirs.data(project).local().join(file);
        std::fs::read_to_string(file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn keep<T: serde::Serialize>(
        &self,
        project: ProjectId,
        file: &str,
        choices: &HashMap<String, T>,
    ) -> Result<(), String> {
        let file = self.dirs.data(project).local().join(file);
        let text = serde_json::to_string_pretty(choices).unwrap_or_default();
        crate::atomic::write_atomic(&file, text.as_bytes()).map_err(|e| e.to_string())
    }

    fn policy(&mut self, key: &Key) -> RunPolicy {
        let fallback = self
            .docs
            .get(key)
            .map(|d| d.default_policy)
            .unwrap_or_default();
        if !self.policies.contains_key(&key.0) {
            let kept = self.kept(key.0, POLICY_FILE);
            self.policies.insert(key.0, kept);
        }
        self.policies[&key.0]
            .get(&key.1)
            .copied()
            .unwrap_or(fallback)
    }

    fn set_policy(&mut self, key: &Key, policy: RunPolicy) {
        self.policy(key);
        let map = self.policies.entry(key.0).or_default();
        map.insert(key.1.clone(), policy);
        if let Err(error) = self.keep(key.0, POLICY_FILE, &self.policies[&key.0]) {
            tracing::warn!("the notebook policy was not saved: {error}");
        }
        self.tell(key, NotebookEvent::Policy { policy });
    }

    fn save(&mut self, key: &Key, strip_outputs: bool, overwrite: bool) -> Result<(), String> {
        let doc = self.docs.get_mut(key).ok_or("Notebook not open")?;
        let text = if strip_outputs {
            doc.nb.serialize_without_outputs()
        } else {
            doc.nb.serialize()
        };
        let failed = |rel: &str, e: std::io::Error| format!("Notebook not saved: {rel}: {e}");
        if !overwrite {
            // The bytes, not the time and the length: an edit can keep both.
            match std::fs::read(&doc.abs) {
                Ok(bytes) if doc.accepted != Some(digest(&bytes)) && bytes != text.as_bytes() => {
                    doc.conflict = true;
                    self.tell(key, NotebookEvent::Conflict);
                    return Ok(());
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(failed(&doc.rel, e)),
            }
        }
        let mode = std::fs::metadata(&doc.abs).ok().map(|m| m.permissions());
        crate::atomic::write_atomic_with(&doc.abs, text.as_bytes(), mode)
            .map_err(|e| failed(&doc.rel, e))?;
        doc.nb.mark_saved();
        doc.disk = stamp(&doc.abs);
        doc.accepted = Some(digest(text.as_bytes()));
        doc.conflict = false;
        let rev = doc.nb.rev;
        self.tell(key, NotebookEvent::Saved { rev });
        Ok(())
    }

    /// Take the file on disk, whatever the document holds.
    fn reload(&mut self, key: &Key) -> Result<(), String> {
        let doc = self.docs.get_mut(key).ok_or("Notebook not open")?;
        let failed = |why: String| format!("Notebook not reloaded: {}: {why}", key.1);
        let disk = stamp(&doc.abs);
        let bytes = std::fs::read(&doc.abs).map_err(|e| failed(e.to_string()))?;
        let accepted = digest(&bytes);
        let text = String::from_utf8(bytes).map_err(|_| failed("not UTF-8".into()))?;
        let fresh = Notebook::parse(&text, seed()).map_err(|e| failed(e.to_string()))?;
        let change = doc.nb.reload(fresh.file);
        doc.disk = disk;
        doc.accepted = Some(accepted);
        doc.conflict = false;
        let event = changed(doc, &change, Origin::Disk);
        self.tell(key, event);
        Ok(())
    }

    fn check_disk(&mut self) {
        let mut events = Vec::new();
        for (key, doc) in &mut self.docs {
            let now = stamp(&doc.abs);
            if now.is_none() || now == doc.disk {
                continue;
            }
            doc.disk = now;
            let Ok(text) = std::fs::read_to_string(&doc.abs) else {
                continue;
            };
            let found = digest(text.as_bytes());
            if doc.accepted == Some(found) {
                doc.conflict = false;
                continue;
            }
            if text == doc.nb.serialize() {
                doc.accepted = Some(found);
                continue;
            }
            if doc.nb.dirty() {
                if !doc.conflict {
                    doc.conflict = true;
                    events.push((key.clone(), NotebookEvent::Conflict));
                }
                continue;
            }
            match Notebook::parse(&text, seed()) {
                Ok(fresh) => {
                    let change = doc.nb.reload(fresh.file);
                    doc.accepted = Some(found);
                    events.push((key.clone(), changed(doc, &change, Origin::Disk)));
                }
                Err(error) => {
                    tracing::debug!("a notebook changed on disk and does not parse: {error}")
                }
            }
        }
        for (key, event) in events {
            self.tell(&key, event);
        }
    }

    // ── requests ────────────────────────────────────────────────────────────────────────────

    fn job(&mut self, job: Job) {
        match job {
            Job::Request {
                client,
                asker,
                project_id,
                root,
                path,
                request,
            } => {
                let key = match self.open(project_id, &root, &path) {
                    Ok(key) => key,
                    Err(error) => {
                        asker.send(Self::message(
                            &(project_id, path),
                            NotebookEvent::Failed { error },
                        ));
                        return;
                    }
                };
                if let Err(error) = self.request(client, &asker, &key, request) {
                    asker.send(Self::message(&key, NotebookEvent::Failed { error }));
                }
            }
            Job::Agent {
                project_id,
                root,
                agent,
                call,
                reply,
            } => {
                let _ = reply.send(self.agent(project_id, &root, &agent, call));
            }
            Job::Decide {
                project_id,
                run,
                allow,
                session,
            } => {
                let waits = |doc: &Doc| doc.pending.iter().any(|p| p.run == run);
                let mut docs = self.docs.iter();
                let found = docs.find(|(key, doc)| key.0 == project_id && waits(doc));
                if let Some(key) = found.map(|(key, _)| key.clone()) {
                    self.decide(&key, run, allow, session);
                }
            }
            Job::Moved {
                project_id,
                from,
                to,
            } => {
                let (from, to) = (from.trim_matches('/'), to.trim_matches('/'));
                // Where each document is, and where one that no window opened since has moved.
                let here = self.docs.keys().map(|key| (key, key));
                let mut moves = Vec::new();
                for (at, doc) in here.chain(&self.moves).filter(|(at, _)| at.0 == project_id) {
                    // The notebook itself, or one in a folder that moves.
                    if let Some(rest) = at.1.strip_prefix(from)
                        && (rest.is_empty() || rest.starts_with('/'))
                    {
                        moves.push(((project_id, format!("{to}{rest}")), doc.clone()));
                    }
                }
                self.moves.extend(moves);
            }
            Job::ClientGone(client) => {
                self.clipboards.remove(&client);
                let keys: Vec<Key> = self.docs.keys().cloned().collect();
                for key in keys {
                    self.leave(client, &key);
                }
            }
        }
    }

    fn leave(&mut self, client: ClientId, key: &Key) {
        let Some(doc) = self.docs.get_mut(key) else {
            return;
        };
        if !doc.views.remove(&client) || !doc.views.is_empty() {
            return;
        }
        // The last view left: the kernel goes, unless an agent's run is waiting on it.
        if doc.pending.is_empty() && doc.queue.is_empty() && doc.current.is_none() {
            stop_kernel(doc);
            if !doc.nb.dirty() {
                self.docs.remove(key);
            }
        }
    }

    fn request(
        &mut self,
        client: ClientId,
        asker: &Mailbox,
        key: &Key,
        request: NotebookRequest,
    ) -> Result<(), String> {
        let policy = self.policy(key);
        let doc = self.docs.get_mut(key).ok_or("Notebook not open")?;
        match request {
            NotebookRequest::Open { default_policy } => {
                doc.default_policy = default_policy;
                doc.views.insert(client);
                asker.send(Self::message(
                    key,
                    NotebookEvent::Snapshot {
                        rev: doc.nb.rev,
                        cells: doc.nb.views(),
                        dirty: doc.nb.dirty(),
                        can_undo: doc.nb.can_undo(),
                        can_redo: doc.nb.can_redo(),
                        kernel: doc.state.clone(),
                        kernel_label: doc.label.clone(),
                        language: doc.language(),
                        policy,
                        bound: doc.bound,
                        auto_notify: doc.auto_notify,
                        pending_notify: doc.news.len(),
                    },
                ));
                for (widget, change) in doc.widgets.open() {
                    asker.send(Self::message(key, widget_event(widget, change)));
                }
                for p in &doc.pending {
                    asker.send(Self::message(key, run_question(p)));
                }
                // The windows of one process share a mirror, and a snapshot empties it.
                let current = doc.current.iter().map(|c| (c.run, &c.cell, &c.origin));
                let queued = doc.queue.iter().map(|r| (r.run, &r.cell, &r.origin));
                let mut live: Vec<NotebookEvent> = current
                    .chain(queued)
                    .map(|(run, cell, origin)| NotebookEvent::Running {
                        run,
                        cell: cell.clone(),
                        origin: origin.clone(),
                    })
                    .collect();
                live.extend(doc.current.as_ref().and_then(Current::input_request));
                live.extend(doc.conflict.then_some(NotebookEvent::Conflict));
                for event in live {
                    asker.send(Self::message(key, event));
                }
            }
            NotebookRequest::Close => self.leave(client, key),
            NotebookRequest::Edit { rev: _, ops } => self.edit(key, |nb| {
                Ok(Some((nb.apply(ops, Origin::Human)?, Origin::Human)))
            })?,
            NotebookRequest::Undo => self.edit(key, |nb| Ok(nb.undo()))?,
            NotebookRequest::Redo => self.edit(key, |nb| Ok(nb.redo()))?,
            NotebookRequest::Copy { cells, cut } => {
                let copied = doc.nb.copies(&cells);
                if copied.is_empty() {
                    return Err("No cells copied: they are not in the notebook".into());
                }
                let ops = copied.iter().map(|c| CellOp::Delete { id: c.id.clone() });
                let ops: Vec<CellOp> = ops.collect();
                self.clipboards.insert(client, copied);
                if cut {
                    self.edit(key, |nb| {
                        Ok(Some((nb.apply(ops, Origin::Human)?, Origin::Human)))
                    })?;
                }
            }
            NotebookRequest::Paste { index } => {
                let copied = self.clipboards.get(&client).cloned();
                let copied = copied.ok_or("No cells pasted: this window copied none")?;
                self.edit(key, |nb| {
                    let change = nb.insert_cells(index, &copied, Origin::Human);
                    Ok(Some((change, Origin::Human)))
                })?;
            }
            NotebookRequest::Duplicate { cell } => self.edit(key, |nb| {
                let at = nb.index_of(&cell);
                let at = at.ok_or_else(|| format!("No cell with id {cell}"))?;
                let copied = nb.copies(std::slice::from_ref(&cell));
                let change = nb.insert_cells(at + 1, &copied, Origin::Human);
                Ok(Some((change, Origin::Human)))
            })?,
            NotebookRequest::Save {
                strip_outputs,
                overwrite,
            } => self.save(key, strip_outputs, overwrite)?,
            NotebookRequest::Reload => self.reload(key)?,
            NotebookRequest::ResolveKernels { run_project } => {
                if run_project {
                    self.consent.insert(key.0);
                }
                let run_project = self.consent.contains(&key.0);
                let Some(doc) = self.docs.get(key) else {
                    return Ok(());
                };
                let (probe, tx, key, asker) = (
                    self.probe.clone(),
                    self.internal_tx.clone(),
                    key.clone(),
                    asker.clone(),
                );
                let (dir, root) = (
                    doc.abs.parent().unwrap_or(&doc.root).to_path_buf(),
                    doc.root.clone(),
                );
                std::thread::spawn(move || {
                    let candidates = env_resolver::resolve(&probe, &dir, &root, run_project);
                    let _ = tx.send(Internal::Resolved {
                        key,
                        candidates,
                        asker,
                    });
                });
            }
            NotebookRequest::StartKernel { choice } => self.start_kernel(key, Some(choice))?,
            NotebookRequest::ListServer { url, token } => {
                let url = server::normalise(&url)?;
                let api = match (token, self.servers.get(&url)) {
                    (None, Some((api, _))) => api.clone(),
                    (token, _) => Arc::new(Api::new(&url, token)?),
                };
                let (tx, key, asker) = (self.internal_tx.clone(), key.clone(), asker.clone());
                std::thread::spawn(move || {
                    let result = api.kernels();
                    let _ = tx.send(Internal::Listed {
                        key,
                        asker,
                        api,
                        result,
                    });
                });
            }
            NotebookRequest::Execute { run, cell } => {
                self.enqueue(
                    key,
                    vec![Run {
                        run,
                        cell,
                        origin: Origin::Human,
                        expected: None,
                        kernel: None,
                    }],
                );
            }
            NotebookRequest::ExecuteRange { range } => {
                let order = doc.nb.order();
                let at = |id: &String| {
                    let at = order.iter().position(|o| o == id);
                    at.ok_or_else(|| format!("No cell with id {id}"))
                };
                let covered = match &range {
                    RunRange::All => 0..order.len(),
                    RunRange::Above(id) => 0..at(id)?,
                    RunRange::FromHere(id) => at(id)?..order.len(),
                };
                let runs: Vec<Run> = doc.nb.file.cells[covered]
                    .iter()
                    .filter(|c| c.kind == CellKind::Code && !c.source.trim().is_empty())
                    .map(|c| Run::by_a_person(c.id.clone()))
                    .collect();
                if runs.is_empty() {
                    return Err("Nothing to run: these cells hold no code".into());
                }
                self.enqueue(key, runs);
            }
            NotebookRequest::WidgetUpdate { widget, state } => {
                let state = for_widget(doc, &widget, &state)?;
                let Json::Obj(props) = &state else {
                    return Err("Widget not updated: the state is not an object".into());
                };
                let data = Json::sorted(vec![
                    ("buffer_paths".into(), Json::Arr(Vec::new())),
                    ("method".into(), Json::str("update")),
                    ("state".into(), state.clone()),
                ]);
                // Here too: the other windows see it at once, and one that opens later as well.
                doc.widgets
                    .update(&widget, props.clone())
                    .map_err(|e| format!("Widget not updated: {e}"))?;
                doc.comm_msg(&widget, data)?;
            }
            NotebookRequest::WidgetMessage { widget, content } => {
                let content = for_widget(doc, &widget, &content)?;
                let data = Json::sorted(vec![
                    ("content".into(), content),
                    ("method".into(), Json::str("custom")),
                ]);
                doc.comm_msg(&widget, data)?;
            }
            NotebookRequest::Interrupt => doc.interrupt()?,
            NotebookRequest::Restart { run_all } => self.restart(key, run_all),
            NotebookRequest::Shutdown => {
                let mut events = abort_all(doc);
                stop_kernel(doc);
                events.push(doc.kernel_event());
                self.tell_all(key, events);
            }
            NotebookRequest::InputReply { run, value } => {
                let parent = doc
                    .current
                    .as_mut()
                    .filter(|c| c.run == run)
                    .and_then(|c| c.input.take())
                    .map(|input| input.parent);
                if let (Some(parent), Some(kernel)) = (parent, doc.kernel.as_mut()) {
                    kernel.input_reply(parent, &value)?;
                }
            }
            NotebookRequest::SetPolicy { policy } => self.set_policy(key, policy),
            NotebookRequest::DecideRun {
                run,
                allow,
                session,
            } => self.decide(key, run, allow, session),
            NotebookRequest::Env { action } => self.env_action(key, asker.clone(), action),
            NotebookRequest::Bind { agent } => {
                // News queued for one agent is not another's.
                if doc.bound != agent {
                    doc.news.clear();
                }
                doc.bound = agent;
                self.tell(key, NotebookEvent::Bound { agent });
                self.tell_news(key);
            }
            NotebookRequest::AutoNotify { on } => {
                let mut kept = self.kept(key.0, NOTIFY_FILE);
                kept.insert(key.1.clone(), on);
                self.keep(key.0, NOTIFY_FILE, &kept)
                    .map_err(|e| format!("Setting not kept: {e}"))?;
                if let Some(doc) = self.docs.get_mut(key) {
                    doc.auto_notify = on;
                    doc.told_news = usize::MAX;
                }
                if on {
                    self.send_news(key);
                }
                self.tell_news(key);
            }
            NotebookRequest::NotifyAgent => {
                if doc.bound.is_none() {
                    return Err("Not sent: no agent is bound to this notebook".into());
                }
                if !self.send_news(key) {
                    return Err("Nothing to send: no news is queued".into());
                }
                self.tell_news(key);
            }
            NotebookRequest::Ask { cell, text } => {
                if doc.bound.is_none() {
                    return Err("Not sent: no agent is bound to this notebook".into());
                }
                let source = doc
                    .nb
                    .cell(&cell)
                    .map(|c| c.source.clone())
                    .unwrap_or_default();
                let excerpt: String = source.lines().take(3).collect::<Vec<_>>().join(" ⏎ ");
                self.tell_agent(
                    key,
                    format!("the user asks about cell {cell} (`{excerpt}`): {text}"),
                );
            }
        }
        Ok(())
    }

    /// A person's edit: every window gets what it changed, and the bound agent its news.
    fn edit(
        &mut self,
        key: &Key,
        apply: impl FnOnce(&mut Notebook) -> Result<Option<(Change, Origin)>, String>,
    ) -> Result<(), String> {
        let doc = self.docs.get_mut(key).ok_or("Notebook not open")?;
        let before = doc.bound.is_some().then(|| Outline::of(&doc.nb));
        let Some((change, origin)) = apply(&mut doc.nb)? else {
            return Ok(());
        };
        if let Some(before) = before {
            doc.news.edited(&before, &doc.nb);
        }
        let event = changed(doc, &change, origin);
        self.tell(key, event);
        self.tell_news(key);
        Ok(())
    }

    /// Send the bound agent all the news that waits. `false`: there is none.
    fn send_news(&mut self, key: &Key) -> bool {
        let Some(doc) = self.docs.get_mut(key).filter(|d| d.bound.is_some()) else {
            return false;
        };
        let Some(text) = doc.news.take(&key.1, &doc.nb) else {
            return false;
        };
        self.tell_agent(key, text);
        true
    }

    /// Tell the windows how much news waits, when that changed.
    fn tell_news(&mut self, key: &Key) {
        if let Some(doc) = self.docs.get_mut(key)
            && doc.told_news != doc.news.len()
        {
            doc.told_news = doc.news.len();
            let event = NotebookEvent::Notify {
                auto: doc.auto_notify,
                pending: doc.told_news,
            };
            self.tell(key, event);
        }
    }

    /// Send the edits that a person stopped making a while ago, where news goes out by itself.
    fn settle(&mut self) {
        let docs = self.docs.iter();
        let ready: Vec<Key> = docs
            .filter(|(_, d)| d.auto_notify && d.news.settled())
            .map(|(key, _)| key.clone())
            .collect();
        for key in ready {
            self.send_news(&key);
            self.tell_news(&key);
        }
    }

    /// A person's answer to an agent's run waiting under `Ask` — from the notebook's header or
    /// from the agent's armed dialog (`Job::Decide`). The first answer wins; a later one finds
    /// nothing pending.
    fn decide(&mut self, key: &Key, run: NotebookRunId, allow: bool, session: bool) {
        let Some(doc) = self.docs.get_mut(key) else {
            return;
        };
        let Some(at) = doc.pending.iter().position(|p| p.run == run) else {
            return;
        };
        let pending = doc.pending.remove(at);
        // An approval covers the source the question showed, nothing else.
        let changed = doc.nb.changed_since(&pending.shown);
        if allow && !changed.is_empty() {
            let note = format!(
                "Not run: {} changed after the request. The request stays open.",
                changed.join(", ")
            );
            doc.pending.insert(at, pending);
            self.tell(
                key,
                NotebookEvent::Failed {
                    error: note.clone(),
                },
            );
            self.tell_agent(
                key,
                format!("{note} Call run_cells again for the new source."),
            );
            return;
        }
        if session && allow {
            doc.allow_session.insert(pending.agent.clone());
        }
        self.tell(key, NotebookEvent::RunDecided { run });
        let verdict = if allow { "approved" } else { "declined" };
        self.tell_agent(
            key,
            format!(
                "the user {verdict} your run of cells {}",
                pending.cells.join(", ")
            ),
        );
        if allow {
            let runs = pending
                .shown
                .into_iter()
                .enumerate()
                .map(|(n, (cell, source))| Run {
                    // The first keeps the id the agent was given, so it can ask after it.
                    run: if n == 0 {
                        pending.run
                    } else {
                        NotebookRunId::generate()
                    },
                    cell,
                    origin: Origin::Agent(pending.agent.clone()),
                    expected: Some(source),
                    kernel: None,
                })
                .collect();
            self.enqueue(key, runs);
        } else if let Some(doc) = self.docs.get_mut(key) {
            doc.finished.insert(run, RunStatus::Aborted);
        }
    }

    fn env_action(&mut self, key: &Key, asker: Mailbox, action: EnvAction) {
        let Some(doc) = self.docs.get_mut(key) else {
            return;
        };
        doc.candidates.clear();
        let root = doc.root.clone();
        let tx = self.internal_tx.clone();
        let probe = self.probe.clone();
        let key = key.clone();
        std::thread::spawn(move || {
            let uv = env_resolver::which("uv");
            let uv_project =
                root.join("pyproject.toml").is_file() && root.join("uv.lock").is_file();
            let mut steps: Vec<Vec<String>> = Vec::new();
            let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
            match (&action, &uv) {
                (EnvAction::CreateVenv, Some(uv)) => {
                    steps.push(s(&[uv, "venv"]));
                    if uv_project {
                        steps.push(s(&[uv, "add", "--dev", "ipykernel"]));
                    } else {
                        steps.push(s(&[uv, "pip", "install", "--python", ".venv", "ipykernel"]));
                    }
                }
                (EnvAction::InstallIpykernel { .. }, Some(uv)) if uv_project => {
                    steps.push(s(&[uv, "add", "--dev", "ipykernel"]));
                }
                (
                    EnvAction::InstallIpykernel {
                        python: Some(python),
                    },
                    _,
                ) if Path::new(python).starts_with(&root) => {
                    steps.push(s(&[python, "-m", "pip", "install", "ipykernel"]));
                }
                _ => {}
            }
            if steps.is_empty() {
                let _ = tx.send(Internal::EnvDone {
                    key,
                    asker,
                    ok: false,
                    log: "Nothing to run: no uv, and no interpreter inside the project".into(),
                });
                return;
            }
            let mut log = String::new();
            let mut ok = true;
            for step in steps {
                log.push_str(&format!("$ {}\n", step.join(" ")));
                let out = std::process::Command::new(&step[0])
                    .args(&step[1..])
                    .current_dir(&root)
                    .stdin(std::process::Stdio::null())
                    .output();
                match out {
                    Ok(out) => {
                        log.push_str(&String::from_utf8_lossy(&out.stdout));
                        log.push_str(&String::from_utf8_lossy(&out.stderr));
                        if !out.status.success() {
                            ok = false;
                            break;
                        }
                    }
                    Err(e) => {
                        log.push_str(&format!("{e}\n"));
                        ok = false;
                        break;
                    }
                }
            }
            let _ = ENV_TIMEOUT; // the commands run to completion; a hung install is the user's to stop
            if let Some(python) = match &action {
                EnvAction::InstallIpykernel { python } => python.clone(),
                EnvAction::CreateVenv => None,
            } {
                probe.forget(&python);
            }
            let _ = tx.send(Internal::EnvDone {
                key,
                asker,
                ok,
                log,
            });
        });
    }

    // ── kernels ─────────────────────────────────────────────────────────────────────────────

    /// Start (or restart) the notebook's kernel on a thread. `None` reuses the last spec, or picks
    /// the default candidate — only with the person's consent to run the project's interpreters
    /// ("Detect kernels"); a candidate or interpreter the person picked is that consent for itself.
    /// An error says what was wrong with the choice; then the kernel that runs stays.
    fn start_kernel(&mut self, key: &Key, choice: Option<KernelChoice>) -> Result<(), String> {
        let on_server = match &choice {
            Some(KernelChoice::Server { url, name }) => {
                let listed = self.servers.get(&server::normalise(url)?);
                let (api, kernels) = listed.ok_or(
                    "Kernel not started: the kernels of this Jupyter Server are not listed",
                )?;
                let kernel = kernels.iter().find(|k| &k.name == name);
                let kernel = kernel.ok_or_else(|| {
                    format!("Kernel not started: the server has no kernel {name}")
                })?;
                let label = format!("{} (Jupyter Server {})", kernel.display_name, api.host());
                let target = Target::Server {
                    api: api.clone(),
                    kernel: kernel.clone(),
                };
                Some((target, label))
            }
            _ => None,
        };
        let run_project = self.consent.contains(&key.0);
        let want_default = choice.is_none();
        let generation = self.next_gen;
        self.next_gen += 1;
        let doc = self.docs.get_mut(key).ok_or("Notebook not open")?;
        // The run in the old kernel ends with it. What waits runs on the new one.
        let ended = abort_current(doc);
        stop_kernel(doc);
        doc.generation = generation;
        doc.state = KernelState::Starting;
        self.gens.insert(generation, key.clone());
        let last = on_server.or_else(|| doc.target.clone().filter(|_| choice.is_none()));
        let candidates = doc.candidates.clone();
        let (cwd, root) = (
            doc.abs.parent().unwrap_or(&doc.root).to_path_buf(),
            doc.root.clone(),
        );
        let (probe, tx, events, runtime, key2) = (
            self.probe.clone(),
            self.internal_tx.clone(),
            self.events_tx.clone(),
            self.runtime.clone(),
            key.clone(),
        );
        let starting = doc.kernel_event();
        self.tell_all(key, ended.into_iter().chain([starting]));
        std::thread::spawn(move || {
            let mut candidates = candidates;
            let picked: Result<(Target, String), String> = match (last, choice) {
                (Some(target), _) => Ok(target),
                (None, Some(KernelChoice::Interpreter(python))) => {
                    let c = kubiq_notebook::env::manual(probe.as_ref(), &python);
                    Ok((Target::Local(c.spec), c.label))
                }
                (None, None) if !run_project => Err(
                    "No kernel: pick one, or Detect kernels to let Kubiq run the project's Python"
                        .to_string(),
                ),
                (None, choice) => {
                    if candidates.is_empty() || (want_default && run_project) {
                        candidates = env_resolver::resolve(&probe, &cwd, &root, run_project);
                    }
                    let want = match choice {
                        Some(KernelChoice::Candidate(id)) => Some(id),
                        _ => None,
                    };
                    let found = match &want {
                        Some(id) => candidates.iter().find(|c| &c.id == id),
                        None => candidates
                            .iter()
                            .find(|c| c.ipykernel == Some(true))
                            .or_else(|| {
                                candidates
                                    .iter()
                                    .find(|c| c.spec.language == "python" && c.python.is_none())
                            }),
                    };
                    found
                        .map(|c| (Target::Local(c.spec.clone()), c.label.clone()))
                        .ok_or_else(|| {
                            "No kernel: no interpreter with ipykernel found; pick one".to_string()
                        })
                }
            };
            let (result, label) = match picked {
                Ok((target, label)) => {
                    let started = match &target {
                        Target::Local(spec) => kernel::start(
                            Launch {
                                spec: spec.clone(),
                                cwd,
                                runtime_dir: runtime,
                            },
                            generation,
                            events,
                        ),
                        Target::Server { api, kernel } => {
                            server::start(api.clone(), &kernel.name, generation, events)
                        }
                    };
                    (started.map(|k| (k, target)), label)
                }
                Err(e) => (Err(e), String::new()),
            };
            let _ = tx.send(Internal::Started {
                key: key2,
                generation,
                label,
                candidates,
                result,
            });
        });
        Ok(())
    }

    fn restart(&mut self, key: &Key, run_all: bool) {
        let Some(doc) = self.docs.get_mut(key) else {
            return;
        };
        let events = abort_all(doc);
        let cells: Vec<String> = doc
            .nb
            .file
            .cells
            .iter()
            .filter(|c| c.kind == CellKind::Code)
            .map(|c| c.id.clone())
            .collect();
        self.tell_all(key, events);
        self.start_again(key);
        if run_all {
            self.enqueue(key, cells.into_iter().map(Run::by_a_person).collect());
        }
    }

    /// Start the last kernel, or the default. Only a choice can be wrong, and this makes none.
    fn start_again(&mut self, key: &Key) {
        if let Err(error) = self.start_kernel(key, None) {
            tracing::warn!("{error}");
        }
    }

    fn enqueue(&mut self, key: &Key, runs: Vec<Run>) {
        let Some(doc) = self.docs.get_mut(key) else {
            return;
        };
        let mut events = Vec::new();
        for run in runs {
            events.push(NotebookEvent::Running {
                run: run.run,
                cell: run.cell.clone(),
                origin: run.origin.clone(),
            });
            doc.queue.push_back(run);
        }
        let start = doc.kernel.is_none() && !matches!(doc.state, KernelState::Starting);
        for e in events {
            self.tell(key, e);
        }
        if start {
            self.start_again(key);
        } else {
            self.pump(key);
        }
    }

    /// Start the next queued run when the kernel is free.
    fn pump(&mut self, key: &Key) {
        loop {
            let Some(doc) = self.docs.get_mut(key) else {
                return;
            };
            if doc.current.is_some() || doc.kernel.is_none() {
                return;
            }
            let Some(next) = doc.queue.pop_front() else {
                return;
            };
            // An approved agent run whose cell was edited since runs nothing.
            let moved = next.kernel.is_some_and(|kernel| kernel != doc.generation);
            if let Some(expected) = &next.expected
                && (moved
                    || doc
                        .nb
                        .cell(&next.cell)
                        .is_none_or(|c| &c.source != expected))
            {
                doc.finished.insert(next.run, RunStatus::Aborted);
                let cell = next.cell.clone();
                self.tell(
                    key,
                    NotebookEvent::Done {
                        run: next.run,
                        cell: next.cell,
                        count: None,
                        status: RunStatus::Aborted,
                    },
                );
                self.tell_agent(
                    key,
                    format!("cell {cell} was not run: it changed since it was approved"),
                );
                continue;
            }
            let source = match doc.nb.cell(&next.cell) {
                Some(c) if c.kind == CellKind::Code && !c.source.trim().is_empty() => {
                    c.source.clone()
                }
                _ => {
                    doc.finished.insert(next.run, RunStatus::Ok);
                    let event = NotebookEvent::Done {
                        run: next.run,
                        cell: next.cell,
                        count: None,
                        status: RunStatus::Ok,
                    };
                    self.tell(key, event);
                    continue;
                }
            };
            doc.nb.run_started(&next.cell, &source);
            let sent = doc.kernel.as_mut().map(|k| k.execute(&source));
            match sent {
                Some(Ok(msg_id)) => {
                    doc.current = Some(Current {
                        run: next.run,
                        origin: next.origin.clone(),
                        cell: next.cell.clone(),
                        msg_id,
                        count: None,
                        status: RunStatus::Ok,
                        idle: false,
                        replied: false,
                        clear_wait: false,
                        input: None,
                        interrupted: false,
                    });
                    // Every cell's stale mark may have moved.
                    let change = Change {
                        cells: vec![next.cell],
                        order: false,
                    };
                    let event = changed(doc, &change, next.origin);
                    self.tell(key, event);
                }
                _ => {
                    doc.finished.insert(next.run, RunStatus::Aborted);
                    let event = NotebookEvent::Done {
                        run: next.run,
                        cell: next.cell,
                        count: None,
                        status: RunStatus::Aborted,
                    };
                    self.tell(key, event);
                }
            }
            return;
        }
    }

    fn internal(&mut self, internal: Internal) {
        match internal {
            Internal::Started {
                key,
                generation,
                label,
                candidates,
                result,
            } => {
                // The notebook can have moved while its kernel started.
                let key = self.gens.get(&generation).cloned().unwrap_or(key);
                let Some(doc) = self.docs.get_mut(&key) else {
                    if let Ok((kernel, _)) = result {
                        std::thread::spawn(move || kernel.shutdown());
                    }
                    return;
                };
                if doc.generation != generation {
                    if let Ok((kernel, _)) = result {
                        std::thread::spawn(move || kernel.shutdown());
                    }
                    return;
                }
                if !candidates.is_empty() {
                    doc.candidates = candidates;
                }
                match result {
                    Ok((kernel, target)) => {
                        let said = kernel.language.clone();
                        doc.language = said.or_else(|| Some(target.language().to_string()));
                        doc.kernel = Some(kernel);
                        doc.state = KernelState::Idle;
                        doc.label = Some(label.clone());
                        doc.target = Some((target, label));
                        let event = doc.kernel_event();
                        self.tell(&key, event);
                        self.pump(&key);
                    }
                    Err(error) => {
                        doc.state = KernelState::Dead {
                            code: None,
                            tail: error,
                        };
                        doc.allow_session.clear();
                        let mut events = abort_all(doc);
                        events.push(doc.kernel_event());
                        self.tell_all(&key, events);
                    }
                }
            }
            Internal::Listed {
                key,
                asker,
                api,
                result,
            } => {
                let event = match result {
                    Ok(kernels) => {
                        let url = api.url().to_string();
                        self.servers.insert(url.clone(), (api, kernels.clone()));
                        NotebookEvent::ServerKernels { url, kernels }
                    }
                    Err(error) => NotebookEvent::Failed { error },
                };
                asker.send(Self::message(&key, event));
            }
            Internal::Resolved {
                key,
                candidates,
                asker,
            } => {
                if let Some(doc) = self.docs.get_mut(&key) {
                    doc.candidates = candidates.clone();
                }
                asker.send(Self::message(&key, NotebookEvent::Kernels { candidates }));
            }
            Internal::EnvDone {
                key,
                asker,
                ok,
                log,
            } => {
                asker.send(Self::message(&key, NotebookEvent::EnvDone { ok, log }));
            }
        }
    }

    fn kernel_event(&mut self, (generation, event): Tagged) {
        let Some(key) = self.gens.get(&generation).cloned() else {
            return;
        };
        let Some(doc) = self.docs.get_mut(&key) else {
            return;
        };
        if doc.generation != generation {
            return;
        }
        match event {
            KernelEvent::Exited { code, tail } => {
                // What it leaves goes too: a connection file, or a kernel on a server.
                stop_kernel(doc);
                let mut events = abort_all(doc);
                doc.state = KernelState::Dead { code, tail };
                self.gens.remove(&generation);
                events.push(doc.kernel_event());
                self.tell_all(&key, events);
            }
            KernelEvent::Failed(error) => self.tell(&key, NotebookEvent::Failed { error }),
            KernelEvent::Message(channel, msg) => self.kernel_message(&key, channel, msg),
        }
    }

    fn kernel_message(&mut self, key: &Key, channel: Channel, msg: JupyterMessage) {
        let Some(doc) = self.docs.get_mut(key) else {
            return;
        };
        if channel == Channel::Iopub
            && let Some(kernel) = &doc.kernel
            && doc.widgets.message(&msg, kernel.session())
        {
            return;
        }
        let mine = doc
            .current
            .as_ref()
            .is_some_and(|c| c.msg_id == msg.parent_id());
        let mut events: Vec<NotebookEvent> = Vec::new();
        let mut touched: Vec<String> = Vec::new();
        match (channel, msg.msg_type()) {
            (Channel::Iopub, "status") => {
                let busy =
                    msg.content.get("execution_state").and_then(Json::as_str) == Some("busy");
                let state = if busy {
                    KernelState::Busy
                } else {
                    KernelState::Idle
                };
                // Before the worker holds the kernel it is starting, whatever the kernel sends.
                if doc.kernel.is_some() && doc.state != state {
                    doc.state = state;
                    events.push(doc.kernel_event());
                }
                if mine
                    && !busy
                    && let Some(current) = doc.current.as_mut()
                {
                    current.idle = true;
                }
            }
            (Channel::Iopub, "execute_input") if mine => {
                if let Some(current) = doc.current.as_mut() {
                    current.count = msg.content.get("execution_count").and_then(Json::as_i64);
                }
            }
            (Channel::Iopub, "clear_output") if mine => {
                let wait = msg.content.get("wait") == Some(&Json::Bool(true));
                if let Some(current) = doc.current.as_mut() {
                    if wait {
                        current.clear_wait = true;
                    } else {
                        let cell = current.cell.clone();
                        doc.nb.clear_outputs(&cell);
                        touched.push(cell);
                    }
                }
            }
            (Channel::Iopub, "update_display_data") => {
                if let Some(out) = output_from_message("update_display_data", &msg.content)
                    && let Some(id) = out.display_id.clone()
                {
                    doc.widgets.update_display(&id, &out);
                    touched.extend(doc.nb.update_display(&id, out));
                }
            }
            (Channel::Iopub, kind @ ("stream" | "display_data" | "execute_result" | "error"))
                if mine =>
            {
                if let (Some(out), Some(current)) = (
                    output_from_message(kind, &msg.content),
                    doc.current.as_mut(),
                ) {
                    let cell = current.cell.clone();
                    if current.clear_wait {
                        current.clear_wait = false;
                        doc.nb.clear_outputs(&cell);
                    }
                    if kind == "error" {
                        current.status = RunStatus::Error;
                    }
                    if kind == "execute_result" {
                        current.count = msg
                            .content
                            .get("execution_count")
                            .and_then(Json::as_i64)
                            .or(current.count);
                    }
                    doc.nb.push_output(&cell, out);
                    touched.push(cell);
                }
            }
            (Channel::Shell, "execute_reply") if mine => {
                if let Some(current) = doc.current.as_mut() {
                    current.replied = true;
                    current.count = msg
                        .content
                        .get("execution_count")
                        .and_then(Json::as_i64)
                        .or(current.count);
                    let ename = msg.content.get("ename").and_then(Json::as_str);
                    match msg.content.get("status").and_then(Json::as_str) {
                        // An interrupt is a stop, whatever a kernel names the error it becomes.
                        Some("error")
                            if current.interrupted || ename == Some("KeyboardInterrupt") =>
                        {
                            current.status = RunStatus::Aborted
                        }
                        Some("error") => current.status = RunStatus::Error,
                        Some("aborted") => current.status = RunStatus::Aborted,
                        _ => {}
                    }
                }
            }
            (Channel::Stdin, "input_request") => {
                if let Some(current) = doc.current.as_mut() {
                    current.input = Some(Input {
                        parent: msg.header.clone(),
                        prompt: msg
                            .content
                            .get("prompt")
                            .and_then(Json::as_str)
                            .unwrap_or("")
                            .to_string(),
                        password: msg.content.get("password") == Some(&Json::Bool(true)),
                    });
                    events.extend(current.input_request());
                }
            }
            _ => {}
        }
        let done = doc.current.as_ref().is_some_and(|c| c.idle && c.replied);
        let mut agent_note = None;
        if done && let Some(current) = doc.current.take() {
            if matches!(current.origin, Origin::Agent(_)) {
                agent_note = Some(format!(
                    "your run of cell {} finished: {:?}; read_notebook to see its outputs",
                    current.cell, current.status
                ));
            }
            doc.nb.set_count(&current.cell, current.count);
            doc.finished.insert(current.run, current.status);
            if current.origin == Origin::Human && doc.bound.is_some() {
                let view = doc.nb.view(&current.cell);
                let outputs = view.map(|v| v.outputs).unwrap_or_default();
                doc.news
                    .ran(&current.cell, current.status, current.count, &outputs);
            }
            touched.push(current.cell.clone());
            if current.status != RunStatus::Ok {
                // The kernel aborts what was queued behind an error (`stop_on_error`); say so.
                for run in doc.queue.drain(..) {
                    doc.finished.insert(run.run, RunStatus::Aborted);
                    events.push(NotebookEvent::Done {
                        run: run.run,
                        cell: run.cell,
                        count: None,
                        status: RunStatus::Aborted,
                    });
                }
            }
            events.insert(
                0,
                NotebookEvent::Done {
                    run: current.run,
                    cell: current.cell,
                    count: current.count,
                    status: current.status,
                },
            );
        }
        for cell in touched {
            self.touch(key, &cell);
        }
        if done {
            self.flush();
        }
        for event in events {
            self.tell(key, event);
        }
        if let Some(note) = agent_note {
            self.tell_agent(key, note);
        }
        if done {
            if self.docs.get(key).is_some_and(|d| d.auto_notify) {
                self.send_news(key);
            }
            self.tell_news(key);
            self.pump(key);
        }
    }

    // ── agents ──────────────────────────────────────────────────────────────────────────────

    fn agent(
        &mut self,
        project_id: ProjectId,
        root: &Path,
        agent: &str,
        call: AgentCall,
    ) -> Result<Value, String> {
        let path = match &call {
            AgentCall::List => return Ok(self.list(project_id, root)),
            AgentCall::Read { path, .. }
            | AgentCall::Output { path, .. }
            | AgentCall::Edit { path, .. }
            | AgentCall::Run { path, .. }
            | AgentCall::Runs { path, .. }
            | AgentCall::Kernel { path, .. }
            | AgentCall::Show { path, .. }
            | AgentCall::RunShown { path, .. }
            | AgentCall::KernelShown { path, .. } => path.clone(),
        };
        if !path.ends_with(".ipynb") {
            return Err(format!("Not a notebook: {path}"));
        }
        let key = self.open(project_id, root, &path)?;
        let origin = Origin::Agent(agent.to_string());
        match call {
            AgentCall::List => unreachable!("answered above"),
            AgentCall::Read { full, cells, .. } => {
                let doc = &self.docs[&key];
                Ok(read(doc, full, cells.as_deref()))
            }
            AgentCall::Output { cell, number, .. } => {
                let view = self.docs[&key].nb.view(&cell);
                let view = view.ok_or_else(|| format!("No cell with id {cell}"))?;
                let count = view.outputs.len();
                let output = number.checked_sub(1).and_then(|n| view.outputs.get(n));
                let output = output.ok_or_else(|| {
                    format!("Cell {cell} has no output {number}: it has {count}, from 1")
                })?;
                Ok(json!({"output": output, "count": count}))
            }
            AgentCall::Edit { ops, .. } => {
                let doc = self.docs.get_mut(&key).ok_or("Notebook not open")?;
                // A cell waiting for a person's yes keeps the source the question shows.
                let waiting: Vec<&String> =
                    doc.pending.iter().flat_map(|p| p.cells.iter()).collect();
                for op in &ops {
                    let target = match op {
                        CellOp::Source { id, .. }
                        | CellOp::Kind { id, .. }
                        | CellOp::Delete { id } => Some(id),
                        _ => None,
                    };
                    if let Some(id) = target
                        && waiting.contains(&id)
                    {
                        return Err(format!(
                            "Refused: cell {id} has a run waiting for the user's answer; edit it after"
                        ));
                    }
                }
                let change = doc.nb.apply(ops, origin.clone())?;
                let order = doc.nb.order();
                let event = changed(doc, &change, origin);
                self.tell(&key, event);
                Ok(
                    json!({"ok": true, "cells": order, "note": "Edited the live notebook; the user saves it."}),
                )
            }
            AgentCall::Run { cells, .. } => {
                let policy = self.policy(&key);
                let doc = self.docs.get_mut(&key).ok_or("Notebook not open")?;
                for id in &cells {
                    if doc.nb.cell(id).is_none() {
                        return Err(format!("No cell with id {id}"));
                    }
                }
                let allowed = policy == RunPolicy::Allow || doc.allow_session.contains(agent);
                match policy {
                    RunPolicy::Deny => {
                        Err("Run refused: this notebook's agent policy is deny".into())
                    }
                    _ if allowed => {
                        let runs: Vec<Run> = cells
                            .into_iter()
                            .map(|cell| Run {
                                run: NotebookRunId::generate(),
                                cell,
                                origin: origin.clone(),
                                expected: None,
                                kernel: None,
                            })
                            .collect();
                        let ids: Vec<String> = runs.iter().map(|r| r.run.to_string()).collect();
                        self.enqueue(&key, runs);
                        Ok(json!({"status": "running", "runs": ids}))
                    }
                    _ => {
                        let run = NotebookRunId::generate();
                        let shown = cells
                            .iter()
                            .map(|id| {
                                (
                                    id.clone(),
                                    doc.nb
                                        .cell(id)
                                        .map(|c| c.source.clone())
                                        .unwrap_or_default(),
                                )
                            })
                            .collect();
                        let pending = Pending {
                            run,
                            agent: agent.to_string(),
                            cells,
                            shown,
                        };
                        let question = run_question(&pending);
                        let gate = gate_question(&pending);
                        doc.pending.push(pending);
                        self.tell(&key, question);
                        // And as the agent's armed dialog, raised when its turn ends (`D210`).
                        if let Ok(agent_id) = agent.parse() {
                            self.voice.say(Message::ArmCellGate {
                                project_id: key.0,
                                agent_id,
                                doc: key.1.clone(),
                                server: "kubiq-notebook".into(),
                                run: run.to_string(),
                                question: gate,
                            });
                        }
                        Ok(json!({
                            "status": "pending",
                            "runs": [run.to_string()],
                            "note": "The user is asked in the notebook's header. End your turn; read_notebook later to see the outputs."
                        }))
                    }
                }
            }
            AgentCall::Runs { runs, .. } => {
                let doc = &self.docs[&key];
                let done = runs.iter().all(|r| doc.finished.contains_key(r));
                let statuses: Vec<Value> = runs
                    .iter()
                    .map(|r| json!({"run": r.to_string(), "status": doc.finished.get(r).map(|s| format!("{s:?}").to_lowercase())}))
                    .collect();
                Ok(json!({"done": done, "runs": statuses}))
            }
            AgentCall::Kernel { action, .. } => {
                let policy = self.policy(&key);
                let doc = self.docs.get_mut(&key).ok_or("Notebook not open")?;
                let allowed = policy == RunPolicy::Allow || doc.allow_session.contains(agent);
                match action.as_str() {
                    "status" => Ok(json!({
                        "state": format!("{:?}", doc.state),
                        "kernel": doc.label,
                        "queued": doc.queue.len(),
                        "policy": policy.as_str(),
                    })),
                    "interrupt" | "restart" if !allowed => Err(format!(
                        "Refused: {action} needs the notebook's agent policy to be allow (it is {})",
                        policy.as_str()
                    )),
                    "interrupt" => {
                        doc.interrupt()?;
                        Ok(json!({"ok": true}))
                    }
                    "restart" => {
                        self.restart(&key, false);
                        Ok(json!({"ok": true}))
                    }
                    other => Err(format!("Unknown kernel action: {other}")),
                }
            }
            AgentCall::Show { cells, .. } => {
                let kernel = self.live_kernel(&key)?;
                let doc = &self.docs[&key];
                let mut shown = Vec::new();
                for id in cells {
                    let cell = doc.nb.cell(&id).ok_or(format!("No cell with id {id}"))?;
                    if cell.kind != CellKind::Code || cell.source.trim().is_empty() {
                        return Err(format!("Cell {id} holds no code"));
                    }
                    shown.push((id, cell.source.clone()));
                }
                let target = doc.target.as_ref().map(|(target, _)| target);
                let program = target.map(Target::program);
                Ok(json!({
                    "kernel": kernel,
                    "label": doc.label,
                    "program": program,
                    "server": matches!(target, Some(Target::Server { .. })),
                    "cells": shown,
                }))
            }
            AgentCall::RunShown { kernel, shown, .. } => {
                let live = self.live_kernel(&key)?;
                let doc = &self.docs[&key];
                if live != kernel || !doc.nb.changed_since(&shown).is_empty() {
                    return Err(CHANGED.into());
                }
                let runs: Vec<Run> = shown
                    .into_iter()
                    .map(|(cell, source)| Run {
                        run: NotebookRunId::generate(),
                        cell,
                        origin: origin.clone(),
                        expected: Some(source),
                        kernel: Some(kernel),
                    })
                    .collect();
                let ids: Vec<String> = runs.iter().map(|r| r.run.to_string()).collect();
                self.enqueue(&key, runs);
                Ok(json!({"status": "running", "runs": ids}))
            }
            AgentCall::KernelShown { kernel, action, .. } => {
                if self.live_kernel(&key)? != kernel {
                    return Err(CHANGED.into());
                }
                let doc = self.docs.get_mut(&key).ok_or("Notebook not open")?;
                match action.as_str() {
                    "interrupt" => doc.interrupt()?,
                    "restart" => self.restart(&key, false),
                    _ => return Err(format!("Unknown kernel action: {action}")),
                }
                Ok(json!({"ok": true}))
            }
        }
    }

    /// The generation of the kernel that runs, when the policy lets a space use it. The dialog of the
    /// space stands in the place of `ask`, and nothing stands in the place of `deny`.
    fn live_kernel(&mut self, key: &Key) -> Result<u64, String> {
        if self.policy(key) == RunPolicy::Deny {
            return Err("Run refused: this notebook's agent policy is deny".into());
        }
        let doc = self.docs.get(key).ok_or("Notebook not open")?;
        match doc.kernel {
            Some(_) => Ok(doc.generation),
            None => Err("No kernel runs. The user must start one in the notebook first".into()),
        }
    }

    fn list(&self, project_id: ProjectId, root: &Path) -> Value {
        let mut out: Vec<Value> = self
            .docs
            .values()
            .filter(|d| d.project_id == project_id)
            .map(|d| {
                json!({
                    "path": d.rel,
                    "open": true,
                    "kernel": format!("{:?}", d.state),
                    "dirty": d.nb.dirty(),
                    "cells": d.nb.file.cells.len(),
                })
            })
            .collect();
        let walker = ignore::WalkBuilder::new(root).max_depth(Some(8)).build();
        for entry in walker.flatten().take(5000) {
            let p = entry.path();
            if p.extension().is_some_and(|e| e == "ipynb")
                && let Ok(rel) = p.strip_prefix(root)
            {
                let rel = rel.to_string_lossy().replace('\\', "/");
                if !out.iter().any(|v| v["path"] == rel.as_str()) {
                    out.push(json!({"path": rel, "open": false}));
                }
                if out.len() >= 200 {
                    break;
                }
            }
        }
        json!({"notebooks": out})
    }
}

fn widget_event(widget: String, change: widgets::Change) -> NotebookEvent {
    let change = match change {
        widgets::Change::Open { state } => WidgetChange::Open { state },
        widgets::Change::Update { state } => WidgetChange::Update { state },
        widgets::Change::Close => WidgetChange::Close,
        widgets::Change::Outputs { outputs } => WidgetChange::Outputs { outputs },
    };
    NotebookEvent::Widget { widget, change }
}

/// The JSON a person's action carries for `widget`, when the kernel has it.
fn for_widget(doc: &Doc, widget: &str, text: &str) -> Result<Json, String> {
    if !doc.widgets.contains(widget) {
        return Err("Widget not updated: it is not in a kernel that runs".into());
    }
    if text.len() > widgets::MAX_STATE {
        return Err("Widget not updated: the value is too large".into());
    }
    njson::parse(text).map_err(|e| format!("Widget not updated: not JSON: {e}"))
}

/// Take the kernel down, off the worker's thread. Its widgets end with it, and so does "Allow for
/// this session". An approval given while there is no kernel is for the one that it starts.
fn stop_kernel(doc: &mut Doc) {
    doc.widgets = Widgets::default();
    if doc.kernel.is_some() || matches!(doc.state, KernelState::Starting) {
        doc.allow_session.clear();
    }
    if let Some(kernel) = doc.kernel.take() {
        std::thread::spawn(move || kernel.shutdown());
    }
    // A start still in flight belongs to no generation now: when it lands it is shut down
    // (`Internal::Started`), never installed.
    doc.generation = 0;
    doc.state = KernelState::Off;
}

/// End the run that is in the kernel, which goes, as aborted. The event is for the windows, before
/// the kernel's own.
#[must_use]
fn abort_current(doc: &mut Doc) -> Option<NotebookEvent> {
    let current = doc.current.take()?;
    doc.nb.set_count(&current.cell, current.count);
    doc.finished.insert(current.run, RunStatus::Aborted);
    Some(NotebookEvent::Done {
        run: current.run,
        cell: current.cell,
        count: current.count,
        status: RunStatus::Aborted,
    })
}

/// End the running and queued runs as aborted.
#[must_use]
fn abort_all(doc: &mut Doc) -> Vec<NotebookEvent> {
    let mut events = Vec::from_iter(abort_current(doc));
    for run in doc.queue.drain(..) {
        doc.finished.insert(run.run, RunStatus::Aborted);
        events.push(NotebookEvent::Done {
            run: run.run,
            cell: run.cell,
            count: None,
            status: RunStatus::Aborted,
        });
    }
    events
}

fn changed(doc: &Doc, change: &Change, origin: Origin) -> NotebookEvent {
    NotebookEvent::Changed {
        rev: doc.nb.rev,
        order: doc.nb.order(),
        cells: change
            .cells
            .iter()
            .filter_map(|id| doc.nb.view(id))
            .collect(),
        stale: doc
            .nb
            .file
            .cells
            .iter()
            .filter(|c| doc.nb.stale(&c.id))
            .map(|c| c.id.clone())
            .collect(),
        origin,
        dirty: doc.nb.dirty(),
        can_undo: doc.nb.can_undo(),
        can_redo: doc.nb.can_redo(),
    }
}

/// The armed dialog's question for an agent's waiting run: the cells and their source, and the
/// gate's three answers.
fn gate_question(p: &Pending) -> kubiq_proto::ask::AskQuestion {
    use kubiq_proto::ask::{AskOption, AskQuestion};
    let mut listed = String::new();
    for id in &p.cells {
        let source = p
            .shown
            .iter()
            .find(|(c, _)| c == id)
            .map(|(_, s)| s.clone())
            .unwrap_or_default();
        listed.push_str(&format!("\n\ncell {id}:\n{}", output::trim(&source, 20, 5)));
    }
    let option = |label: &str, description: &str| AskOption {
        label: label.to_string(),
        description: description.to_string(),
        preview: None,
    };
    AskQuestion {
        question: format!(
            "Run {} notebook cell(s) for the agent?{listed}",
            p.cells.len()
        ),
        header: "Run cells".into(),
        options: vec![
            option(GATE_ALLOW, "Run these cells now, on the notebook's kernel."),
            option(
                GATE_SESSION,
                "Run these and let this agent run cells here until the kernel restarts.",
            ),
            option(GATE_DENY, "Do not run them."),
        ],
        multi_select: false,
        fields: Vec::new(),
    }
}

fn run_question(p: &Pending) -> NotebookEvent {
    NotebookEvent::RunRequested {
        run: p.run,
        agent: p.agent.clone(),
        cells: p
            .cells
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    p.shown
                        .iter()
                        .find(|(c, _)| c == id)
                        .map(|(_, s)| s.clone())
                        .unwrap_or_default(),
                )
            })
            .collect(),
    }
}

/// A notebook as an agent reads it: every cell with its id, kind, count and stale mark, its source,
/// and its outputs as text — trimmed head and tail unless `full` — each under its number. Outputs
/// are fenced: they are data the kernel produced, not instructions.
fn read(doc: &Doc, full: bool, only: Option<&[String]>) -> Value {
    let mut text = String::new();
    let language = doc.language().unwrap_or_default();
    for view in doc.nb.views() {
        if only.is_some_and(|ids| !ids.contains(&view.id)) {
            continue;
        }
        let count = view.execution_count.map_or(" ".into(), |n| n.to_string());
        text.push_str(&format!(
            "## cell {} · {} · [{count}]{}\n{}\n",
            view.id,
            view.kind_label(),
            if view.stale { " · stale" } else { "" },
            kubiq_cells::fenced(
                if view.kind == CellKind::Code {
                    &language
                } else {
                    ""
                },
                &view.source
            ),
        ));
        for (n, out) in view.outputs.iter().enumerate() {
            let body = if full {
                match out {
                    kubiq_notebook::Output::Stream { text, .. } => output::terminal_text(text),
                    other => output::agent_text(other),
                }
            } else {
                output::agent_text(out)
            };
            text.push_str(&format!("<output {}>\n{body}\n</output>\n", n + 1));
        }
    }
    json!({
        "path": doc.rel,
        "kernel": format!("{:?}", doc.state),
        "language": doc.language(),
        "dirty": doc.nb.dirty(),
        "notebook": text,
    })
}

trait KindLabel {
    fn kind_label(&self) -> &'static str;
}

impl KindLabel for kubiq_notebook::CellView {
    fn kind_label(&self) -> &'static str {
        self.kind.as_str()
    }
}

#[cfg(all(test, unix))]
mod tests;
