//! The notebook viewer's interface state: one `Global`, keyed by (project, path), never a field on
//! `AppState`.
//!
//! The document is the host's (`kubiq-host/src/notebook/`): [`Tab`] is a mirror of its cell views,
//! fed by `NotebookEvent`s and shared by the windows of this process. [`View`] is what one window
//! has of it: the selection, the open cell editor, what is collapsed, the open menus. A tab's own
//! buffer is never read: the host reads the file with no size cap, so a notebook full of plots
//! opens whatever its size.
//!
//! **Typed text.** A cell's editor sends its text some time after the last key. The mirror then
//! shows the sent text at once, and remembers it until the host's echo ([`Held`]'s sent queue), so
//! a slow echo never draws older text. A source that is neither the last one the host gave nor one
//! this process sent is somebody else's edit: the open editor keeps the person's text and shows a
//! note ([`View::meet_foreign`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::rc::Rc;

use gpui::{App, Entity, EntityId, Global, Subscription, Task};
use gpui_component::input::{EditorState, InputState};
use kubiq_cells::{Origin, RunState, RunStatus};
use kubiq_proto::ids::{NotebookRunId, ProjectId};
use kubiq_proto::notebook::{
    Candidate, CellKind, CellView, KernelState, NotebookEvent, NotebookRequest, RunPolicy,
    ServerKernel,
};
use kubiq_proto::work::AgentId;
use web_time::Instant;

use crate::state::editor::FileLanguage;

pub type Key = (ProjectId, String);

/// An agent run waiting for a yes: run id, agent, and the (cell, source) pairs it covers.
pub type AgentQuestion = (NotebookRunId, String, Vec<(String, String)>);

/// One cell of the mirror.
#[derive(Debug, Clone)]
pub struct Held {
    pub view: CellView,
    /// A new number each time the cell's content changed: what its caches are kept by.
    pub rev: u64,
    /// How often somebody else changed the source.
    pub foreign: u64,
    sent: Sent,
}

/// The sources this process sent for a cell and the host has not echoed yet.
#[derive(Debug, Clone, Default)]
struct Sent {
    /// The source the host gave last.
    base: String,
    waiting: Vec<String>,
}

impl Deref for Held {
    type Target = CellView;
    fn deref(&self) -> &CellView {
        &self.view
    }
}

/// A run the host queued and has not finished.
#[derive(Debug, Clone)]
pub struct Active {
    pub run: NotebookRunId,
    pub cell: String,
    /// When it reached the head of the queue.
    pub started: Option<Instant>,
}

/// What a cell's latest run left: its state, and the agent that asked for it.
#[derive(Debug, Clone)]
pub struct Ran {
    pub state: RunState,
    pub agent: Option<String>,
}

impl Default for Ran {
    fn default() -> Self {
        Ran {
            state: RunState::Idle,
            agent: None,
        }
    }
}

/// One notebook as this process mirrors it.
pub struct Tab {
    /// The snapshot has arrived.
    pub loaded: bool,
    pub rev: u64,
    /// A new number each time something a row draws changed.
    pub generation: u64,
    pub cells: Vec<Rc<Held>>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub kernel: KernelState,
    /// The language of the code cells, lower case; `None` until the host knows it.
    pub language: Option<String>,
    /// The live widget models of the kernel.
    pub widgets: crate::state::notebook_widgets::Widgets,
    /// The Jupyter Server listed last: its address and its kernels.
    pub server: Option<(String, Vec<ServerKernel>)>,
    pub auto_notify: bool,
    pub pending_notify: usize,
    pub kernel_label: Option<String>,
    pub candidates: Vec<Candidate>,
    pub policy: RunPolicy,
    pub bound: Option<AgentId>,
    /// Per cell: what its latest run left.
    pub runs: HashMap<String, Ran>,
    /// The runs not finished yet, in order: the first one runs, the others wait.
    pub active: VecDeque<Active>,
    /// The open stdin prompt: run, cell, prompt text, whether it is a password.
    pub prompt: Option<(NotebookRunId, String, String, bool)>,
    /// Agent runs waiting for a yes.
    pub questions: Vec<AgentQuestion>,
    /// The last error or install log, and whether it is an error.
    pub notice: Option<(String, bool)>,
    /// The file changed on disk under unsaved edits.
    pub conflict: bool,
}

