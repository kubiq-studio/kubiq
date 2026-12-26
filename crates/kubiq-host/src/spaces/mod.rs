//! The spaces of the windows: one engine for each window that uses them (`kubiq-spaces`, `D312`).
//!
//! An engine starts with the first request of a window and ends with the window. This module gives
//! it what only Kubiq knows: the switches of the settings and the folder of a project ([`Shared`],
//! as [`House`]), and the projects, tasks and agents ([`bench`]).
//!
//! It keeps a copy of what each running space holds ([`Live`]). So an agent can look at a space
//! while the user works with it, and drive it (`crate::mcp::spaces`).

mod bench;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_proto::bus::{ClientId, Mailbox, Voice};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::ProjectSnapshot;
use kubiq_proto::spaces::{
    Event, InstanceId, Request, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
};
use kubiq_spaces::host::{self, HostOptions, House};
use kubiq_spaces::html::HtmlMode;
use kubiq_spaces::mirror::Mirror;
use kubiq_spaces::scopes::Effective;
use kubiq_spaces::testing::Setup;
use kubiq_spaces::workshop;
use parking_lot::Mutex;
use serde_json::json;

pub use kubiq_spaces::worker::main_if_worker;

use crate::mcp::WorkAccess;
use crate::settings::Settings;

/// How long a question to the run loop may wait.
const WAIT: Duration = Duration::from_secs(10);
/// What a copy keeps of a space that talks for hours.
const CONSOLE_KEPT: usize = 500;
const TOASTS_KEPT: usize = 50;
/// How often a call looks whether the space has started.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Where a project is, for a space that opens in it.
#[derive(Clone)]
pub struct Place {
    /// The project that owns the root. The settings go by it.
    pub owner: ProjectId,
    /// The root itself, which can be a linked workspace.
    pub root: ProjectId,
    /// `None` when the folder is on another machine.
    pub folder: Option<PathBuf>,
}

/// A question that only the run loop can answer, because the catalogue is its own.
pub enum SpacesAsk {
    Projects(flume::Sender<Vec<ProjectSnapshot>>),
    /// Where `project` is. With `cwd`, the linked workspace that holds that folder.
    Place {
        project: ProjectId,
        cwd: Option<String>,
        answer: flume::Sender<Option<Place>>,
    },
    /// Say [`SpacesEvent::Show`] to the window that owns the agent with this key. `false` when none
    /// does.
    Show {
        key: String,
        path: String,
        project: ProjectId,
        answer: flume::Sender<bool>,
    },
}

/// What the engines and the tools of the agents share.
pub struct Shared {
    root: PathBuf,
    settings: Arc<Settings>,
    asks: flume::Sender<SpacesAsk>,
    wake: Voice,
    work: WorkAccess,
    missions: crate::mission::Handle,
}

impl Shared {
    fn ask<T>(&self, make: impl FnOnce(flume::Sender<T>) -> SpacesAsk) -> Result<T, String> {
        let (answer, answered) = flume::bounded(1);
        let gone = "Kubiq is closing.";
        self.asks.send(make(answer)).map_err(|_| gone)?;
        self.wake.say(Message::Ping { nonce: 0 });
        answered.recv_timeout(WAIT).map_err(|e| match e {
            flume::RecvTimeoutError::Timeout => "Kubiq did not answer in time.".into(),
            flume::RecvTimeoutError::Disconnected => gone.into(),
        })
    }

    pub fn place(&self, project: ProjectId, cwd: Option<String>) -> Option<Place> {
        let ask = |answer| SpacesAsk::Place {
            project,
            cwd,
            answer,
        };
        self.ask(ask).ok().flatten()
    }
}

