//! The host half: it owns every instance, and it is the only place that does I/O.
//!
//! `spawn` starts a router thread. Each open space gets one thread, which holds its runtime and is
//! its event loop. The router never waits on an instance, and an instance never waits on another.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::{self, Line};
use crate::bundle::{self, Bundle};
use crate::canvas::Tone;
use crate::channel::{self, Calls};
use crate::dialogs::{Dialogs, Reply};
pub use crate::grants::Policy;
use crate::grants::{Asker, Grants, sha256_hex};
pub use crate::html::HtmlMode;
use crate::html::{self, HtmlHost, HtmlMessage, HtmlSink};
use crate::manifest::{Bound, Manifest};
use crate::powers::{self, CallError, Env};
pub use crate::process::WorkerMode;
use crate::proto::{
    ConsoleLine, Event, Held, HtmlInput, InstanceId, Level, Request, Source, Stats,
};
use crate::remote::{Lost, Remote, RemoteOptions};
use crate::runtime::{Entry, StateStore};
use crate::scopes::Effective;
use crate::secrets;
use crate::services::{Caller, Live, Services};
use crate::testing::Setup;
use crate::wire::ToHost;
use crate::workbench::{Desk, Workbench};
use crate::workshop::{self, Workshop};

/// Requests of one instance that wait for its loop. Over this, the router drops input.
pub const INBOX_CAP: usize = 4_096;
/// With this many requests waiting, the pages of the instance hold back what they say.
pub const PAGE_INBOX: usize = 256;
/// The sustained rate of events one instance may send, and the burst it may send at once.
pub const EVENTS_PER_SECOND: f64 = 2_000.;
pub const EVENTS_BURST: f64 = 4_000.;
/// The same for the bytes of the events. The burst holds two of the largest steps.
pub const BYTES_PER_SECOND: f64 = (16 << 20) as f64;
pub const BYTES_BURST: f64 = (64 << 20) as f64;
/// What a runtime that a reload builds may send before it has loaded. The host keeps it until then.
pub const LOAD_BYTES_CAP: usize = 64 << 20;
/// A save of the folder restarts this wait. The reload runs when it ends.
pub const RELOAD_DEBOUNCE: Duration = Duration::from_millis(150);
/// The longest the entry module may take to finish, with its top-level awaits.
pub const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const STATE_SAVE_EVERY: Duration = Duration::from_millis(300);
const STATS_EVERY: Duration = Duration::from_secs(1);
/// How the console line of a reload starts that did not load.
pub const RELOAD_FAILED: &str = "The reload failed: ";
/// How long the pages are counted after a `Request::Look`, so that the next one has numbers.
const LOOK_KEPT: Duration = Duration::from_secs(60);
/// The share of one processor that an instance may use over time, and the processor time that it
/// may use at once before the share counts. The host measures the process of the space from
/// outside and holds it back when it is over.
pub const CPU_SHARE: f64 = 0.5;
pub const CPU_BURST: Duration = Duration::from_secs(10);
/// The longest that the host holds a process back in one piece.
const CPU_PAUSE: Duration = Duration::from_secs(1);
const CPU_LOOK: Duration = Duration::from_millis(100);
/// The requests that a runtime may have without an answer. The next ones wait in the host.
const REQUESTS_AHEAD: usize = 32;
/// How long `space.onClose` may run. After it the process of the space ends, done or not.
pub const CLOSE_GRACE: Duration = Duration::from_millis(500);

/// What the application knows and the engine does not: the settings, and the folders of projects.
pub trait House: Send + Sync {
    /// What holds for the space `id` in this project.
    fn rules(&self, id: &str, project: Option<&str>) -> Effective;
    /// The folder of a project, or `None` when it is not on this machine.
    fn folder(&self, project: &str) -> Option<PathBuf>;
}

pub struct HostOptions {
    /// Without one every space is on, with every scope.
    pub house: Option<Arc<dyn House>>,
    /// Each space keeps its state, its grants and its `$data` in a folder under this one. The
    /// folder is named by the id and by the source of the code ([`data_dir`]).
    pub data_root: PathBuf,
    pub html: HtmlMode,
    /// Used in place of what `html` would build.
    pub html_host: Option<Arc<dyn HtmlHost>>,
    pub grants: Policy,
    /// `$project` for an instance that names no project.
    pub project: Option<PathBuf>,
    /// Watch a folder source and reload on a save.
    pub watch: bool,
    /// The versions of the API that this host has.
    pub lines: &'static [Line],
    /// Where a runtime lives. The default is a process for each one.
    pub worker: WorkerMode,
    /// Refuse a space with a need that this build does not meet (`Manifest::unmet`). The tests of a
    /// space draw nothing, so they turn it off.
    pub needs: bool,
    /// The share of one processor for each instance, and what it may use at once before that.
    pub cpu_share: f64,
    pub cpu_burst: Duration,
    /// Kubiq itself: projects, tasks and agents. Without one each call of that power fails.
    pub workbench: Option<Arc<dyn Workbench>>,
    /// What stands behind the powers of API 0.5. Without one of them each call of it fails.
    pub services: Services,
    /// Where the spaces of the user are. Without it each `Request::Work` is refused.
    pub workshop: Option<workshop::Config>,
}

impl HostOptions {
    pub fn new(data_root: impl Into<PathBuf>) -> HostOptions {
        HostOptions {
            house: None,
            data_root: data_root.into(),
            html: HtmlMode::Stub,
            html_host: None,
            grants: Policy::Ask,
            project: None,
            watch: true,
            lines: api::lines(),
            worker: WorkerMode::default(),
            needs: true,
            cpu_share: CPU_SHARE,
            cpu_burst: CPU_BURST,
            workbench: None,
            services: Services::default(),
            workshop: None,
        }
    }
}

/// The data folder of the code `identity` with the id `id`.
///
/// Anybody can write an id into a manifest, so the id alone opens nothing. Each source has a folder
/// of its own under the one of the id. All versions of a signed package have one folder.
pub fn data_dir(root: &Path, id: &str, identity: &str) -> PathBuf {
    root.join(id).join(&sha256_hex(identity.as_bytes())[..32])
}

/// The newest version of a signed package that ran, in its data folder. `$data` does not reach it.
const NEWEST: &str = "newest-version";

fn newest_run(dir: &Path) -> Option<semver::Version> {
    let text = std::fs::read_to_string(dir.join(NEWEST)).ok()?;
    semver::Version::parse(text.trim()).ok()
}

/// The version of a signed package. `None` for all other code, which has no order.
fn signed_version(bundle: &Bundle, manifest: &Manifest) -> Option<semver::Version> {
    bundle.signer()?;
    semver::Version::parse(&manifest.space.version).ok()
}

/// The interface's end. Dropping it stops the host and every instance.
pub struct Client {
    pub tx: flume::Sender<Request>,
    pub rx: flume::Receiver<Event>,
}

enum Msg {
    Ui(Request),
    /// The user pressed or typed on this page, which the host draws.
    Pressed(String),
    Html(HtmlMessage),
    Answer(u64, Result<Value, CallError>),
    /// A program of the space has output, or a list of Kubiq changed (`Remote::output`).
    Output(u64),
    /// A dialog of Kubiq opened, or nobody waits for it now (`Remote::show_dialogs`).
    Dialogs,
    /// A frame of the worker of one generation, or the end of its pipe, and its bytes.
    Worker(u64, usize, Result<ToHost, Lost>),
    Changed,
    /// The keychain did not remove a secret, and why.
    Stays(String),
    Stop,
}

struct Handle {
    path: PathBuf,
    inbox: flume::Sender<Msg>,
    queued: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
    kill: Arc<AtomicBool>,
    calls: Arc<Calls>,
}

struct Common {
    options: HostOptions,
    workshop: Option<Workshop>,
    html: Arc<dyn HtmlHost>,
    events: flume::Sender<Event>,
    theme: Mutex<(bool, BTreeMap<String, String>)>,
    /// The instances with `Request::Watch` on. The numbers of pages are collected while there is
    /// one.
    watching: Mutex<HashSet<InstanceId>>,
}

impl Common {
    fn watch(&self, instance: InstanceId, on: bool) {
        let mut watching = self.watching.lock().unwrap();
        let before = !watching.is_empty();
        match on {
            true => watching.insert(instance),
            false => watching.remove(&instance),
        };
        let now = !watching.is_empty();
        if now != before {
            self.html.watch_stats(now);
        }
    }
}

/// The numbers of the pages of this space, while somebody counts them.
fn pages_of(common: &Common, id: InstanceId) -> Option<crate::html_stats::HtmlStats> {
    let mut html = common.html.stats()?;
    html.pages.retain(|page| page.instance == id);
    Some(html)
}