impl Default for Tab {
    fn default() -> Self {
        Tab {
            loaded: false,
            rev: 0,
            generation: 0,
            cells: Vec::new(),
            dirty: false,
            can_undo: false,
            can_redo: false,
            kernel: KernelState::Off,
            language: None,
            widgets: Default::default(),
            server: None,
            auto_notify: false,
            pending_notify: 0,
            kernel_label: None,
            candidates: Vec::new(),
            policy: RunPolicy::Ask,
            bound: None,
            runs: HashMap::new(),
            active: VecDeque::new(),
            prompt: None,
            questions: Vec::new(),
            notice: None,
            conflict: false,
        }
    }
}

/// The open cell editor of a window.
pub struct Edit {
    pub cell: String,
    pub kind: CellKind,
    pub input: Entity<EditorState>,
    /// The text the host has or was sent: what the field is compared with.
    pub sent: String,
    /// [`Held::foreign`] as the field last met it.
    pub seen: u64,
    /// The person typed in this field.
    pub typed: bool,
    /// Somebody else's source for the cell, while the field keeps the person's.
    pub note: Option<String>,
    /// Where the click that opened the field was: the caret goes there after the first layout.
    pub caret: Option<gpui::Point<gpui::Pixels>>,
    /// The pending send. A new key replaces it, which drops the earlier one.
    pub timer: Option<Task<()>>,
    pub _events: Subscription,
}

/// The *Jupyter Server…* form.
pub struct ServerForm {
    pub address: Entity<InputState>,
    pub token: Entity<InputState>,
    /// The listing was asked for and has not come.
    pub asked: bool,
}

/// What the confirmation dialog asks before it does it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    /// Drop the unsaved edits and take the file.
    Reload,
    /// Shut the kernel down while a cell runs.
    Shutdown,
    /// Run this notebook's code on a Jupyter Server.
    Server {
        url: String,
        name: String,
        label: String,
    },
}

/// Which menu of the header or of a cell is open, and where.
#[derive(Debug, Clone, PartialEq)]
pub enum Menu {
    Cell(String),
    Policy,
}

/// What one window has of a notebook.
#[derive(Default)]
pub struct View {
    /// This window sent `Open`. The host counts a window as a view from then until the window
    /// closes, so a tab that closes and opens again sends nothing.
    pub opened: bool,
    /// The selected cell, by id: an edit above it does not move the selection.
    pub selected: Option<String>,
    /// Where the selected cell stood last, for the cell that takes its place.
    pub at: usize,
    /// Results mode: the selected output of the selected cell.
    pub result: Option<usize>,
    pub edit: Option<Edit>,
    /// A cell this window added and selected, and whether its editor opens when it comes.
    pub awaited: Option<(String, bool)>,
    /// Cells collapsed to their header line.
    pub shut: HashSet<String>,
    /// Cells whose outputs are hidden (`O`).
    pub outputs_shut: HashSet<String>,
    /// Single outputs shut by their header line.
    pub results_shut: HashSet<(String, usize)>,
    /// A new number each time one of the three above changed.
    pub serial: u64,
    pub menu: Option<(Menu, (f32, f32))>,
    pub confirm: Option<Confirm>,
    /// The kernel list is open, and where.
    pub picker: Option<(f32, f32)>,
    pub server: Option<ServerForm>,
    /// The bound-agent list is open in the header.
    pub agents_open: bool,
    pub header_shut: bool,
    /// The cell whose "ask the agent" field is open, and its field.
    pub ask: Option<(String, Entity<InputState>)>,
    /// The stdin prompt's field, for the run it answers.
    pub prompt_field: Option<(NotebookRunId, Entity<InputState>)>,
    /// The first key of a two-key chord (`D D`, `I I`, `0 0`).
    pub chord: Option<char>,
    /// The list's focus, for command mode's keys.
    pub focus: Option<gpui::FocusHandle>,
}