impl House for Shared {
    fn rules(&self, id: &str, project: Option<&str>) -> Effective {
        let mut owner = None;
        if let Some(project) = project.and_then(|p| p.parse().ok()) {
            let ask = |answer| SpacesAsk::Place {
                project,
                cwd: None,
                answer,
            };
            owner = match self.ask(ask) {
                Ok(place) => Some(place.map_or(project, |place| place.owner)),
                // Nobody knows what the project turned off, so nothing runs.
                Err(_) => {
                    return Effective {
                        enabled: false,
                        ..Effective::default()
                    };
                }
            };
        }
        self.settings.host_shared().spaces.effective(owner, id)
    }

    fn folder(&self, project: &str) -> Option<PathBuf> {
        self.place(project.parse().ok()?, None)?.folder
    }
}

/// A space that runs in a window, as the window holds it.
#[derive(Default)]
pub struct Live {
    pub path: String,
    pub project: Option<String>,
    pub mirror: Mirror,
    /// What the consent card asks now. The space waits for the user.
    pub asks: Vec<String>,
    /// How often it became ready. A caller that waits for a reload counts.
    pub starts: u64,
    window: Option<Mailbox>,
}

impl Live {
    /// The window can have opened it under the project that owns the workspace of the agent.
    fn is_of(&self, place: &Place) -> bool {
        let project = self.project.as_ref().and_then(|p| p.parse().ok());
        project.is_some_and(|p: ProjectId| p == place.root || p == place.owner)
    }

    /// Do what an agent asks for, and let the window of the user show it.
    pub fn act(&mut self, client: &flume::Sender<Request>, request: Request) {
        self.mirror.typed(&request);
        if let (
            Some(window),
            Request::Input {
                instance,
                surface,
                pointer,
                value,
            },
        ) = (&self.window, &request)
        {
            // The window writes what its own user types, and never hears it back from the engine.
            let update = json!({ "path": pointer, "value": value });
            let event = Box::new(Event::A2ui {
                instance: *instance,
                surface: surface.clone(),
                envelope: json!({ "updateDataModel": update }),
            });
            window.send(Message::SpacesEvent(SpacesEvent::Engine { event }));
        }
        let _ = client.send(request);
    }
}

/// The run loop never locks this, because a space decides how long a change of its copy takes. The
/// run loop leaves a [`Note`].
type Lives = Arc<Mutex<BTreeMap<InstanceId, Live>>>;

/// What the window said that changes a copy.
enum Note {
    Open(InstanceId, Box<Live>),
    Said(Request),
}

struct Engine {
    client: flume::Sender<Request>,
    notes: flume::Sender<Note>,
    lives: Lives,
    bench: Arc<bench::Bench>,
    window: Mailbox,
}

#[derive(Clone)]
pub struct Spaces {
    shared: Arc<Shared>,
    engines: Arc<Mutex<HashMap<ClientId, Engine>>>,
}