type Table = Arc<Mutex<HashMap<InstanceId, Handle>>>;

pub fn spawn(options: HostOptions) -> Client {
    let (tx, requests) = flume::unbounded::<Request>();
    let (events, rx) = flume::unbounded::<Event>();
    let (page_tx, pages) = flume::unbounded::<HtmlMessage>();
    let table: Table = Arc::default();
    let html = options
        .html_host
        .clone()
        .unwrap_or_else(|| html::build(options.html));
    let busy_table = table.clone();
    html.attach(HtmlSink {
        messages: page_tx,
        events: events.clone(),
        busy: Arc::new(move |instance| {
            let table = busy_table.lock().unwrap();
            table
                .get(&instance)
                .is_some_and(|h| h.queued.load(Ordering::Relaxed) >= PAGE_INBOX)
        }),
    });
    let workshop = options.workshop.clone();
    let workshop = workshop.map(|config| Workshop::start(config, events.clone()));
    let common = Arc::new(Common {
        options,
        workshop,
        html,
        events,
        theme: Mutex::default(),
        watching: Mutex::default(),
    });

    // What a page says goes to the instance that owns the surface.
    let pages_table = table.clone();
    let _ = std::thread::Builder::new()
        .name("spaces-pages".into())
        .spawn(move || {
            for message in pages.iter() {
                let instance = match &message {
                    HtmlMessage::Emit { instance, .. } | HtmlMessage::Call { instance, .. } => {
                        *instance
                    }
                };
                if let Some(handle) = pages_table.lock().unwrap().get(&instance) {
                    handle.queued.fetch_add(1, Ordering::Relaxed);
                    let _ = handle.inbox.send(Msg::Html(message));
                }
            }
        });

    let _ = std::thread::Builder::new()
        .name("spaces-router".into())
        .spawn(move || {
            for request in requests.iter() {
                route(&common, &table, request);
            }
            // The interface is gone. Stop every step and every loop.
            if let Some(workshop) = &common.workshop {
                workshop.cancel_all();
            }
            for (_, handle) in table.lock().unwrap().drain() {
                handle.kill.store(true, Ordering::Relaxed);
                let _ = handle.inbox.send(Msg::Stop);
            }
        });
    Client { tx, rx }
}

fn tell(table: &Table, instance: InstanceId, msg: Msg) {
    if let Some(handle) = table.lock().unwrap().get(&instance) {
        let _ = handle.inbox.send(msg);
    }
}

fn route(common: &Arc<Common>, table: &Table, request: Request) {
    match &request {
        Request::Theme { dark, tokens } => {
            *common.theme.lock().unwrap() = (*dark, tokens.clone());
            common.html.theme(*dark, tokens);
            for handle in table.lock().unwrap().values() {
                let _ = handle.inbox.send(Msg::Ui(request.clone()));
            }
            return;
        }
        Request::Rules => {
            for handle in table.lock().unwrap().values() {
                let _ = handle.inbox.send(Msg::Ui(Request::Rules));
            }
            return;
        }
        // The page host takes these two itself. They never enter a script.
        Request::HtmlSize {
            instance,
            surface,
            w,
            h,
            scale,
        } => {
            return common.html.size(*instance, surface, *w, *h, *scale);
        }
        Request::HtmlInput {
            instance,
            surface,
            input,
        } => {
            if matches!(input, HtmlInput::Up { .. } | HtmlInput::Key { .. }) {
                tell(table, *instance, Msg::Pressed(surface.clone()));
            }
            return common.html.input(*instance, surface, input);
        }
        Request::Work {
            ticket,
            project,
            op,
        } => {
            let (ticket, op) = (*ticket, op.clone());
            let options = &common.options;
            let house = options.house.as_ref();
            let setup = Setup {
                project: project.as_ref().zip(house).and_then(|(p, h)| h.folder(p)),
                worker: options.worker.clone(),
                // Nobody sees a card in a test, so it gets what the user has allowed already.
                saved: Some(options.data_root.clone()),
                house: house.cloned().map(|h| (h, project.clone())),
            };
            match &common.workshop {
                Some(workshop) => {
                    let open = table.lock().unwrap();
                    workshop.ask(
                        ticket,
                        setup,
                        op,
                        open.values().map(|h| h.path.clone()).collect(),
                    );
                }
                None => {
                    let result = Err("This host has no library of spaces.".into());
                    let _ = common.events.send(Event::Work { ticket, result });
                }
            }
            return;
        }
        // A host is of one window, so the ticket is one of the window that asks.
        Request::CancelWork { ticket } => {
            if let Some(workshop) = &common.workshop {
                workshop.cancel(*ticket);
            }
            return;
        }
        _ => {}
    }
    let Some(instance) = request.instance() else {
        return;
    };
    let mut table_guard = table.lock().unwrap();
    if let Request::Open { path, project, .. } = &request {
        if table_guard.contains_key(&instance) {
            let line = ConsoleLine {
                level: Level::System,
                text: format!("The instance {instance} is open."),
                at: 0,
                origin: None,
                stack: None,
            };
            let _ = common.events.send(Event::Console { instance, line });
            return;
        }
        let (inbox, inbox_rx) = flume::unbounded();
        let handle = Handle {
            path: PathBuf::from(path),
            inbox: inbox.clone(),
            queued: Arc::default(),
            dropped: Arc::default(),
            kill: Arc::default(),
            calls: Arc::new(Calls::new(instance, common.events.clone())),
        };
        let (path, project, common2, queued, dropped, kill) = (
            PathBuf::from(path),
            project.clone(),
            common.clone(),
            handle.queued.clone(),
            handle.dropped.clone(),
            handle.kill.clone(),
        );
        let (events, table) = (common.events.clone(), table.clone());
        let (common3, calls, rest) = (common.clone(), handle.calls.clone(), handle.calls.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("space-{instance}"))
            .spawn(move || {
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Instance::new(
                        instance, path, project, common2, inbox, queued, dropped, kill, calls,
                    )
                    .run(inbox_rx)
                }));
                if ran.is_err() {
                    let _ = events.send(Event::Crashed {
                        instance,
                        reason: "The host failed inside this instance.".into(),
                    });
                }
                common3.watch(instance, false);
                table.lock().unwrap().remove(&instance);
                // The router takes no more calls for it, so these are the last ones.
                rest.end(None);
                let _ = events.send(Event::Closed { instance });
            });
        match spawned {
            Ok(_) => {
                table_guard.insert(instance, handle);
            }
            Err(e) => {
                let _ = common.events.send(Event::Crashed {
                    instance,
                    reason: format!("Cannot start a thread: {e}"),
                });
            }
        }
        return;
    }
    let handle = table_guard.get(&instance);
    if let Request::Call { ask, .. } = &request {
        let why = match handle {
            Some(h) if h.queued.load(Ordering::Relaxed) >= INBOX_CAP => {
                Some("The space is busy: too many requests wait.")
            }
            Some(_) => None,
            None => Some("The space is not open."),
        };
        if let Some(why) = why {
            let _ = common.events.send(channel::failed(instance, *ask, why));
            return;
        }
    }
    let Some(handle) = handle else {
        return;
    };
    if let Request::Call { ask, .. } = &request {
        handle.calls.open(*ask);
    }
    let control = matches!(
        request,
        Request::Close { .. }
            | Request::Reload { .. }
            | Request::Consent { .. }
            | Request::Permissions { .. }
            | Request::Answer { .. }
            | Request::Picked { .. }
            | Request::Unpick { .. }
    );
    if !control && handle.queued.load(Ordering::Relaxed) >= INBOX_CAP {
        handle.dropped.fetch_add(1, Ordering::Relaxed);
        // The inbox can fill after the look above.
        if let Request::Call { ask, .. } = &request {
            handle
                .calls
                .fail(*ask, "The space is busy: too many requests wait.");
        }
        if let Request::Nsh {
            surface,
            said: crate::nsh::Said::Call { call, .. },
            ..
        } = request
        {
            let why = "The space is busy: too many requests wait.";
            let _ = common.events.send(no_answer(instance, surface, call, why));
        }
        return;
    }
    handle.queued.fetch_add(1, Ordering::Relaxed);
    let _ = handle.inbox.send(Msg::Ui(request));
}

/// The answer to a call of an NSH view that no program takes. Without it the call waits for ever.
fn no_answer(instance: InstanceId, surface: String, call: u64, why: &str) -> Event {
    Event::NshTold {
        instance,
        surface,
        told: crate::nsh::Told::Answer {
            call,
            ok: false,
            data: why.into(),
        },
    }
}