#[derive(Default)]
pub struct Notebooks {
    pub tabs: HashMap<Key, Tab>,
    pub views: HashMap<(Key, EntityId), View>,
}

impl Global for Notebooks {}

pub fn notebooks(cx: &mut App) -> &mut Notebooks {
    cx.default_global::<Notebooks>()
}

/// The name a section of a cell goes by in the shared view state (`ui::cells::page`).
pub fn section_of(cell: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    cell.hash(&mut h);
    h.finish()
}

/// Whether the host must have the text of the open editors before it reads this request: what
/// runs, writes, moves or sends the cells. The rest (a kernel list, a policy, a slider) leaves a
/// text that is still being typed alone.
pub fn needs_typed_text(request: &NotebookRequest) -> bool {
    use NotebookRequest as R;
    match request {
        R::Edit { .. }
        | R::Undo
        | R::Redo
        | R::Copy { .. }
        | R::Paste { .. }
        | R::Duplicate { .. }
        | R::Save { .. }
        | R::Execute { .. }
        | R::ExecuteRange { .. }
        | R::Restart { .. }
        | R::NotifyAgent
        | R::Ask { .. }
        | R::Close => true,
        R::Open { .. }
        | R::Reload
        | R::ResolveKernels { .. }
        | R::StartKernel { .. }
        | R::ListServer { .. }
        | R::WidgetUpdate { .. }
        | R::WidgetMessage { .. }
        | R::Interrupt
        | R::Shutdown
        | R::InputReply { .. }
        | R::SetPolicy { .. }
        | R::DecideRun { .. }
        | R::Env { .. }
        | R::Bind { .. }
        | R::AutoNotify { .. } => false,
    }
}

/// The editor's language for a kernel's. A language it has no grammar for is plain text, never a
/// wrong one.
pub fn language_of(kernel: Option<&str>) -> FileLanguage {
    let name = kernel.unwrap_or_default().trim().to_lowercase();
    let extension = match name.as_str() {
        "python" | "python3" | "python2" | "ipython" | "ipython3" | "sage" | "sagemath" => "py",
        "javascript" | "node" | "nodejs" => "js",
        "typescript" | "deno" => "ts",
        "rust" | "evcxr" => "rs",
        "java" | "ijava" => "java",
        "kotlin" => "kt",
        "go" | "golang" | "gophernotes" => "go",
        "c#" | "csharp" | ".net-csharp" => "cs",
        "c" | "c++" | "cpp" | "c++11" | "c++14" | "c++17" | "c++20" | "xcpp" => "c",
        "swift" => "swift",
        "bash" | "sh" | "shell" | "zsh" => "sh",
        "sql" | "postgresql" | "sqlite" | "xsql" => "sql",
        "lua" | "xlua" => "lua",
        "php" => "php",
        "html" => "html",
        "css" => "css",
        "json" => "json",
        "yaml" => "yaml",
        "toml" => "toml",
        "markdown" => "md",
        _ => return FileLanguage::Plain,
    };
    FileLanguage::of(&format!("cell.{extension}"))
}

/// Where a cell moved by one goes: the index for `CellOp::Move`. `None` at the end it moves to.
pub fn moved(at: usize, len: usize, up: bool) -> Option<usize> {
    if up {
        at.checked_sub(1)
    } else {
        (at + 1 < len).then_some(at + 1)
    }
}

impl Held {
    fn new(view: CellView, rev: u64) -> Held {
        Held {
            view,
            rev,
            foreign: 0,
            sent: Sent::default(),
        }
    }

    /// The host's view of the cell, over what this process has sent and not seen back.
    fn meet(&self, mut view: CellView, rev: u64) -> Held {
        let mut sent = self.sent.clone();
        let mut foreign = self.foreign;
        if sent.waiting.is_empty() {
            if view.source != self.view.source {
                foreign += 1;
            }
        } else {
            if let Some(at) = sent.waiting.iter().position(|s| *s == view.source) {
                sent.waiting.drain(..=at);
            } else if view.source != sent.base {
                foreign += 1;
            }
            sent.base = std::mem::take(&mut view.source);
            // What was sent last is what the host holds when it has read everything.
            view.source = sent
                .waiting
                .last()
                .cloned()
                .unwrap_or_else(|| sent.base.clone());
        }
        Held {
            view,
            rev,
            foreign,
            sent,
        }
    }