impl Spaces {
    pub fn new(
        root: PathBuf,
        settings: Arc<Settings>,
        asks: flume::Sender<SpacesAsk>,
        wake: Voice,
        work: WorkAccess,
        missions: crate::mission::Handle,
    ) -> Spaces {
        let shared = Shared {
            root,
            settings,
            asks,
            wake,
            work,
            missions,
        };
        Spaces {
            shared: Arc::new(shared),
            engines: Arc::default(),
        }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// The message of a window. It never waits.
    pub fn handle(
        &self,
        client: ClientId,
        request: SpacesRequest,
        mailbox: impl FnOnce() -> Mailbox,
    ) {
        let mut engines = self.engines.lock();
        // The last words of a window can come after its end.
        let starts = match &request {
            SpacesRequest::Look { .. } => true,
            SpacesRequest::Engine { request } => matches!(
                **request,
                Request::Open { .. } | Request::Work { .. } | Request::Theme { .. }
            ),
        };
        if !starts && !engines.contains_key(&client) {
            return;
        }
        let engine = engines
            .entry(client)
            .or_insert_with(|| self.start(client, mailbox()));
        match request {
            SpacesRequest::Look { look } => engine.bench.look(look),
            SpacesRequest::Engine { request } => {
                // The note goes first, so the copy is there before the first event.
                let note = match &*request {
                    Request::Open {
                        instance,
                        path,
                        project,
                    } => {
                        let live = Live {
                            path: path.clone(),
                            project: project.clone(),
                            window: Some(engine.window.clone()),
                            ..Live::default()
                        };
                        Some(Note::Open(*instance, Box::new(live)))
                    }
                    Request::Input { .. }
                    | Request::Answer { .. }
                    | Request::Permissions { open: false, .. } => {
                        Some(Note::Said((*request).clone()))
                    }
                    _ => None,
                };
                if let Some(note) = note {
                    let _ = engine.notes.send(note);
                }
                let _ = engine.client.send(*request);
            }
        }
    }

    fn start(&self, client: ClientId, mailbox: Mailbox) -> Engine {
        let bench = bench::Bench::new(self.shared.clone());
        let mut options = HostOptions::new(self.data());
        options.workbench = Some(bench.clone());
        options.house = Some(self.shared.clone());
        options.workshop = Some(self.library());
        // On every system. A page is a picture of a headless browser, and never runs in the window.
        options.html = HtmlMode::Frames;
        let host::Client { tx, rx } = host::spawn(options);
        let lives = Lives::default();
        let (held, to) = (lives.clone(), mailbox.clone());
        let (notes, noted) = flume::unbounded();
        let _ = std::thread::Builder::new()
            .name(format!("spaces-{client:?}"))
            .spawn(move || {
                let forward = |event: Box<Event>| {
                    take(&held, &event);
                    to.send(Message::SpacesEvent(SpacesEvent::Engine { event }));
                };
                enum Next {
                    Note(Option<Note>),
                    Event(Option<Box<Event>>),
                }
                loop {
                    let next = flume::Selector::new()
                        .recv(&noted, |n| Next::Note(n.ok()))
                        .recv(&rx, |e| Next::Event(e.ok().map(Box::new)))
                        .wait();
                    match next {
                        Next::Note(Some(note)) => note_down(&held, note),
                        // The window is gone. The engine still says how its spaces end.
                        Next::Note(None) => return rx.iter().map(Box::new).for_each(forward),
                        Next::Event(Some(event)) => {
                            noted.try_iter().for_each(|n| note_down(&held, n));
                            forward(event);
                        }
                        Next::Event(None) => return,
                    }
                }
            });
        Engine {
            client: tx,
            notes,
            lives,
            bench,
            window: mailbox,
        }
    }

    /// The window is gone, and each of its spaces ends with its programs.
    pub fn client_gone(&self, client: ClientId) {
        self.engines.lock().remove(&client);
    }

    /// The switches changed. Each engine compares them with what runs.
    pub fn rules_changed(&self) {
        for engine in self.engines.lock().values() {
            let _ = engine.client.send(Request::Rules);
        }
    }

    fn data(&self) -> PathBuf {
        self.shared.root.join("spaces/data")
    }

    /// Where the library is. The examples of this build go to the disk the first time.
    fn library(&self) -> workshop::Config {
        let home = self.shared.root.join("spaces");
        let examples = home.join("examples");
        let examples = kubiq_spaces::assets::write_examples(&examples).unwrap_or_else(|error| {
            tracing::warn!("the examples of the spaces were not written: {error}");
            examples
        });
        workshop::Config {
            library: home.join("library"),
            examples,
            key: home.join("author.key"),
        }
    }

    // ── for the tools of the agents ─────────────────────────────────

    /// One operation on the files of spaces, on the thread of the caller.
    pub fn work(&self, place: Option<&Place>, op: WorkOp) -> Result<WorkReply, String> {
        let house: Arc<dyn House> = self.shared.clone();
        let setup = Setup {
            project: place.and_then(|p| p.folder.clone()),
            saved: Some(self.data()),
            house: Some((house, place.map(|p| p.root.to_string()))),
            ..Setup::default()
        };
        workshop::run(&self.library(), &setup, &[], op)
    }

    /// Ask the window of an agent to run this space, and wait until it runs, stops, or asks the
    /// user. One that runs already starts again. `false` when none of that came in time.
    pub fn show(
        &self,
        key: &str,
        place: &Place,
        path: &str,
        wait: Duration,
    ) -> Result<bool, String> {
        let before = self.with_live(place, path, |id, live, client| {
            live.mirror.crashed = None;
            let _ = client.send(Request::Reload { instance: id });
            live.starts
        });
        let ask = |answer| SpacesAsk::Show {
            key: key.into(),
            path: path.into(),
            project: place.root,
            answer,
        };
        if !self.shared.ask(ask)? {
            let why = "No window shows this agent, so the space cannot run in one. Use space_test.";
            return Err(why.into());
        }
        let end = Instant::now() + wait;
        loop {
            let settled = self.with_live(place, path, |_, live, _| {
                live.starts > before.unwrap_or(0)
                    || live.mirror.crashed.is_some()
                    || !live.asks.is_empty()
            });
            if settled == Some(true) {
                return Ok(true);
            }
            if Instant::now() >= end {
                return Ok(false);
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    /// The copies of each window and the way to its engine. No lock stays behind.
    fn windows(&self) -> Vec<(Lives, flume::Sender<Request>)> {
        let engines = self.engines.lock();
        let all = engines.values();
        all.map(|e| (e.lives.clone(), e.client.clone())).collect()
    }

    /// Read the space that runs at `path` in the project of an agent. The same path in another
    /// project is another space, with the files and the tasks of that project.
    pub fn with_live<T>(
        &self,
        place: &Place,
        path: &str,
        read: impl FnOnce(InstanceId, &mut Live, &flume::Sender<Request>) -> T,
    ) -> Option<T> {
        for (lives, client) in self.windows() {
            let mut all = lives.lock();
            let mut here = all.iter_mut();
            if let Some((id, live)) = here.find(|(_, l)| l.path == path && l.is_of(place)) {
                return Some(read(*id, live, &client));
            }
        }
        None
    }

    /// The paths that run in this project now.
    pub fn running(&self, place: &Place) -> Vec<String> {
        let mut out = Vec::new();
        for (lives, _) in self.windows() {
            let all = lives.lock();
            let here = all.values().filter(|l| l.is_of(place));
            out.extend(here.map(|l| l.path.clone()));
        }
        out
    }
}

/// Write what the window said into the copy.
fn note_down(lives: &Lives, note: Note) {
    let mut all = lives.lock();
    match note {
        Note::Open(instance, live) => {
            all.insert(instance, *live);
        }
        Note::Said(request) => {
            let live = request.told().and_then(|id| all.get_mut(&id));
            let Some(live) = live else { return };
            live.mirror.typed(&request);
            // The user closed the card that shows the answers of before.
            if matches!(request, Request::Permissions { .. }) {
                live.asks.clear();
            }
        }
    }
}

/// Write an event into the copy.
fn take(lives: &Lives, event: &Event) {
    // A picture is large and frequent, and the copy does not hold it.
    if matches!(event, Event::HtmlFrame { .. } | Event::Work { .. }) {
        return;
    }
    let Some(id) = event.instance() else { return };
    let mut all = lives.lock();
    if let Event::Closed { .. } = event {
        all.remove(&id);
        return;
    }
    let Some(live) = all.get_mut(&id) else { return };
    live.mirror.apply(event);
    let extra = live.mirror.console.len().saturating_sub(CONSOLE_KEPT);
    live.mirror.console.drain(..extra);
    let extra = live.mirror.toasts.len().saturating_sub(TOASTS_KEPT);
    live.mirror.toasts.drain(..extra);
    match event {
        Event::Consent { rows, .. } => {
            live.asks = rows.iter().map(|r| r.text.clone()).collect();
        }
        Event::Ready { .. } => {
            live.starts += 1;
            live.asks.clear();
        }
        Event::Crashed { .. } => live.asks.clear(),
        _ => {}
    }
}