/// The state in a data folder. All that run from one source at the same time hold the same one, also
/// in two windows, so that no save of one takes away what another wrote.
fn shared_state(dir: &Path) -> Arc<Mutex<StateStore>> {
    static HELD: Mutex<BTreeMap<PathBuf, Weak<Mutex<StateStore>>>> = Mutex::new(BTreeMap::new());
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = held.get(dir).and_then(Weak::upgrade) {
        return state;
    }
    held.retain(|_, state| state.strong_count() > 0);
    let text = std::fs::read_to_string(dir.join("state.json")).unwrap_or_default();
    let state = Arc::new(Mutex::new(StateStore::from_json(&text)));
    held.insert(dir.to_path_buf(), Arc::downgrade(&state));
    state
}

/// Where one source of code keeps what it stores. A reload of a changed package is another source.
#[derive(Clone)]
struct Home {
    dir: PathBuf,
    caller: Caller,
    /// The fingerprint of the signer, for the inspector.
    signer: Option<String>,
    state: Arc<Mutex<StateStore>>,
    /// The instances that the user selected, and the agents of the space. Other code does not get
    /// them, because it has another home.
    live: Arc<Live>,
}

/// A loaded or loading runtime of the instance.
struct Slot {
    remote: Remote,
    home: Home,
    /// Set until the entry module has finished.
    loading: Option<Instant>,
    reload: bool,
    /// Events of a runtime that is not shown yet.
    buffer: Vec<Event>,
    buffer_bytes: usize,
}

/// What `prepare` read, kept while the consent card is open.
struct Prepared {
    home: Home,
    bundle: Arc<Bundle>,
    manifest: Manifest,
    line: &'static Line,
    grants: Grants,
    /// What the user selected for the space before, for the card.
    held: Vec<Held>,
    /// A person opened the card again. They can close it with no change.
    review: bool,
    reload: bool,
    /// When the load began, for `Event::Ready`.
    began: Instant,
}

struct Instance {
    id: InstanceId,
    path: PathBuf,
    /// The project of `Request::Open`. [`Instance::project`] is the one that counts.
    opened_in: Option<String>,
    /// `space.scope` of the last manifest that read.
    bound: Bound,
    /// `space.id` of the last manifest that read, and the rules that the runtime runs under.
    rules: Option<(String, Effective)>,
    common: Arc<Common>,
    inbox: flume::Sender<Msg>,
    queued: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
    kill: Arc<AtomicBool>,
    calls: Arc<Calls>,
    opened: Instant,

    current: Option<Slot>,
    next: Option<Slot>,
    awaiting: Option<Prepared>,
    crashed: bool,
    generation: u64,
    /// Of the runtime in use, or of the last one. `None` before the first launch.
    home: Option<Home>,
    theme: (bool, BTreeMap<String, String>),
    watcher: Option<notify::RecommendedWatcher>,
    watched: Option<PathBuf>,
    reload_at: Option<Instant>,
    saved_at: Instant,
    stats_at: Instant,
    stats_events: u64,
    tokens: f64,
    byte_tokens: f64,
    tokens_at: Instant,
    slow_said: Option<Instant>,
    /// When a page last opened a file of the project.
    link_at: Option<Instant>,
    /// The last press of the user on a page, until it opens a link.
    pressed: Option<(String, Instant)>,
    /// The runtime in use has until then to run `space.onClose`. Then the new one takes over.
    swap_by: Option<Instant>,
    /// The inspector waits for the answer of the worker.
    inspecting: bool,
    /// So do these agents, each with its `ask`.
    looking: Vec<u64>,
    /// The last `Request::Look`, while the pages are counted for it.
    looked: Option<Instant>,
    /// The numbers of the last second, for a look. The rates in them need two moments.
    measured: Stats,
    /// A panel shows the numbers: report each second, and with the counts of the heap.
    watch: (bool, bool),
    /// Processor time that the instance may still use, in seconds.
    cpu_tokens: f64,
    cpu_at: Instant,
    /// The processor time of each worker when the host last looked, by generation.
    cpu_seen: HashMap<u64, Duration>,
    cpu_said: Option<Instant>,
    paused: Duration,
    /// Requests that wait for the runtime in use to answer the one before.
    backlog: VecDeque<Msg>,
}

impl Instance {
    #[allow(clippy::too_many_arguments)]
    fn new(
        id: InstanceId,
        path: PathBuf,
        opened_in: Option<String>,
        common: Arc<Common>,
        inbox: flume::Sender<Msg>,
        queued: Arc<AtomicUsize>,
        dropped: Arc<AtomicUsize>,
        kill: Arc<AtomicBool>,
        calls: Arc<Calls>,
    ) -> Instance {
        let theme = common.theme.lock().unwrap().clone();
        let burst = common.options.cpu_burst.as_secs_f64();
        let now = Instant::now();
        Instance {
            id,
            path,
            opened_in,
            bound: Bound::default(),
            rules: None,
            common,
            inbox,
            queued,
            dropped,
            kill,
            calls,
            opened: now,
            current: None,
            next: None,
            awaiting: None,
            crashed: false,
            generation: 0,
            home: None,
            theme,
            watcher: None,
            watched: None,
            reload_at: None,
            saved_at: now,
            stats_at: now,
            stats_events: 0,
            tokens: EVENTS_BURST,
            byte_tokens: BYTES_BURST,
            tokens_at: now,
            slow_said: None,
            link_at: None,
            pressed: None,
            swap_by: None,
            inspecting: false,
            looking: Vec::new(),
            looked: None,
            measured: Stats::default(),
            watch: (false, false),
            cpu_tokens: burst,
            cpu_at: now,
            cpu_seen: HashMap::new(),
            cpu_said: None,
            paused: Duration::ZERO,
            backlog: VecDeque::new(),
        }
    }

    /// The project that the space runs in. One with `scope = "app"` runs in none.
    fn project(&self) -> Option<&str> {
        self.opened_in.as_deref().filter(|_| !self.bound.is_app())
    }

    /// `$project` of this instance.
    fn project_folder(&self) -> Option<PathBuf> {
        if self.bound.is_app() {
            return None;
        }
        let options = &self.common.options;
        match (self.project(), &options.house) {
            (Some(project), Some(house)) => house.folder(project),
            _ => options.project.clone(),
        }
    }

    fn rules_for(&self, id: &str) -> Effective {
        let house = self.common.options.house.as_ref();
        house
            .map(|h| h.rules(id, self.project()))
            .unwrap_or_default()
    }