    /// The source the host holds, as far as this process knows.
    pub fn host_source(&self) -> &str {
        if self.sent.waiting.is_empty() {
            &self.view.source
        } else {
            &self.sent.base
        }
    }
}

impl Tab {
    /// A kernel exists: it starts, waits or runs.
    pub fn has_kernel(&self) -> bool {
        !matches!(self.kernel, KernelState::Off | KernelState::Dead { .. })
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.cells.iter().position(|c| c.id == id)
    }

    pub fn cell(&self, id: &str) -> Option<&Rc<Held>> {
        self.cells.iter().find(|c| c.id == id)
    }

    fn touch(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// The text of `cell` was sent to the host: draw it, and wait for its echo.
    pub fn sent(&mut self, cell: &str, source: String) {
        let rev = self.touch();
        if let Some(held) = self.cells.iter_mut().find(|c| c.id == cell) {
            let held = Rc::make_mut(held);
            if held.sent.waiting.is_empty() {
                held.sent.base = std::mem::take(&mut held.view.source);
            }
            held.sent.waiting.push(source.clone());
            held.view.source = source;
            held.rev = rev;
            self.dirty = true;
        }
    }

    /// Apply one host event. Every window of the process applies each one, so an event that was
    /// applied before changes nothing.
    pub fn apply(&mut self, event: NotebookEvent) {
        let rev = self.touch();
        match event {
            NotebookEvent::Snapshot {
                rev: at,
                cells,
                dirty,
                can_undo,
                can_redo,
                kernel,
                kernel_label,
                language,
                policy,
                bound,
                auto_notify,
                pending_notify,
            } => {
                // Another window of this process can have asked for it, so the host's document is
                // the one mirrored here, and text that is on its way to it stays. A lower number
                // is a new document.
                let same_document = self.loaded && at >= self.rev;
                let old = self.by_id();
                self.cells = cells
                    .into_iter()
                    .map(|view| match old.get(&view.id) {
                        Some(held) if same_document => Rc::new(held.meet(view, rev)),
                        Some(held) => {
                            let same = held.view.source == view.source;
                            let mut next = Held::new(view, rev);
                            next.foreign = held.foreign + u64::from(!same);
                            Rc::new(next)
                        }
                        None => Rc::new(Held::new(view, rev)),
                    })
                    .collect();
                self.rev = at;
                self.dirty = dirty;
                self.can_undo = can_undo;
                self.can_redo = can_redo;
                self.kernel = kernel;
                self.kernel_label = kernel_label;
                self.language = language;
                self.policy = policy;
                self.bound = bound;
                self.auto_notify = auto_notify;
                self.pending_notify = pending_notify;
                // The host sends what is live now after the snapshot.
                self.widgets.clear();
                self.active.clear();
                self.questions.clear();
                self.prompt = None;
                self.runs.retain(|_, r| r.state != RunState::Waiting);
                self.conflict = false;
                self.loaded = true;
            }
            NotebookEvent::Changed {
                rev: at,
                order,
                cells,
                stale,
                origin,
                dirty,
                can_undo,
                can_redo,
            } => {
                // Another window of this process applied it already.
                if at <= self.rev {
                    return;
                }
                let mut by_id = self.by_id();
                for cell in cells {
                    if let Origin::Agent(agent) = &origin {
                        self.runs.entry(cell.id.clone()).or_default().agent = Some(agent.clone());
                    }
                    let id = cell.id.clone();
                    let next = match by_id.get(&id) {
                        Some(held) => held.meet(cell, rev),
                        None => Held::new(cell, rev),
                    };
                    by_id.insert(id, Rc::new(next));
                }
                self.cells = order.iter().filter_map(|id| by_id.remove(id)).collect();
                let stale: HashSet<String> = stale.into_iter().collect();
                for cell in &mut self.cells {
                    let now = stale.contains(&cell.id);
                    if cell.stale != now {
                        Rc::make_mut(cell).view.stale = now;
                    }
                }
                if origin == Origin::Disk {
                    self.conflict = false;
                }
                self.rev = at;
                self.dirty = dirty;
                self.can_undo = can_undo;
                self.can_redo = can_redo;
            }
            NotebookEvent::Saved { .. } => {
                self.dirty = false;
                self.conflict = false;
            }
            NotebookEvent::Conflict => self.conflict = true,
            NotebookEvent::Failed { error } => self.notice = Some((error, true)),
            NotebookEvent::Kernels { candidates } => self.candidates = candidates,
            NotebookEvent::ServerKernels { url, kernels } => self.server = Some((url, kernels)),
            NotebookEvent::Widget { widget, change } => self.widgets.apply(widget, change),
            NotebookEvent::Notify { auto, pending } => {
                self.auto_notify = auto;
                self.pending_notify = pending;
            }
            NotebookEvent::Kernel {
                state,
                label,
                language,
            } => {
                if !matches!(state, KernelState::Idle | KernelState::Busy) {
                    self.widgets.clear();
                }
                if language.is_some() {
                    self.language = language;
                }
                if let KernelState::Dead { tail, .. } = &state
                    && !tail.is_empty()
                {
                    self.notice = Some((format!("Kernel stopped: {}", tail.trim()), true));
                }
                self.kernel = state;
                if label.is_some() {
                    self.kernel_label = label;
                }
                self.start_head();
            }
            NotebookEvent::Running { run, cell, origin } => {
                if self.active.iter().any(|a| a.run == run) {
                    return;
                }
                self.runs.insert(
                    cell.clone(),
                    Ran {
                        state: RunState::Queued,
                        agent: match origin {
                            Origin::Agent(agent) => Some(agent),
                            _ => None,
                        },
                    },
                );
                self.active.push_back(Active {
                    run,
                    cell,
                    started: None,
                });
                self.start_head();
            }
            NotebookEvent::Done {
                run,
                cell,
                count,
                status,
            } => {
                self.active.retain(|a| a.run != run);
                self.start_head();
                self.runs.entry(cell.clone()).or_default().state = RunState::from(status);
                if let Some(c) = self.cells.iter_mut().find(|c| c.id == cell)
                    && status != RunStatus::Aborted
                    && c.execution_count != count
                {
                    let c = Rc::make_mut(c);
                    c.view.execution_count = count;
                    c.rev = rev;
                }
                if self.prompt.as_ref().is_some_and(|i| i.0 == run) {
                    self.prompt = None;
                }
            }
            NotebookEvent::InputRequest {
                run,
                cell,
                prompt,
                password,
            } => self.prompt = Some((run, cell, prompt, password)),
            NotebookEvent::RunRequested { run, agent, cells } => {
                if self.questions.iter().any(|q| q.0 == run) {
                    return;
                }
                for (cell, _) in &cells {
                    self.runs.insert(
                        cell.clone(),
                        Ran {
                            state: RunState::Waiting,
                            agent: Some(agent.clone()),
                        },
                    );
                }
                self.questions.push((run, agent, cells));
            }
            NotebookEvent::RunDecided { run } => {
                if let Some(at) = self.questions.iter().position(|q| q.0 == run) {
                    let (_, _, cells) = self.questions.remove(at);
                    for (cell, _) in cells {
                        if self
                            .runs
                            .get(&cell)
                            .is_some_and(|r| r.state == RunState::Waiting)
                        {
                            self.runs.remove(&cell);
                        }
                    }
                }
            }
            NotebookEvent::Policy { policy } => self.policy = policy,
            NotebookEvent::Bound { agent } => self.bound = agent,
            NotebookEvent::EnvDone { ok, log } => {
                self.notice = Some(if ok {
                    ("Installed. Pick the kernel again.".to_string(), false)
                } else {
                    (format!("Install failed: {}", log.trim()), true)
                });
                self.candidates.clear();
            }
        }
    }

    fn by_id(&self) -> HashMap<String, Rc<Held>> {
        self.cells
            .iter()
            .map(|c| (c.id.clone(), c.clone()))
            .collect()
    }

    /// The kernel takes runs: it is up.
    fn up(&self) -> bool {
        matches!(self.kernel, KernelState::Idle | KernelState::Busy)
    }

    /// The first run of the queue runs when the kernel is up: note when it began.
    fn start_head(&mut self) {
        if self.up()
            && let Some(head) = self.active.front_mut()
        {
            head.started.get_or_insert_with(Instant::now);
        }
    }

    /// The run on the kernel now.
    pub fn running(&self) -> Option<&Active> {
        self.active.front().filter(|_| self.up())
    }

    /// What the row of `cell` shows about running it.
    pub fn run_state(&self, cell: &CellView) -> RunState {
        if let Some(at) = self.active.iter().position(|a| a.cell == cell.id) {
            return if at == 0 && self.up() {
                RunState::Running
            } else {
                RunState::Queued
            };
        }
        match self.runs.get(&cell.id).map(|r| r.state) {
            // Queued with no run left: the run went with its kernel.
            Some(RunState::Queued | RunState::Running) => RunState::Idle,
            Some(state) if state != RunState::Ok => state,
            _ if cell.stale => RunState::Stale,
            Some(state) => state,
            None => RunState::Idle,
        }
    }
}

impl View {
    /// Keep the selection on a cell that is there. A cell that went leaves it to the one in its
    /// place; a cell this window added keeps it until it comes.
    pub fn settle(&mut self, tab: &Tab) {
        let at = self.selected.as_ref().and_then(|id| tab.index_of(id));
        match at {
            Some(at) => {
                self.at = at;
                if self
                    .awaited
                    .as_ref()
                    .is_some_and(|(id, edit)| !edit && Some(id) == self.selected.as_ref())
                {
                    self.awaited = None;
                }
            }
            None if self.awaited.is_some() => {}
            None => {
                self.at = self.at.min(tab.cells.len().saturating_sub(1));
                self.selected = tab.cells.get(self.at).map(|c| c.id.clone());
                self.result = None;
            }
        }
        if let (Some(id), Some(r)) = (&self.selected, self.result) {
            let outputs = tab.cell(id).map_or(0, |c| c.outputs.len());
            self.result = outputs.checked_sub(1).map(|last| r.min(last));
        }
    }