    /// The settings changed. A power that was taken away must be gone at once, with its programs and
    /// its pages, so the runtime ends here and another one starts under the new rules.
    fn rules_changed(&mut self) {
        let Some((id, old)) = self.rules.clone() else {
            return;
        };
        if self.rules_for(&id) == old {
            return;
        }
        self.reload_at = None;
        self.next = None;
        self.swap_by = None;
        // The card on the screen asks under the old rules, so a new one follows.
        let waited = self.awaiting.take().is_some();
        // One that a person has to start again stays as it is until then.
        if let Some(slot) = &self.current {
            // An NSH view runs in the interface, so it ends here too.
            for surface in slot.remote.views() {
                self.emit(Event::SurfaceClosed {
                    instance: self.id,
                    surface,
                });
            }
            self.retire(slot);
        }
        let ran = self.current.take().is_some() || waited || !self.crashed || !old.enabled;
        self.save_state();
        if ran {
            self.say(
                Level::System,
                "The settings for this space changed. Starting again.",
            );
            self.prepare(true, false);
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.common.events.send(event);
    }

    fn say(&self, level: Level, text: impl Into<String>) {
        let line = ConsoleLine {
            level,
            text: text.into(),
            at: self.opened.elapsed().as_millis() as u64,
            origin: None,
            stack: None,
        };
        self.emit(Event::Console {
            instance: self.id,
            line,
        });
    }

    /// Wait until the budget holds this many events and bytes. An instance that sends faster than
    /// the rate waits here, on its own thread, so only that instance slows down.
    ///
    /// One step sends 32 MiB at most and each wait pays the whole debt, so a wait is about two
    /// seconds at most.
    fn pace(&mut self, events: usize, bytes: usize) {
        // The bytes of a step come before its events do, and they count when they come.
        if events == 0 && bytes == 0 {
            return;
        }
        let now = Instant::now();
        let passed = now.duration_since(self.tokens_at).as_secs_f64();
        self.tokens_at = now;
        self.tokens = (self.tokens + passed * EVENTS_PER_SECOND).min(EVENTS_BURST) - events as f64;
        self.byte_tokens =
            (self.byte_tokens + passed * BYTES_PER_SECOND).min(BYTES_BURST) - bytes as f64;
        let debt = (-self.tokens / EVENTS_PER_SECOND).max(-self.byte_tokens / BYTES_PER_SECOND);
        if debt > 0. {
            if self
                .slow_said
                .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
            {
                self.slow_said = Some(now);
                self.say(Level::System, format!("More than {EVENTS_PER_SECOND} messages or {} MiB in one second. The messages are slowed down.", BYTES_PER_SECOND as usize >> 20));
            }
            let until = now + Duration::from_secs_f64(debt);
            while Instant::now() < until && !self.kill.load(Ordering::Relaxed) {
                let left = until.saturating_duration_since(Instant::now());
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
        }
    }

    /// Send a batch of a runtime's events, at the rate that the instance has.
    fn forward(&mut self, (events, bytes, frames): (Vec<Event>, usize, usize)) {
        self.pace(frames, bytes);
        self.send_all(events);
    }

    /// Count the processor time that the workers used since the last look, and hold them back
    /// when the instance is over its share. The time is measured from outside, so a worker
    /// cannot change it.
    fn budget(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.cpu_at) < CPU_LOOK {
            return;
        }
        let mut used = 0.;
        let mut live = Vec::new();
        for slot in self.current.iter().chain(self.next.iter()) {
            let Some(cpu) = slot.remote.cpu() else {
                continue;
            };
            let generation = slot.remote.generation();
            let before = self.cpu_seen.insert(generation, cpu).unwrap_or(cpu);
            used += cpu.saturating_sub(before).as_secs_f64();
            live.push(generation);
        }
        self.cpu_seen.retain(|g, _| live.contains(g));
        let passed = now.duration_since(self.cpu_at).as_secs_f64();
        self.cpu_at = now;
        let (share, burst) = (
            self.common.options.cpu_share.max(0.01),
            self.common.options.cpu_burst.as_secs_f64(),
        );
        self.cpu_tokens = (self.cpu_tokens + passed * share).min(burst) - used;
        if self.cpu_tokens >= 0. {
            return;
        }
        let debt = Duration::from_secs_f64(-self.cpu_tokens / share).min(CPU_PAUSE);
        let mut held = false;
        for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
            held |= slot.remote.pause(now + debt);
        }
        if held {
            self.paused += debt;
            if self
                .cpu_said
                .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
            {
                self.cpu_said = Some(now);
                self.say(Level::System, format!("More than {} % of one processor used for a long time. The script is slowed down to that share.", (share * 100.) as u32));
            }
        }
    }

    fn send_all(&self, events: Vec<Event>) {
        for event in events {
            // One call has one answer.
            if let Event::Called { ask, .. } = &event
                && !self.calls.close(*ask)
            {
                continue;
            }
            let _ = self.common.events.send(event);
        }
    }

    /// Read the source and its manifest, and ask for consent when an ask has no answer.
    fn prepare(&mut self, reload: bool, review: bool) {
        let began = Instant::now();
        let lines = self.common.options.lines;
        let read = (|| -> anyhow::Result<(Arc<Bundle>, Manifest, &'static Line)> {
            let bundle = Arc::new(Bundle::open(&self.path)?);
            let manifest = bundle.manifest()?;
            let api = manifest.space.api.as_deref();
            let line = api::pick(lines, api).map_err(anyhow::Error::msg)?;
            // A folder is work in progress. A package would change under its user with each Kubiq.
            if api.is_none() && bundle.source() == Source::Package {
                anyhow::bail!(api::missing(line));
            }
            if let Some(why) = manifest.unmet().filter(|_| self.common.options.needs) {
                anyhow::bail!(why);
            }
            Ok((bundle, manifest, line))
        })();
        let (bundle, manifest, line) = match read {
            Ok(x) => x,
            Err(e) => return self.load_failed(format!("{e:#}"), reload),
        };
        // Before the rules, the folder and the grants, because each of them goes by the project.
        if self.bound != manifest.space.scope {
            self.bound = manifest.space.scope;
            // The runtime in use has the folder, the rules and the agents of its old scope. So it
            // ends here, also when the new one waits for the user or does not load.
            self.next = None;
            self.swap_by = None;
            if let Some(slot) = self.current.take() {
                self.retire(&slot);
                self.save_state();
                self.say(
                    Level::System,
                    "The scope of this space changed. Starting again.",
                );
            }
        }
        let source = bundle.source();
        let options = &self.common.options;
        let identity = bundle.identity();
        let dir = data_dir(&options.data_root, &manifest.space.id, &identity);
        self.emit(Event::Opened {
            instance: self.id,
            manifest: Box::new(manifest.clone()),
            source,
            signer: bundle.signer().map(|s| s.fingerprint()),
            keeps: !secrets::held(&dir, &manifest).is_empty(),
        });
        let rules = self.rules_for(&manifest.space.id);
        self.rules = Some((manifest.space.id.clone(), rules.clone()));
        if !rules.enabled {
            let why = "This space is off in the settings of Kubiq. Turn it on in Settings, Spaces, and reload it.";
            // Not even the last version that loaded may go on.
            self.next = None;
            if let Some(slot) = self.current.take() {
                self.retire(&slot);
            }
            return self.load_failed(why.into(), false);
        }
        let options = &self.common.options;
        let home = match &self.home {
            // The same code as before, or the same folder: the new runtime goes on with its state.
            Some(home) if home.dir == dir => home.clone(),
            _ => {
                let others = dir.parent().and_then(|id| std::fs::read_dir(id).ok());
                if !dir.exists() && others.is_some_and(|mut o| o.next().is_some()) {
                    self.say(Level::System, "Other code with this space id has data on this machine. This code starts with none of it and requires its own permissions.");
                }
                Home {
                    state: shared_state(&dir),
                    live: Arc::new(Live::new(dir.clone())),
                    caller: Caller::at(&manifest.space, &dir),
                    dir,
                    signer: bundle.signer().map(|s| s.fingerprint()),
                }
            }
        };
        if source == Source::Folder
            && options.watch
            && self.watched.as_deref() != Some(bundle.path())
        {
            self.watch(bundle.path());
        }
        let mut asker = Asker::new(identity, self.project_folder().as_deref());
        // The signature holds for every version for ever, also for one with a known fault.
        asker.older = signed_version(&bundle, &manifest)
            .zip(newest_run(&home.dir))
            .filter(|(this, newest)| this.cmp_precedence(newest).is_lt())
            .map(|(this, newest)| (this.to_string(), newest.to_string()));
        let mut grants = Grants::load(&manifest, &home.dir, self.common.options.grants, &asker);
        grants.turn_off(rules.off);
        let mut held = home.live.picks.held(&grants);
        held.extend(secrets::held(&home.dir, &manifest));
        if review {
            grants.reopen();
        }
        let open = grants.open();
        let prepared = Prepared {
            home,
            bundle,
            manifest,
            line,
            grants,
            held,
            review,
            reload,
            began,
        };
        // A person can also open the card to remove a secret that no row asks for now.
        if open.is_empty() && !(review && !prepared.held.is_empty()) {
            self.launch(prepared);
        } else {
            self.awaiting = Some(prepared);
            self.ask();
        }
    }

    /// Show the card with the rows that wait for an answer.
    fn ask(&self) {
        let Some(prepared) = &self.awaiting else {
            return;
        };
        let rows = prepared.grants.open();
        let proxy = powers::proxied() && rows.iter().any(|r| r.namespace == "http");
        self.emit(Event::Consent {
            instance: self.id,
            rows,
            proxy,
            held: prepared.held.clone(),
        });
    }