    /// Select a cell, and leave the results of the one before.
    pub fn select(&mut self, id: &str) {
        if self.selected.as_deref() != Some(id) {
            self.result = None;
            self.selected = Some(id.to_string());
            // The person went elsewhere before the added cell came: it does not take them back.
            self.awaited = None;
        }
    }

    /// Somebody else changed the cell that is being edited. A field nobody typed in takes the new
    /// text (given back for the caller to put in the field). One with the person's text keeps it,
    /// shows the note, and sends nothing until the person runs, saves or leaves the cell.
    pub fn meet_foreign(&mut self, held: &Held, typed: &str) -> Option<String> {
        let edit = self.edit.as_mut().filter(|e| e.cell == held.id)?;
        if held.foreign == edit.seen {
            return None;
        }
        edit.seen = held.foreign;
        let theirs = held.host_source().to_string();
        if theirs == typed {
            edit.sent = theirs;
            edit.note = None;
            return None;
        }
        if !edit.typed {
            edit.sent = theirs.clone();
            return Some(theirs);
        }
        edit.sent = theirs.clone();
        edit.note = Some(theirs);
        edit.timer = None;
        None
    }

    /// Flip whether `id` is in `set`, as the chevrons and `O` do.
    pub fn flip<T: Hash + Eq>(set: &mut HashSet<T>, id: T) {
        if let Some(had) = set.take(&id) {
            drop(had);
        } else {
            set.insert(id);
        }
    }