    fn watch(&mut self, root: &Path) {
        use notify::Watcher;
        let (inbox, base) = (self.inbox.clone(), root.to_path_buf());
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if matches!(event.kind, notify::EventKind::Access(_)) {
                return;
            }
            let ours = event.paths.iter().any(|p| {
                p.strip_prefix(&base)
                    .map(|rel| !bundle::ignored_path(rel))
                    .unwrap_or(false)
            });
            if ours {
                let _ = inbox.send(Msg::Changed);
            }
        });
        match watcher.and_then(|mut w| w.watch(root, notify::RecursiveMode::Recursive).map(|_| w)) {
            Ok(w) => {
                self.watcher = Some(w);
                self.watched = Some(root.to_path_buf());
            }
            Err(e) => self.say(
                Level::System,
                format!("The folder is not watched: {e}. Reload by hand."),
            ),
        }
    }

    fn settings(&self, manifest: &Manifest, dir: &Path) -> Value {
        let mut settings = serde_json::to_value(&manifest.settings).unwrap_or_else(|_| json!({}));
        let user = std::fs::read(dir.join("settings.json")).ok();
        if let (Some(Value::Object(user)), Some(all)) = (
            user.and_then(|b| serde_json::from_slice(&b).ok()),
            settings.as_object_mut(),
        ) {
            for (k, v) in user {
                // A user's value counts only for a setting the manifest has.
                if all.contains_key(&k) {
                    all.insert(k, v);
                }
            }
        }
        settings
    }

    /// Build a runtime and start the entry module. On a reload the runtime in use keeps running.
    fn launch(&mut self, prepared: Prepared) {
        let version = &prepared.manifest.space.version;
        if prepared.grants.refused_start() {
            let why = format!(
                "Version {version} is older than the one that ran here before. Not started without this permission."
            );
            return self.load_failed(why, prepared.reload);
        }
        let home = prepared.home;
        if let Some(this) = signed_version(&prepared.bundle, &prepared.manifest)
            && newest_run(&home.dir).is_none_or(|n| this.cmp_precedence(&n).is_gt())
        {
            // Before the first step, so a version that stops at once counts too.
            let saved = std::fs::create_dir_all(&home.dir).and_then(|_| {
                powers::write_atomic(&home.dir.join(NEWEST), this.to_string().as_bytes())
            });
            if let Err(e) = saved {
                self.say(Level::System, format!("The version was not saved: {e}. An older one will start without a confirmation."));
            }
        }
        let settings = self.settings(&prepared.manifest, &home.dir);
        let unchecked: Vec<String> = prepared
            .manifest
            .libs
            .iter()
            .filter(|(_, lib)| lib.sha256.is_none())
            .map(|(name, _)| name.clone())
            .collect();
        let line = prepared.line;
        let unversioned = prepared.manifest.space.api.is_none();
        if !prepared.grants.allowed(crate::grants::AGENTS_HEADLESS) {
            home.live.runs.end_headless(&self.common.options.services);
        }
        self.generation += 1;
        let inbox = self.inbox.clone();
        let notice = Arc::new(move || {
            let _ = inbox.send(Msg::Dialogs);
        });
        let dialogs = Dialogs::new(home.dir.clone(), self.generation, notice);
        let env = Arc::new(Env {
            bundle: prepared.bundle,
            line,
            manifest: prepared.manifest,
            grants: prepared.grants,
            data: home.dir.join("files"),
            project: self.project_folder(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            desk: Desk::new(self.common.options.workbench.clone()),
            services: self.common.options.services.clone(),
            live: home.live.clone(),
            dialogs: Arc::new(dialogs),
        });
        let (inbox, output, heard) = (self.inbox.clone(), self.inbox.clone(), self.inbox.clone());
        let (reload, began) = (prepared.reload, prepared.began);
        let generation = self.generation;
        let built = Remote::start(RemoteOptions {
            instance: self.id,
            env,
            state: home.state.clone(),
            html: self.common.html.clone(),
            answers: Arc::new(move |call, result| {
                let _ = inbox.send(Msg::Answer(call, result));
            }),
            output: Arc::new(move |program| {
                let _ = output.send(Msg::Output(program));
            }),
            heard: Arc::new(move |bytes, frame| {
                let _ = heard.send(Msg::Worker(generation, bytes, frame));
            }),
            generation,
            reloaded: reload,
            theme: self.theme.clone(),
            settings,
            opened: self.opened,
            mode: self.common.options.worker.clone(),
        });
        let mut remote = match built {
            Ok(remote) => remote,
            Err(e) => return self.load_failed(e, reload),
        };
        if unversioned {
            remote.system(&format!(
                "{} Running with API {}, the newest one. `pack` refuses it.",
                api::missing(line),
                line.version
            ));
        }
        for name in unchecked {
            remote.system(&format!("libs.{name} has no sha256 in space.toml, so a changed file is not noticed. `pack` refuses it. Pin the libraries to add it."));
        }
        let slot = Slot {
            remote,
            home,
            loading: Some(began),
            reload,
            buffer: Vec::new(),
            buffer_bytes: 0,
        };
        if self.current.is_some() {
            self.next = Some(slot);
        } else {
            self.common.html.live(self.id, generation);
            self.crashed = false;
            self.leave_home(Some(&slot.home));
            self.home = Some(slot.home.clone());
            self.current = Some(slot);
            self.common
                .watch(self.id, self.watch.0 || self.looked.is_some());
        }
    }

    fn load_failed(&mut self, reason: String, reload: bool) {
        if self.current.is_some() && reload {
            self.say(Level::Error, format!("{RELOAD_FAILED}{reason}"));
            self.say(
                Level::System,
                "The last version that loaded is still running.",
            );
        } else {
            self.say(Level::Error, reason.clone());
            self.crashed = true;
            self.emit(Event::Crashed {
                instance: self.id,
                reason,
            });
        }
    }

    /// Take back one selected instance or a secret. The check of the next call looks again.
    fn unpick(&mut self, key: &str) {
        let Home {
            dir, caller, live, ..
        } = match (&mut self.awaiting, &self.home) {
            (Some(prepared), _) => {
                prepared.held.retain(|h| h.key != key);
                prepared.home.clone()
            }
            (None, Some(home)) => home.clone(),
            _ => return,
        };
        if let Some(name) = secrets::name_of(key) {
            return self.forget_secret(name.to_string(), caller, dir);
        }
        if let Err(e) = live.picks.forget(key) {
            self.say(
                Level::Error,
                format!("The selection was not removed: {}", e.kind()),
            );
        }
    }

    /// Remove a secret on a thread, because the keychain can wait for a person.
    fn forget_secret(&self, name: String, caller: Caller, dir: PathBuf) {
        let Some(vault) = self.common.options.services.vault.clone() else {
            return;
        };
        let inbox = self.inbox.clone();
        let spawned = std::thread::Builder::new()
            .name("space-secret".into())
            .spawn(move || {
                if let Err(why) = secrets::forget(&vault, &caller, &dir, &name) {
                    let _ = inbox.send(Msg::Stays(why));
                }
            });
        if let Err(e) = spawned {
            let _ = self.inbox.send(Msg::Stays(e.kind().to_string()));
        }
    }

    /// A secret that the user removed is still there. The card gets its line back.
    fn secret_stays(&mut self, why: &str) {
        let text = format!("The secret was not removed: {why}");
        self.say(Level::Error, text.clone());
        self.emit(Event::Toast {
            instance: self.id,
            tone: Tone::Danger,
            text,
            id: None,
        });
        if let Some(prepared) = &mut self.awaiting {
            prepared.held.retain(|h| secrets::name_of(&h.key).is_none());
            let secrets = secrets::held(&prepared.home.dir, &prepared.manifest);
            prepared.held.extend(secrets);
            self.ask();
        }
    }

    /// The runtime of `slot` goes, so its open dialog has nobody who waits.
    fn retire(&self, slot: &Slot) {
        if let Some(pick) = slot.remote.open_pick() {
            self.emit(Event::PickOver {
                instance: self.id,
                pick,
            });
        }
        self.calls.end(Some(slot.remote.generation()));
        // The next runtime says what it has. Until then there is nothing.
        if slot.remote.talks_to_agents() {
            self.emit(Event::Channel {
                instance: self.id,
                channel: Default::default(),
            });
        }
    }

    /// Give the call of an agent to the script. What does not run gets its answer here.
    fn call(&mut self, ask: u64, function: &str, args: Value, agent: &str) {
        let given = match &mut self.current {
            Some(slot) if slot.loading.is_none() => {
                self.calls.given(ask, slot.remote.generation());
                slot.remote.call_function(ask, function, args, agent)
            }
            Some(_) => Err("The space is not ready. It starts now.".into()),
            None => Err("The space does not run.".into()),
        };
        if let Err(why) = given {
            self.calls.fail(ask, &why);
        }
    }

    /// Give a request to the runtime in use.
    fn request(&mut self, request: Request) -> bool {
        match request {
            Request::Close { .. } => return false,
            Request::Rules => self.rules_changed(),
            Request::Nsh { surface, said, .. } => {
                let open = match &said {
                    crate::nsh::Said::Call { call, .. } => Some(*call),
                    _ => None,
                };
                let mut payload = serde_json::to_value(said).unwrap_or_default();
                payload["surface"] = surface.clone().into();
                match &mut self.current {
                    Some(slot) => slot.remote.deliver("nsh", &payload),
                    None => {
                        if let Some(call) = open {
                            self.emit(no_answer(self.id, surface, call, "The space does not run."));
                        }
                    }
                }
            }
            Request::Open { .. } | Request::HtmlSize { .. } | Request::HtmlInput { .. } => {}
            Request::Consent {
                grants, remember, ..
            } => {
                if self
                    .awaiting
                    .as_ref()
                    .is_some_and(|p| p.grants.stale(&grants))
                {
                    self.say(Level::System, "The permissions in the manifest changed while the card was open. The answer was not used.");
                    self.ask();
                } else if let Some(mut prepared) = self.awaiting.take() {
                    let dir = prepared.home.dir.clone();
                    // The time a person took to answer is not load time.
                    prepared.began = Instant::now();
                    if let Err(e) = prepared.grants.answer(&grants, remember, &dir) {
                        self.say(Level::System, format!("The answers were not saved: {e}"));
                    }
                    self.launch(prepared);
                }
            }
            Request::Reload { .. } => {
                self.reload_at = None;
                self.next = None;
                self.swap_by = None;
                self.awaiting = None;
                self.prepare(true, false);
            }
            Request::Permissions { open: false, .. } => {
                self.awaiting = self.awaiting.take().filter(|p| !p.review);
            }
            // A card that is open already asks first.
            Request::Permissions { .. } if self.awaiting.is_some() => self.ask(),
            Request::Permissions { .. } => {
                self.reload_at = None;
                self.next = None;
                self.swap_by = None;
                self.prepare(true, true);
            }
            Request::Theme { dark, tokens } => {
                self.theme = (dark, tokens.clone());
                let payload = json!({"dark": dark, "tokens": tokens});
                for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
                    slot.remote.deliver("theme", &payload);
                }
            }
            Request::Answer { dialog, value, .. } => {
                let value = value.unwrap_or(Value::Null);
                for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
                    if slot.remote.answer_dialog(dialog, value.clone()) {
                        break;
                    }
                }
            }
            Request::Picked {
                pick,
                chosen,
                remember,
                setup,
                ..
            } => {
                let reply = Reply {
                    chosen,
                    remember,
                    setup,
                };
                for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
                    if slot.remote.picked(pick, reply.clone()) {
                        break;
                    }
                }
            }
            Request::Unpick { key, .. } => self.unpick(&key),
            Request::Call {
                ask,
                function,
                args,
                agent,
                ..
            } => self.call(ask, &function, args, &agent),
            Request::Inspect { .. } => match &mut self.current {
                // The worker answers with its part. `settle` sends the whole.
                Some(slot) => {
                    slot.remote.inspect();
                    self.inspecting = true;
                }
                None => {
                    self.inspecting = true;
                    self.inspected(json!({}));
                }
            },
            Request::Look { ask, .. } => {
                self.looking.push(ask);
                let Some(slot) = &mut self.current else {
                    self.inspected(json!({}));
                    return true;
                };
                // With a panel open, the numbers of the last second are there.
                if !self.watch.0 {
                    slot.remote.report(false);
                }
                slot.remote.inspect();
                self.looked = Some(Instant::now());
                self.common.watch(self.id, true);
            }
            Request::Watch { on, heap, .. } => {
                self.watch = (on, on && heap);
                let looked = self.looked.is_some();
                self.common
                    .watch(self.id, (on || looked) && self.current.is_some());
                if let (true, Some(slot)) = (on, &mut self.current) {
                    slot.remote.report(heap);
                }
            }
            other => {
                let Some(slot) = &mut self.current else {
                    return true;
                };
                match other {
                    Request::Action {
                        surface,
                        component,
                        name,
                        context,
                        ..
                    } => {
                        slot.remote.deliver("action", &json!({"surface": surface, "component": component, "name": name, "context": context}));
                    }
                    Request::Input {
                        surface,
                        pointer,
                        value,
                        ..
                    } => {
                        slot.remote.deliver(
                            "input",
                            &json!({"surface": surface, "pointer": pointer, "value": value}),
                        );
                    }
                    Request::Canvas { surface, event, .. } => {
                        slot.remote
                            .deliver("canvas", &json!({"surface": surface, "event": event}));
                    }
                    Request::Layout { change, .. } => {
                        slot.remote.deliver("layout", &json!({"change": change}));
                    }
                    Request::Command { id, .. } => {
                        slot.remote.deliver("command", &json!({"id": id}));
                    }
                    Request::Eval { source, ask, .. } => slot.remote.eval(&source, ask),
                    _ => {}
                }
            }
        }
        true
    }

    fn message(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Stop => return false,
            Msg::Ui(request) => return self.request(request),
            Msg::Stays(why) => self.secret_stays(&why),
            Msg::Changed => self.reload_at = Some(Instant::now() + RELOAD_DEBOUNCE),
            Msg::Answer(call, result) => {
                for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
                    if slot.remote.answer(call, result.clone()) {
                        break;
                    }
                }
            }
            Msg::Dialogs => {
                for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
                    slot.remote.show_dialogs();
                }
            }
            Msg::Output(program) => {
                let mut slots = self.current.iter_mut().chain(self.next.iter_mut());
                let bytes = slots.find_map(|slot| slot.remote.output(program));
                // What a program says counts as what the space sends does.
                self.pace(1, bytes.unwrap_or(0));
            }
            Msg::Worker(generation, bytes, frame) => {
                let mut slots = self.current.iter_mut().chain(self.next.iter_mut());
                let Some(slot) = slots.find(|s| s.remote.generation() == generation) else {
                    return true;
                };
                if let Some(op) = slot.remote.heard(bytes, frame) {
                    // The runtimes of one instance share the state. The other one hears the change.
                    let others = self.current.iter_mut().chain(self.next.iter_mut());
                    for other in others.filter(|s| s.remote.generation() != generation) {
                        other.remote.state_changed(op.clone());
                    }
                }
            }
            Msg::Html(HtmlMessage::Emit {
                surface,
                name,
                data,
                ..
            }) if name == PAGE_LINK => {
                self.page_link(&surface, data.as_str().unwrap_or_default());
            }
            Msg::Pressed(surface) => self.pressed = Some((surface, Instant::now())),
            Msg::Html(message) => {
                let payload = match message {
                    HtmlMessage::Emit {
                        surface,
                        name,
                        data,
                        ..
                    } => json!({"surface": surface, "kind": "emit", "name": name, "data": data}),
                    HtmlMessage::Call {
                        surface,
                        call,
                        name,
                        args,
                        ..
                    } => {
                        json!({"surface": surface, "kind": "call", "name": name, "args": args, "call": call})
                    }
                };
                if let Some(slot) = &mut self.current {
                    slot.remote.deliver("html", &payload);
                }
            }
        }
        true
    }

    /// A click on a link to a file or to a web page (`page.js`). A script of the page can send it too,
    /// so there is one in a second at most, and a web address needs a press of the user on the page. The
    /// host sees no press on a live page. There the dialog of the window is what asks the user.
    fn page_link(&mut self, surface: &str, link: &str) {
        let instance = self.id;
        let event = match crate::editor::parse(link) {
            Some((path, line)) => Event::OpenFile {
                instance,
                path,
                line,
            },
            None => match crate::links::clean(link) {
                Some(url) => {
                    let slot = self.current.as_ref();
                    let live = slot.is_some_and(|s| s.remote.is_live(surface));
                    // A press opens one page.
                    let pressed =
                        |(on, at): (String, Instant)| on == surface && at.elapsed() <= PRESS_HOLDS;
                    if !live && !self.pressed.take().is_some_and(pressed) {
                        return;
                    }
                    Event::OpenLink {
                        instance,
                        url: url.into(),
                    }
                }
                None => {
                    return self.say(
                        Level::Warn,
                        "A link of a page names no web address and no file of the project. Make the link to a file with `editor.link`.",
                    );
                }
            },
        };
        if self.link_at.is_some_and(|at| at.elapsed() < LINK_EVERY) {
            return;
        }
        self.link_at = Some(Instant::now());
        self.emit(event);
    }

    /// The next moment the loop has something to do without a message.
    fn wake(&self) -> Instant {
        let mut at = Instant::now() + Duration::from_secs(3600);
        for slot in self.current.iter().chain(self.next.iter()) {
            if let Some(t) = slot.remote.next_check() {
                at = at.min(t);
            }
            if let Some(since) = slot.loading {
                at = at.min(since + LOAD_TIMEOUT);
            }
        }
        if let Some(t) = self.reload_at {
            at = at.min(t);
        }
        if self
            .home
            .as_ref()
            .is_some_and(|h| h.state.lock().unwrap().dirty)
        {
            at = at.min(self.saved_at + STATE_SAVE_EVERY);
        }
        if self.current.is_some() {
            at = at.min(self.stats_at + STATS_EVERY);
        }
        if let Some(t) = self.swap_by {
            at = at.min(t);
        }
        at
    }

    /// The code of the old home is gone, unless `next` is the same one. What it started ends.
    fn leave_home(&self, next: Option<&Home>) {
        let Some(home) = &self.home else { return };
        if next.is_none_or(|next| !Arc::ptr_eq(&home.live, &next.live)) {
            home.live.close(&self.common.options.services);
        }
    }

    fn save_state(&mut self) {
        let Some(Home { dir, state, .. }) = &self.home else {
            return;
        };
        let saved = {
            // Through the write, so that an older text of another instance is not the last one.
            let mut state = state.lock().unwrap();
            if !state.dirty {
                return;
            }
            state.dirty = false;
            let text = state.to_json();
            std::fs::create_dir_all(dir)
                .and_then(|_| powers::write_atomic(&dir.join("state.json"), text.as_bytes()))
        };
        self.saved_at = Instant::now();
        if let Err(e) = saved {
            self.say(Level::System, format!("The state was not saved: {e}"));
        }
    }

    /// Send everything about the instance to the inspector. `value` is the part of the runtime.
    fn inspected(&mut self, mut value: Value) {
        value["instance"] = json!({
            "id": self.id,
            "path": self.path,
            "crashed": self.crashed,
            "awaitingConsent": self.awaiting.is_some(),
            "reloading": self.next.is_some(),
            "generation": self.generation,
            "dataDir": self.home.as_ref().map(|h| &h.dir),
            "signer": self.home.as_ref().and_then(|h| h.signer.as_deref()),
        });
        let instance = self.id;
        let looking = std::mem::take(&mut self.looking);
        if !looking.is_empty() {
            let mut value = value.clone();
            if let Some(stats) = value.get_mut("stats") {
                self.measure(stats);
            }
            for ask in looking {
                let (value, ask) = (value.clone(), Some(ask));
                self.emit(Event::Inspect {
                    instance,
                    value,
                    ask,
                });
            }
        }
        if std::mem::take(&mut self.inspecting) {
            self.emit(Event::Inspect {
                instance,
                value,
                ask: None,
            });
        }
    }

    /// Put into the numbers of now what only the last second knows, and the pages.
    fn measure(&self, stats: &mut Value) {
        let last = &self.measured;
        let longest = stats["longestUs"].as_u64().unwrap_or(0);
        stats["longestUs"] = json!(longest.max(last.longest_us));
        stats["host"]["cpuMs"] = json!(last.host.cpu_ms);
        stats["host"]["cpuPercent"] = json!(last.host.cpu_percent);
        stats["host"]["cpuLimit"] = json!(last.host.cpu_limit);
        stats["host"]["pausedMs"] = json!(last.host.paused_ms);
        stats["html"] = json!(pages_of(&self.common, self.id));
    }

    /// After the messages of a turn: the watch over the workers, the state of a load, the
    /// events, the limits.
    fn settle(&mut self) {
        for slot in self.current.iter_mut().chain(self.next.iter_mut()) {
            slot.remote.resume(false);
            // A worker that hangs, does not start or does not read ends here.
            slot.remote.check();
        }
        self.calls.expire(Instant::now());
        self.budget();

        // The entry module of the runtime in use.
        if let Some(slot) = &mut self.current
            && let Some(since) = slot.loading
        {
            let entry = if since.elapsed() > LOAD_TIMEOUT {
                Entry::Failed(format!(
                    "The entry module did not finish in {} s.",
                    LOAD_TIMEOUT.as_secs()
                ))
            } else {
                slot.remote.entry()
            };
            match entry {
                Entry::Loading => {}
                Entry::Ready => {
                    slot.loading = None;
                    let out = slot.remote.take_out();
                    let ready = Event::Ready {
                        instance: self.id,
                        ms: since.elapsed().as_millis() as u64,
                        reload: slot.reload,
                    };
                    self.forward(out);
                    self.emit(ready);
                }
                Entry::Failed(reason) => {
                    let out = slot.remote.take_out();
                    self.forward(out);
                    self.crash(reason);
                }
            }
        }

        // The entry module of the runtime a reload builds.
        if let Some(slot) = &mut self.next {
            let since = slot.loading.unwrap_or_else(Instant::now);
            let entry = if since.elapsed() > LOAD_TIMEOUT {
                Entry::Failed(format!(
                    "The entry module did not finish in {} s.",
                    LOAD_TIMEOUT.as_secs()
                ))
            } else {
                slot.remote.entry()
            };
            let (out, bytes, frames) = slot.remote.take_out();
            slot.buffer.extend(out);
            slot.buffer_bytes += bytes;
            let entry = match entry {
                Entry::Loading if slot.buffer_bytes > LOAD_BYTES_CAP => Entry::Failed(format!(
                    "More than {} MiB of messages before the end of the load.",
                    LOAD_BYTES_CAP >> 20
                )),
                entry => entry,
            };
            // What waits here is paid for now, so its send below is free.
            self.pace(frames, bytes);
            match entry {
                Entry::Loading => {}
                Entry::Failed(reason) => {
                    // The author needs the error lines of the failed load. Nothing else of it shows.
                    let mut slot = self.next.take().unwrap();
                    for event in slot
                        .buffer
                        .drain(..)
                        .filter(|e| matches!(e, Event::Console { .. }))
                    {
                        self.emit(event);
                    }
                    // The process of the failed load ends here.
                    drop(slot);
                    self.swap_by = None;
                    self.load_failed(reason, true);
                }
                Entry::Ready => {
                    // The old runtime hears that it closes, and has a short time for
                    // `space.onClose`. The new one is live after that, done or not.
                    let waits = match &mut self.current {
                        Some(old) => {
                            old.remote.close();
                            let by = *self
                                .swap_by
                                .get_or_insert_with(|| Instant::now() + CLOSE_GRACE);
                            !old.remote.closed() && Instant::now() < by
                        }
                        None => false,
                    };
                    if !waits {
                        self.swap_by = None;
                        let mut new = self.next.take().unwrap();
                        new.loading = None;
                        if let Some(mut old) = self.current.take() {
                            let out = old.remote.take_out();
                            self.forward(out);
                            for surface in old.remote.surfaces() {
                                self.emit(Event::SurfaceClosed {
                                    instance: self.id,
                                    surface,
                                });
                            }
                            self.retire(&old);
                            // The process of the old runtime ends here.
                            drop(old);
                        }
                        let buffer = std::mem::take(&mut new.buffer);
                        self.send_all(buffer);
                        // The state of the old runtime goes to its own folder before the new one counts.
                        self.save_state();
                        self.leave_home(Some(&new.home));
                        self.home = Some(new.home.clone());
                        self.common.html.live(self.id, new.remote.generation());
                        self.emit(Event::Ready {
                            instance: self.id,
                            ms: since.elapsed().as_millis() as u64,
                            reload: true,
                        });
                        self.current = Some(new);
                        self.crashed = false;
                    }
                }
            }
        }

        if let Some(slot) = &mut self.current {
            let out = slot.remote.take_out();
            let fatal = slot
                .remote
                .fatal()
                .map(str::to_string)
                .filter(|_| slot.loading.is_none());
            let inspected = match self.inspecting || !self.looking.is_empty() {
                true => slot.remote.inspected(),
                false => None,
            };
            self.forward(out);
            if let Some(value) = inspected {
                self.inspected(value);
            }
            if let Some(reason) = fatal {
                self.crash(reason);
            }
        }
        self.drain();

        let dropped = self.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            self.say(Level::System, format!("{dropped} events from the interface were dropped: the script was busy and {INBOX_CAP} were waiting."));
        }
        if self.reload_at.is_some_and(|t| t <= Instant::now()) {
            self.reload_at = None;
            self.next = None;
            self.swap_by = None;
            self.awaiting = None;
            self.say(Level::System, "The folder changed. Reloading.");
            self.prepare(true, false);
        }
        if self.saved_at.elapsed() >= STATE_SAVE_EVERY {
            self.save_state();
        }
        if self.looked.is_some_and(|at| at.elapsed() > LOOK_KEPT) {
            self.looked = None;
            self.common.watch(self.id, self.watch.0 && self.current.is_some());
        }
        if self.stats_at.elapsed() >= STATS_EVERY
            && let Some(slot) = &mut self.current
        {
            self.stats_at = Instant::now();
            let mut stats = slot.remote.stats();
            stats.host.paused_ms = std::mem::take(&mut self.paused).as_millis() as u64;
            let (watched, heap) = self.watch;
            if stats.host.cpu_ms.is_some() {
                stats.host.cpu_limit = Some(self.common.options.cpu_share as f32 * 100.);
            }
            if watched {
                // The answer comes with the next report.
                slot.remote.report(heap);
                stats.html = pages_of(&self.common, self.id);
            }
            self.measured = stats.clone();
            if watched || stats.events != self.stats_events {
                self.stats_events = stats.events;
                self.emit(Event::Stats {
                    instance: self.id,
                    stats,
                });
            }
        }
    }

    /// Stop the runtime in use for good. The interface keeps its surfaces and offers Reload.
    fn crash(&mut self, reason: String) {
        if let Some(mut slot) = self.current.take() {
            let stats = slot.remote.stats();
            self.emit(Event::Stats {
                instance: self.id,
                stats,
            });
            self.retire(&slot);
            // The process, the programs and the pages of the runtime end here.
            drop(slot);
            self.common.watch(self.id, false);
        }
        // No code is there to look after the agents that it started.
        if let Some(home) = &self.home {
            home.live.close(&self.common.options.services);
        }
        self.crashed = true;
        // Its card is gone from the screen, so no answer to it counts.
        self.awaiting = None;
        self.save_state();
        self.say(Level::Error, format!("Stopped: {reason}"));
        self.emit(Event::Crashed {
            instance: self.id,
            reason,
        });
    }

    /// True while the runtime in use has enough requests that it has not answered. The output
    /// of a program waits for every answer, because it is cut where it waits, with the program.
    fn busy(&self, msg: &Msg) -> bool {
        let ahead = match msg {
            Msg::Output(_) => 1,
            // A value that replaces itself waits for each answer, so that only its last one goes.
            msg if replaces(msg).is_some() => 1,
            _ => REQUESTS_AHEAD,
        };
        self.current
            .as_ref()
            .is_some_and(|s| s.remote.owed() >= ahead)
    }

    /// This many requests of the interface or of a page wait no more.
    fn took(&self, n: usize) {
        self.queued.fetch_sub(
            n.min(self.queued.load(Ordering::Relaxed)),
            Ordering::Relaxed,
        );
    }

    /// Give the runtime what waited for it, as it answers.
    fn drain(&mut self) {
        while self.backlog.front().is_some_and(|msg| !self.busy(msg))
            && let Some(msg) = self.backlog.pop_front()
        {
            self.took(counted(&msg) as usize);
            self.message(msg);
        }
    }

    fn run(&mut self, inbox: flume::Receiver<Msg>) {
        self.prepare(false, false);
        self.settle();
        'life: loop {
            let first = match inbox.recv_deadline(self.wake()) {
                Ok(msg) => Some(msg),
                Err(flume::RecvTimeoutError::Timeout) => None,
                Err(flume::RecvTimeoutError::Disconnected) => break,
            };
            // Take what waits, and keep only the last of each value that replaces itself: a slider
            // that moved forty times is one input.
            let mut batch: Vec<Msg> = first
                .into_iter()
                .chain(inbox.try_iter().take(INBOX_CAP))
                .collect();
            let before = batch.iter().filter(|m| counted(m)).count();
            coalesce(&mut batch);
            self.took(before - batch.iter().filter(|m| counted(m)).count());
            let mut held = false;
            for msg in batch {
                // A runtime gets a few requests ahead and the next ones as it answers. So what
                // waits stays here, where it has a limit and where a newer value replaces an
                // older one.
                if holds(&msg) && (self.busy(&msg) || !self.backlog.is_empty()) {
                    self.backlog.push_back(msg);
                    held = true;
                    continue;
                }
                self.took(counted(&msg) as usize);
                if !self.message(msg) {
                    break 'life;
                }
                // A runtime that hit a limit takes no more of this batch. And what a runtime
                // sends after its load comes after `Ready`.
                let turn = |s: &Slot| {
                    s.remote.fatal().is_some()
                        || (s.loading.is_some() && !matches!(s.remote.entry(), Entry::Loading))
                };
                if self.current.as_ref().is_some_and(turn) || self.next.as_ref().is_some_and(turn) {
                    self.settle();
                }
            }
            if held && self.backlog.len() > 1 {
                let mut waiting: Vec<Msg> = self.backlog.drain(..).collect();
                let before = waiting.iter().filter(|m| counted(m)).count();
                coalesce(&mut waiting);
                self.took(before - waiting.iter().filter(|m| counted(m)).count());
                self.backlog = waiting.into();
            }
            self.settle();
        }
        self.watcher = None;
        // A runtime that was loading ends at once.
        self.next = None;
        if let Some(mut slot) = self.current.take()
            && !self.kill.load(Ordering::Relaxed)
        {
            // The space hears that it closes. It has a short time for `space.onClose`, and a
            // step that hangs does not get more.
            slot.remote.resume(true);
            slot.remote.close();
            let by = Instant::now() + CLOSE_GRACE;
            let generation = slot.remote.generation();
            while !slot.remote.closed() {
                match inbox.recv_deadline(by) {
                    Ok(Msg::Worker(g, bytes, frame)) if g == generation => {
                        slot.remote.heard(bytes, frame);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            let out = slot.remote.take_out();
            self.forward(out);
        }
        self.save_state();
        self.leave_home(None);
    }
}

/// The event of `page.js` for a click on a link to a file. The script of the space does not get it.
const PAGE_LINK: &str = "kubiq:open";
const LINK_EVERY: Duration = Duration::from_secs(1);
/// A link that comes later than this after a press is not the answer to it.
const PRESS_HOLDS: Duration = Duration::from_secs(2);

/// A message that the limit of the inbox counts.
fn counted(msg: &Msg) -> bool {
    matches!(msg, Msg::Ui(_) | Msg::Html(_))
}

/// A message that makes a step of the script and is no answer to it. A runtime that is busy
/// leaves it waiting.
fn holds(msg: &Msg) -> bool {
    match msg {
        Msg::Html(_) | Msg::Output(_) => true,
        Msg::Ui(request) => matches!(
            request,
            Request::Action { .. }
                | Request::Input { .. }
                | Request::Canvas { .. }
                | Request::Layout { .. }
                | Request::Command { .. }
                | Request::Eval { .. }
                | Request::Call { .. }
                | Request::Theme { .. }
        ),
        _ => false,
    }
}

/// The key of a request that only its latest value matters for.
fn replaces(msg: &Msg) -> Option<String> {
    match msg {
        Msg::Ui(Request::Input {
            surface, pointer, ..
        }) => Some(format!("i\n{surface}\n{pointer}")),
        Msg::Ui(Request::Canvas {
            surface,
            event: crate::canvas::CanvasEvent::View { own, resized, .. },
            ..
            // A later one must not hide what only the earlier one says.
        }) => Some(format!("v\n{surface}\n{own}\n{resized}")),
        Msg::Ui(Request::Layout {
            change: crate::proto::LayoutChange::Resize { region, .. },
            ..
        }) => Some(format!("r\n{region}")),
        Msg::Ui(Request::Theme { .. }) => Some("t".into()),
        Msg::Changed => Some("c".into()),
        // The output itself waits with the program. The message only says that there is some.
        Msg::Output(program) => Some(format!("o\n{program}")),
        _ => None,
    }
}

fn coalesce(batch: &mut Vec<Msg>) {
    if batch.len() < 2 {
        return;
    }
    let mut seen = HashSet::new();
    let mut keep = vec![true; batch.len()];
    for (i, msg) in batch.iter().enumerate().rev() {
        if let Some(key) = replaces(msg)
            && !seen.insert(key)
        {
            keep[i] = false;
        }
    }
    let mut keep = keep.into_iter();
    batch.retain(|_| keep.next().unwrap_or(true));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_input_of_a_pointer_stays() {
        let input = |pointer: &str, v: i64| {
            Msg::Ui(Request::Input {
                instance: 1,
                surface: "s".into(),
                pointer: pointer.into(),
                value: json!(v),
            })
        };
        let mut batch = vec![
            input("/a", 1),
            input("/b", 1),
            Msg::Ui(Request::Command {
                instance: 1,
                id: "x".into(),
            }),
            input("/a", 2),
            input("/a", 3),
        ];
        coalesce(&mut batch);
        let left: Vec<String> = batch
            .iter()
            .map(|m| match m {
                Msg::Ui(Request::Input { pointer, value, .. }) => format!("{pointer}={value}"),
                _ => "cmd".into(),
            })
            .collect();
        assert_eq!(left, vec!["/b=1", "cmd", "/a=3"]);
    }
}