    pub fn is_shut(&self, cell: &str) -> bool {
        self.shut.contains(cell)
    }

    /// Output `i` of `cell` shows its content.
    pub fn result_open(&self, cell: &str, i: usize) -> bool {
        !self.results_shut.contains(&(cell.to_string(), i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(id: &str, source: &str) -> CellView {
        CellView {
            id: id.into(),
            kind: CellKind::Code,
            source: source.into(),
            execution_count: None,
            outputs: Vec::new(),
            stale: false,
        }
    }

    fn snapshot(cells: Vec<CellView>) -> NotebookEvent {
        NotebookEvent::Snapshot {
            rev: 1,
            cells,
            dirty: false,
            can_undo: false,
            can_redo: false,
            kernel: KernelState::Idle,
            kernel_label: None,
            language: None,
            policy: RunPolicy::Ask,
            bound: None,
            auto_notify: false,
            pending_notify: 0,
        }
    }

    fn changed(rev: u64, order: &[&str], cells: Vec<CellView>) -> NotebookEvent {
        NotebookEvent::Changed {
            rev,
            order: order.iter().map(|s| s.to_string()).collect(),
            cells,
            stale: Vec::new(),
            origin: Origin::Human,
            dirty: true,
            can_undo: true,
            can_redo: false,
        }
    }

    fn tab(cells: &[(&str, &str)]) -> Tab {
        let mut tab = Tab::default();
        tab.apply(snapshot(cells.iter().map(|(i, s)| cell(i, s)).collect()));
        tab
    }

    /// A second window's `Open` brings a snapshot in the mirror that the first window draws: what
    /// was live goes, for the host sends it again, and text on its way to the host stays.
    #[test]
    fn a_snapshot_clears_what_was_live_and_keeps_the_sent_text() {
        let mut t = tab(&[("a", "1"), ("b", "2")]);
        t.apply(changed(7, &["a", "b"], vec![cell("a", "1")]));
        t.sent("a", "12".into());
        let run = NotebookRunId::generate();
        t.apply(NotebookEvent::Running {
            run,
            cell: "a".into(),
            origin: Origin::Human,
        });
        t.apply(NotebookEvent::InputRequest {
            run,
            cell: "a".into(),
            prompt: "?".into(),
            password: false,
        });
        t.apply(NotebookEvent::RunRequested {
            run: NotebookRunId::generate(),
            agent: "ag".into(),
            cells: vec![("b".into(), "2".into())],
        });
        t.apply(NotebookEvent::Widget {
            widget: "w".into(),
            change: kubiq_proto::notebook::WidgetChange::Open { state: "{}".into() },
        });

        let mut again = snapshot(vec![cell("a", "1"), cell("b", "2")]);
        if let NotebookEvent::Snapshot { rev, .. } = &mut again {
            *rev = 7;
        }
        t.apply(again);
        assert!(t.active.is_empty() && t.questions.is_empty() && t.prompt.is_none());
        assert!(t.widgets.models.is_empty());
        assert_eq!(t.run_state(&t.cells[1]), RunState::Idle, "nothing waits");
        assert_eq!(t.cell("a").unwrap().source, "12", "the sent text stays");
        t.apply(changed(8, &["a", "b"], vec![cell("a", "12")]));
        assert_eq!(t.cell("a").unwrap().foreign, 0, "its echo is no other edit");

        // The host dropped the document and read the file again: its numbers start over.
        t.apply(snapshot(vec![cell("a", "1")]));
        assert_eq!(t.rev, 1);
        t.apply(changed(2, &["a"], vec![cell("a", "9")]));
        assert_eq!(t.cell("a").unwrap().source, "9");
    }

    /// The echo of an older text, and an output that carries it, never draw over newer typing.
    #[test]
    fn a_late_echo_is_not_somebody_elses_edit() {
        let mut t = tab(&[("a", "1")]);
        t.sent("a", "12".into());
        t.sent("a", "123".into());
        // An output of the run before: it carries the source the host held then.
        t.apply(changed(2, &["a"], vec![cell("a", "1")]));
        t.apply(changed(3, &["a"], vec![cell("a", "12")]));
        let held = t.cell("a").unwrap();
        assert_eq!(held.source, "123");
        assert_eq!((held.foreign, held.host_source()), (0, "12"));
        t.apply(changed(4, &["a"], vec![cell("a", "123")]));
        let held = t.cell("a").unwrap();
        assert_eq!((held.foreign, held.host_source()), (0, "123"));
        // Now nothing is on its way: a new source is somebody else's.
        t.apply(changed(5, &["a"], vec![cell("a", "x")]));
        assert_eq!(t.cell("a").unwrap().foreign, 1);
    }

    /// Two windows of one process each apply every event.
    #[test]
    fn an_event_applied_twice_counts_once() {
        let mut t = tab(&[("a", "1")]);
        let run = NotebookRunId::generate();
        for _ in 0..2 {
            t.apply(NotebookEvent::Running {
                run,
                cell: "a".into(),
                origin: Origin::Human,
            });
            t.apply(changed(2, &["a"], vec![cell("a", "2")]));
        }
        assert_eq!(t.active.len(), 1);
        assert_eq!(t.cell("a").unwrap().foreign, 1);
        assert_eq!(t.run_state(&t.cells[0]), RunState::Running);
    }

    #[test]
    fn the_first_run_of_the_queue_runs_and_the_others_wait() {
        let mut t = tab(&[("a", "1"), ("b", "2")]);
        let (one, two) = (NotebookRunId::generate(), NotebookRunId::generate());
        for (run, c) in [(one, "a"), (two, "b")] {
            t.apply(NotebookEvent::Running {
                run,
                cell: c.into(),
                origin: Origin::Human,
            });
        }
        assert_eq!(t.run_state(&t.cells[0]), RunState::Running);
        assert_eq!(t.run_state(&t.cells[1]), RunState::Queued);
        t.apply(NotebookEvent::Done {
            run: one,
            cell: "a".into(),
            count: Some(1),
            status: RunStatus::Ok,
        });
        assert_eq!(t.run_state(&t.cells[0]), RunState::Ok);
        assert_eq!(t.cells[0].execution_count, Some(1));
        assert_eq!(t.running().map(|r| r.cell.as_str()), Some("b"));
    }

    #[test]
    fn the_selection_follows_its_cell_and_falls_to_its_place() {
        let t = tab(&[("a", "1"), ("b", "2"), ("c", "3")]);
        let mut v = View::default();
        v.settle(&t);
        assert_eq!(v.selected.as_deref(), Some("a"));
        v.select("b");
        v.settle(&t);
        // A cell above it, then the cell itself goes.
        v.settle(&tab(&[("n", ""), ("a", "1"), ("b", "2"), ("c", "3")]));
        assert_eq!((v.selected.as_deref(), v.at), (Some("b"), 2));
        v.settle(&tab(&[("n", ""), ("a", "1"), ("c", "3")]));
        assert_eq!(v.selected.as_deref(), Some("c"));
        // A cell this window added keeps the selection until it comes.
        v.select("new");
        v.awaited = Some(("new".into(), false));
        v.settle(&t);
        assert_eq!(v.selected.as_deref(), Some("new"));
        v.settle(&tab(&[("a", "1"), ("new", "")]));
        assert!(v.awaited.is_none());
    }

    #[test]
    fn what_reads_the_cells_waits_for_the_typed_text() {
        assert!(needs_typed_text(&NotebookRequest::Save {
            strip_outputs: false,
            overwrite: false
        }));
        assert!(needs_typed_text(&NotebookRequest::Restart {
            run_all: true
        }));
        assert!(!needs_typed_text(&NotebookRequest::Interrupt));
        assert!(!needs_typed_text(&NotebookRequest::AutoNotify { on: true }));
    }

    #[test]
    fn a_kernels_language_is_the_editors_or_plain() {
        assert_eq!(language_of(Some("Python")), FileLanguage::Python);
        assert_ne!(language_of(Some("bash")), FileLanguage::Python);
        assert_eq!(language_of(Some("brainfork")), FileLanguage::Plain);
        assert_eq!(language_of(None), FileLanguage::Plain);
    }

    #[test]
    fn a_cell_stops_at_the_ends() {
        assert_eq!(moved(0, 3, true), None);
        assert_eq!(moved(2, 3, false), None);
        assert_eq!(moved(1, 3, true), Some(0));
        assert_eq!(moved(1, 3, false), Some(2));
    }
}
