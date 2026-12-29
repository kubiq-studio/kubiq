//! The spaces of the windows: one engine for each window that uses them (`kubiq-spaces`, `D312`).
//!
//! An engine starts with the first request of a window and ends with the window. This module gives
//! it what only Kubiq knows: the switches of the settings and the folder of a project ([`Shared`],
//! as [`House`]), and the projects, tasks and agents ([`bench`]).
//!
//! It keeps a copy of what each running space holds ([`Live`]). So an agent can look at a space
//! while the user works with it, and drive it (`crate::mcp::spaces`).

pub(crate) mod agent_runs;
mod bench;
mod connections;
mod instances;
pub(crate) mod listen;
mod secrets;
pub mod talk;
mod tools;
mod trace;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use kubiq_proto::bus::{ClientId, Mailbox, Voice};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::ProjectSnapshot;
use kubiq_proto::spaces::{
    Event, InstanceId, Picture, Request, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
};
use kubiq_proto::work::AgentId;
use kubiq_spaces::agent_runs::{Offer, Start};
use kubiq_spaces::host::{self, HostOptions, House};
use kubiq_spaces::html::HtmlMode;
use kubiq_spaces::mirror::Mirror;
use kubiq_spaces::proto::{ConsoleLine, Level, PickWhat, Setup as AgentSetup};
use kubiq_spaces::scopes::Effective;
use kubiq_spaces::services::Services;
use kubiq_spaces::testing::Setup;
use kubiq_spaces::workshop;
use parking_lot::Mutex;
use serde_json::json;

pub use kubiq_spaces::worker::main_if_worker;

use crate::connectors::store::Store;
use crate::mcp::WorkAccess;
use crate::mcp::server::Desk;
use crate::settings::Settings;

/// How long a question to the run loop may wait.
const WAIT: Duration = Duration::from_secs(10);
/// What a copy keeps of a space that talks for hours.
const CONSOLE_KEPT: usize = 500;
const TOASTS_KEPT: usize = 50;
/// How many closed spaces of a window keep their console.
const ENDED_KEPT: usize = 8;
pub(crate) const NOT_RUNNING: &str = "not running. Start the space with space_run";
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
    /// The window that shows the agent. A space of the application can run in each window, and the
    /// agent reaches the one beside it.
    pub window: Option<ClientId>,
}

/// A question that only the run loop can answer, because the catalogue is its own.
pub enum SpacesAsk {
    Projects(flume::Sender<Vec<ProjectSnapshot>>),
    /// Where `project` is. With `cwd`, the linked workspace that holds that folder. With the `key`
    /// of an agent, also its window.
    Place {
        project: ProjectId,
        cwd: Option<String>,
        key: Option<String>,
        answer: flume::Sender<Option<Place>>,
    },
    /// What a tool of an agent in `project` would know about it.
    Facts {
        project: ProjectId,
        answer: flume::Sender<crate::mcp::ProjectFacts>,
    },
    /// Say [`SpacesEvent::Show`] to the window that owns the agent with this key. `false` when none
    /// does.
    Show {
        key: String,
        path: String,
        project: ProjectId,
        answer: flume::Sender<bool>,
    },
    /// What the user can select for an agent that a space starts.
    OfferSetup {
        project: ProjectId,
        open: Vec<ProjectId>,
        start: Box<Start>,
        answer: flume::Sender<Result<Offer, String>>,
    },
    /// Check such a selection. The answer is [`kubiq_spaces::agent_runs::AgentHost::mark`].
    MarkSetup {
        project: ProjectId,
        start: Box<Start>,
        setup: Box<AgentSetup>,
        answer: flume::Sender<Result<String, String>>,
    },
    /// Start an agent for a space. The error is a sentence for the script.
    StartAgent(Box<agent_runs::NewAgent>, flume::Sender<Result<(), String>>),
    /// Give a running agent of this project a text, or stop its turn with `None`.
    TellAgent {
        project: ProjectId,
        agent: AgentId,
        text: Option<String>,
        answer: flume::Sender<Result<(), String>>,
    },
    /// The conversation with this key, when it runs in this project and can get a text between two
    /// turns.
    Conversation {
        project: ProjectId,
        key: String,
        answer: flume::Sender<Option<AgentId>>,
    },
    /// The agent ended its subscription, so what waits from this space goes.
    DropEvents {
        agent: AgentId,
        path: String,
    },
    /// End these agents, when a space started them.
    EndAgents(Vec<AgentId>),
}

/// What the engines and the tools of the agents share.
pub struct Shared {
    root: PathBuf,
    settings: Arc<Settings>,
    /// The credentials of the connections, and the secrets of the spaces.
    store: Arc<Store>,
    asks: flume::Sender<SpacesAsk>,
    wake: Voice,
    work: WorkAccess,
    missions: crate::mission::Handle,
    /// The agents that spaces started and still follow. The run loop puts an ear on the
    /// conversation, and closes it when the conversation goes.
    pub(crate) ears: Mutex<HashMap<AgentId, Arc<agent_runs::Ear>>>,
    /// The agents that hear the events of a space.
    listeners: listen::Listeners,
    /// The tools of the agents. The listener starts after the spaces, and owns them.
    desk: OnceLock<Weak<Desk>>,
    /// The stores, for the list that the user selects from.
    #[cfg(feature = "data")]
    stores: OnceLock<crate::data::agent::AgentData>,
}

impl Shared {
    fn desk(&self) -> Option<Arc<Desk>> {
        self.desk.get()?.upgrade()
    }

    /// Say it to the run loop and wait for nothing.
    fn tell(&self, ask: SpacesAsk) {
        if self.asks.send(ask).is_ok() {
            self.wake.say(Message::Ping { nonce: 0 });
        }
    }

    fn ask<T>(&self, make: impl FnOnce(flume::Sender<T>) -> SpacesAsk) -> Result<T, String> {
        self.ask_for(WAIT, make)
    }

    fn ask_for<T>(
        &self,
        wait: Duration,
        make: impl FnOnce(flume::Sender<T>) -> SpacesAsk,
    ) -> Result<T, String> {
        let (answer, answered) = flume::bounded(1);
        let gone = "Kubiq is closing.";
        self.asks.send(make(answer)).map_err(|_| gone)?;
        self.wake.say(Message::Ping { nonce: 0 });
        answered.recv_timeout(wait).map_err(|e| match e {
            flume::RecvTimeoutError::Timeout => "No answer from Kubiq in time.".into(),
            flume::RecvTimeoutError::Disconnected => gone.into(),
        })
    }

    pub fn place(&self, project: ProjectId) -> Option<Place> {
        self.place_of(project, None, None)
    }

    /// The place of an agent. `key` is `AgentFacts::key`.
    pub fn place_of(
        &self,
        project: ProjectId,
        cwd: Option<String>,
        key: Option<String>,
    ) -> Option<Place> {
        let ask = |answer| SpacesAsk::Place {
            project,
            cwd,
            key,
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
                key: None,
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
        self.place(project.parse().ok()?)?.folder
    }
}

/// A space that runs in a window, as the window holds it.
#[derive(Default)]
pub struct Live {
    pub path: String,
    pub project: Option<String>,
    /// Its manifest has `scope = "app"`, so it is of no project and each one reaches it.
    of_app: bool,
    /// `space.id` and `space.name` of its manifest. Empty until the manifest was read.
    pub id: String,
    pub name: String,
    pub mirror: Mirror,
    /// The calls of agents and the events for them.
    pub talk: talk::Talk,
    /// What the consent card asks now. The space waits for the user.
    pub asks: Vec<String>,
    /// The number of this run in the whole host, for a cursor. A window gives the same instance
    /// number to a later run, and two windows give the same numbers.
    pub run: u64,
    /// How often it became ready. A caller that waits for a reload counts.
    pub starts: u64,
    /// The console lines that came before the ones in the copy, and are gone.
    pub dropped: u64,
    window: Option<(ClientId, Mailbox)>,
    /// Who waits for the answer of a `Request::Eval`, by its `ask`.
    evals: HashMap<u64, flume::Sender<Evaluated>>,
    /// The same for a `Request::Look`.
    looks: HashMap<u64, flume::Sender<serde_json::Value>>,
    /// The last messages between the interface and the script.
    pub trace: trace::Trace,
}

/// The value, or the error that the code threw, as the console writes it.
type Evaluated = Result<String, String>;

/// How a [`Spaces::restart`] went.
pub enum Went {
    Settled,
    /// The new version did not load, and the one of before still runs.
    Kept(String),
    Late,
}

pub struct Restarted {
    pub went: Went,
    /// The place in the console just before it, as a cursor has it.
    pub run: u64,
    pub line: u64,
}

impl Live {
    /// The number of the next console line.
    pub fn lines(&self) -> u64 {
        self.dropped + self.mirror.console.len() as u64
    }

    /// Why nothing can be done with the space now. The card is for the user alone.
    pub fn refuses(&self) -> Option<String> {
        if !self.asks.is_empty() {
            return Some("the permission card is open, and the user must answer it".into());
        }
        let reason = self.mirror.crashed.as_ref()?;
        Some(format!("stopped: {reason}"))
    }

    /// The window can have opened it under the project that owns the workspace of the agent.
    fn is_of(&self, place: &Place) -> bool {
        let project = self.project.as_ref().and_then(|p| p.parse().ok());
        self.of_app || project.is_some_and(|p: ProjectId| p == place.root || p == place.owner)
    }

    /// Does it run in the root of the agent itself, and not in the project that owns this workspace? The
    /// same path can run in both.
    fn is_own(&self, place: &Place) -> bool {
        let project = self.project.as_ref().and_then(|p| p.parse().ok());
        self.of_app || project == Some(place.root)
    }

    /// Do what an agent asks for, and let the window of the user show it.
    pub fn act(&mut self, client: &flume::Sender<Request>, request: Request) {
        self.mirror.typed(&request);
        self.trace.sent(&request, false);
        if let (
            Some((_, window)),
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

/// The copies of one window.
#[derive(Default)]
struct Copies {
    open: BTreeMap<InstanceId, Live>,
    /// The console of the spaces that closed, and why each one stopped. The last one is the newest.
    ended: VecDeque<(InstanceId, Live)>,
}

/// The run loop never locks this, because a space decides how long a change of its copy takes. The
/// run loop leaves a [`Note`].
type Lives = Arc<Mutex<Copies>>;

/// A picture that a window owes. Only this window can answer.
struct Owed {
    client: ClientId,
    answer: flume::Sender<Result<Picture, String>>,
}

/// What the window said that changes a copy.
enum Note {
    Open(InstanceId, Box<Live>),
    Said(InstanceId, Box<Request>),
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
    engines: Arc<Mutex<BTreeMap<ClientId, Engine>>>,
    pictures: Arc<Mutex<HashMap<u64, Owed>>>,
    /// The last number of a question to a window or to a space.
    tickets: Arc<AtomicU64>,
}

impl Spaces {
    pub fn new(
        root: PathBuf,
        settings: Arc<Settings>,
        store: Arc<Store>,
        asks: flume::Sender<SpacesAsk>,
        wake: Voice,
        work: WorkAccess,
        missions: crate::mission::Handle,
    ) -> Spaces {
        let shared = Shared {
            root,
            settings,
            store,
            asks,
            wake,
            work,
            missions,
            ears: Mutex::default(),
            listeners: Default::default(),
            desk: OnceLock::new(),
            #[cfg(feature = "data")]
            stores: OnceLock::new(),
        };
        Spaces {
            shared: Arc::new(shared),
            engines: Arc::default(),
            pictures: Arc::default(),
            tickets: Arc::default(),
        }
    }

    /// Give the power `tools` the handlers of the listener.
    pub fn serve_tools(&self, desk: Weak<Desk>) {
        let _ = self.shared.desk.set(desk);
    }

    /// Give the list of the stores what it reads.
    #[cfg(feature = "data")]
    pub fn serve_stores(&self, stores: crate::data::agent::AgentData) {
        let _ = self.shared.stores.set(stores);
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// What follows this agent, when a space started it.
    pub(crate) fn ear(&self, agent: AgentId) -> Option<Arc<agent_runs::Ear>> {
        self.shared.ears.lock().get(&agent).cloned()
    }

    /// The window is there and has spaces.
    pub(crate) fn serves(&self, client: ClientId) -> bool {
        self.engines.lock().contains_key(&client)
    }

    /// A space started this agent, and it has no tab.
    pub(crate) fn headless(&self, agent: AgentId) -> bool {
        self.ear(agent).is_some_and(|ear| ear.headless)
    }

    /// The message of a window. It never waits.
    pub fn handle(
        &self,
        client: ClientId,
        request: SpacesRequest,
        mailbox: impl FnOnce() -> Mailbox,
    ) {
        if let SpacesRequest::Picture { ticket, result } = request {
            let mut pictures = self.pictures.lock();
            if pictures.get(&ticket).is_some_and(|o| o.client == client)
                && let Some(owed) = pictures.remove(&ticket)
            {
                let _ = owed.answer.send(*result);
            }
            return;
        }
        let mut engines = self.engines.lock();
        // The last words of a window can come after its end.
        let starts = match &request {
            SpacesRequest::Look { .. } => true,
            SpacesRequest::Picture { .. } => false,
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
            SpacesRequest::Picture { .. } => {}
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
                            window: Some((client, engine.window.clone())),
                            run: self.ticket(),
                            ..Live::default()
                        };
                        Some(Note::Open(*instance, Box::new(live)))
                    }
                    other => {
                        let instance = other.instance();
                        let said = instance.zip(trace::request(other));
                        said.map(|(id, said)| Note::Said(id, Box::new(said)))
                    }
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
        options.services = Services {
            connections: Some(Arc::new(connections::Connections::new(
                self.shared.settings.clone(),
                self.shared.store.clone(),
            ))),
            vault: Some(Arc::new(secrets::Vault::new(self.shared.store.clone()))),
            agents: Some(Arc::new(agent_runs::Agents::new(
                self.shared.clone(),
                client,
                bench.clone(),
            ))),
            tools: Some(Arc::new(tools::Tools::new(self.shared.clone(), client))),
            instances: Some(Arc::new(instances::Lists {
                shared: self.shared.clone(),
                bench: bench.clone(),
                window: client,
            })),
        };
        options.house = Some(self.shared.clone());
        options.workshop = Some(self.library());
        // On every system. A page is a picture of a headless browser, and never runs in the window.
        options.html = HtmlMode::Frames;
        let host::Client { tx, rx } = host::spawn(options);
        let lives = Lives::default();
        let (held, to) = (lives.clone(), mailbox.clone());
        let (notes, noted) = flume::unbounded();
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new()
            .name(format!("spaces-{client:?}"))
            .spawn(move || {
                let say = |texts: Vec<Message>| texts.into_iter().for_each(|m| shared.wake.say(m));
                let forward = |event: Box<Event>| {
                    if let (Some(heard), Some(id)) = (take(&held, &event), event.instance()) {
                        let (at, all) = ((client, id), &shared.listeners);
                        say(match heard {
                            talk::Heard::Closed => all.closed(at),
                            talk::Heard::Sent {
                                event,
                                data,
                                calling,
                            } => all.heard(at, &event, &data, &calling, Instant::now()),
                        });
                    }
                    if !for_agents(&event) {
                        to.send(Message::SpacesEvent(SpacesEvent::Engine { event }));
                    }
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
                        Next::Note(None) => {
                            rx.iter().map(Box::new).for_each(forward);
                            break;
                        }
                        Next::Event(Some(event)) => {
                            noted.try_iter().for_each(|n| note_down(&held, n));
                            forward(event);
                        }
                        Next::Event(None) => break,
                    }
                }
                say(shared.listeners.window_gone(client));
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
        // Whoever waits for its picture hears at once that none comes.
        self.pictures.lock().retain(|_, owed| owed.client != client);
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
            let why = "No window shows this agent, so there is no place to run the space. Use space_test.";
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

    fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Ask the window of a running space for a picture of it, or of one view, with no side longer
    /// than `max` pixels.
    pub fn picture(
        &self,
        place: &Place,
        path: &str,
        view: Option<String>,
        max: u32,
        wait: Duration,
    ) -> Result<Picture, String> {
        let ticket = self.ticket();
        let (answer, answered) = flume::bounded(1);
        let asked = self.with_live(place, path, |instance, live, _| {
            if let Some(why) = live.refuses() {
                return Err(why);
            }
            let (client, window) = live.window.as_ref().ok_or("no window shows the space")?;
            let client = *client;
            self.pictures.lock().insert(ticket, Owed { client, answer });
            window.send(Message::SpacesEvent(SpacesEvent::Picture {
                ticket,
                instance,
                view,
                max,
            }));
            Ok(())
        });
        asked.ok_or(NOT_RUNNING)??;
        let result = answered.recv_timeout(wait);
        // An answer that comes later finds nobody.
        self.pictures.lock().remove(&ticket);
        result.unwrap_or_else(|e| {
            Err(match e {
                flume::RecvTimeoutError::Timeout => {
                    format!("no picture from the window in {} s", wait.as_secs())
                }
                flume::RecvTimeoutError::Disconnected => "closed before the picture".into(),
            })
        })
    }

    /// Ask the window to close the tab of a running space, and wait until the space has ended.
    /// `None` when it does not run, `false` when it did not end in time.
    pub fn stop(&self, place: &Place, path: &str, wait: Duration) -> Option<bool> {
        let end = Instant::now() + wait;
        let stopped = self.with_live(place, path, |instance, live, _| {
            if let Some((_, window)) = &live.window {
                let stop = SpacesEvent::Stop { instance };
                window.send(Message::SpacesEvent(stop));
            }
            instance
        })?;
        while self.with_live(place, path, |id, _, _| id) == Some(stopped) {
            if Instant::now() >= end {
                return Some(false);
            }
            std::thread::sleep(LOOK_EVERY);
        }
        Some(true)
    }

    /// Run code in a running space, as its console does, and wait for the value. The space hears it
    /// as no action of a person. The inner error is what the code threw.
    pub fn eval(
        &self,
        place: &Place,
        path: &str,
        source: String,
        wait: Duration,
    ) -> Result<Evaluated, String> {
        let ask = self.ticket();
        let (answer, answered) = flume::bounded(1);
        let sent = self.with_live(place, path, |instance, live, client| {
            if let Some(why) = live.refuses() {
                return Err(why);
            }
            if !live.mirror.ready {
                return Err("still loading".into());
            }
            live.evals.insert(ask, answer);
            let request = Request::Eval {
                instance,
                source,
                ask: Some(ask),
            };
            live.trace.sent(&request, false);
            let _ = client.send(request);
            Ok(())
        });
        sent.ok_or(NOT_RUNNING)??;
        answered.recv_timeout(wait).map_err(|e| {
            self.gave_up(place, path, e, wait, "the code", |live| {
                live.evals.remove(&ask);
            })
        })
    }

    /// What the Inspector and the Resources tabs of the window show of a running space. No tab
    /// changes, because the answer comes here alone.
    pub fn look(
        &self,
        place: &Place,
        path: &str,
        wait: Duration,
    ) -> Result<serde_json::Value, String> {
        let ask = self.ticket();
        let (answer, answered) = flume::bounded(1);
        let sent = self.with_live(place, path, |instance, live, client| {
            live.looks.insert(ask, answer);
            let _ = client.send(Request::Look { instance, ask });
        });
        sent.ok_or(NOT_RUNNING)?;
        answered.recv_timeout(wait).map_err(|e| {
            self.gave_up(place, path, e, wait, "the space", |live| {
                live.looks.remove(&ask);
            })
        })
    }

    /// Start a running space again from its files, and wait until it runs, stops, asks the user, or
    /// does not load. The window does nothing for it. `None` when the space does not run.
    pub fn restart(&self, place: &Place, path: &str, wait: Duration) -> Option<Restarted> {
        let (run, starts, line) = self.with_live(place, path, |id, live, client| {
            live.mirror.crashed = None;
            let request = Request::Reload { instance: id };
            live.trace.sent(&request, false);
            let _ = client.send(request);
            (live.run, live.starts, live.lines())
        })?;
        let end = Instant::now() + wait;
        loop {
            let went = self.with_live(place, path, |_, live, _| {
                // The version of before goes on when the new one does not load. Only a line of the
                // engine says it.
                let new = live.mirror.console.iter();
                let new = new.skip(line.saturating_sub(live.dropped) as usize);
                let kept = |l: &ConsoleLine| {
                    l.level == Level::Error && l.text.starts_with(host::RELOAD_FAILED)
                };
                match () {
                    _ if live.starts > starts || live.run != run => Some(Went::Settled),
                    _ if live.mirror.crashed.is_some() || !live.asks.is_empty() => {
                        Some(Went::Settled)
                    }
                    _ => {
                        let failed = new.clone().find(|l| kept(l));
                        failed.map(|l| Went::Kept(l.text.clone()))
                    }
                }
            });
            let went = match went {
                None => Went::Settled,
                Some(Some(went)) => went,
                Some(None) if Instant::now() >= end => Went::Late,
                Some(None) => {
                    std::thread::sleep(LOOK_EVERY);
                    continue;
                }
            };
            return Some(Restarted { went, run, line });
        }
    }

    /// Why no answer came from `whom` in a running space. `forget` takes the question back.
    fn gave_up(
        &self,
        place: &Place,
        path: &str,
        e: flume::RecvTimeoutError,
        wait: Duration,
        whom: &str,
        forget: impl FnOnce(&mut Live),
    ) -> String {
        let why = self.with_live(place, path, |_, live, _| {
            forget(live);
            live.refuses()
        });
        match (e, why) {
            (flume::RecvTimeoutError::Timeout, Some(_)) => format!(
                "no answer from {whom} in {} s. What it started can still run",
                wait.as_secs()
            ),
            (_, None) => format!("closed before an answer from {whom}"),
            (_, Some(Some(why))) => why,
            (_, Some(None)) => format!("started again before an answer from {whom}"),
        }
    }

    /// Read what is left of the space at `path` that closed last in this project: its console, and
    /// why it stopped.
    pub fn with_ended<T>(
        &self,
        place: &Place,
        path: &str,
        read: impl FnOnce(&Live) -> T,
    ) -> Option<T> {
        for own in [true, false] {
            for (lives, _) in self.windows(place) {
                let all = lives.lock();
                let mut ended = all.ended.iter().rev();
                let fits = |l: &Live| l.path == path && l.is_of(place) && (!own || l.is_own(place));
                if let Some((_, live)) = ended.find(|(_, l)| fits(l)) {
                    return Some(read(live));
                }
            }
        }
        None
    }

    /// The copies of each window and the way to its engine, the window of the agent first. No lock
    /// stays behind.
    fn windows(&self, place: &Place) -> Vec<(Lives, flume::Sender<Request>)> {
        let engines = self.engines.lock();
        let own = place.window.and_then(|w| engines.get_key_value(&w));
        let others = engines.iter().filter(|(w, _)| Some(**w) != place.window);
        let all = own.into_iter().chain(others);
        all.map(|(_, e)| (e.lives.clone(), e.client.clone()))
            .collect()
    }

    /// Read the space that runs at `path` in the project of an agent. The same path in another
    /// project is another space, with the files and the tasks of that project.
    pub fn with_live<T>(
        &self,
        place: &Place,
        path: &str,
        read: impl FnOnce(InstanceId, &mut Live, &flume::Sender<Request>) -> T,
    ) -> Option<T> {
        for own in [true, false] {
            for (lives, client) in self.windows(place) {
                let mut all = lives.lock();
                let mut here = all.open.iter_mut();
                let fits = |l: &Live| l.path == path && l.is_of(place) && (!own || l.is_own(place));
                if let Some((id, live)) = here.find(|(_, l)| fits(l)) {
                    return Some(read(*id, live, &client));
                }
            }
        }
        None
    }

    /// Read each space that runs in this project now, and one of the application in one window.
    pub fn each_live<T>(&self, place: &Place, read: impl Fn(&Live) -> T) -> Vec<T> {
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        for own in [true, false] {
            for (lives, _) in self.windows(place) {
                let all = lives.lock();
                let fits = |l: &&Live| l.is_of(place) && (!own || l.is_own(place));
                for live in all.open.values().filter(fits) {
                    if seen.insert(live.path.clone()) {
                        out.push(read(live));
                    }
                }
            }
        }
        out
    }

    /// The paths that run in this project now.
    pub fn running(&self, place: &Place) -> Vec<String> {
        self.each_live(place, |live| live.path.clone())
    }
}

/// Write what the window said into the copy.
fn note_down(lives: &Lives, note: Note) {
    let mut all = lives.lock();
    match note {
        Note::Open(instance, live) => {
            all.open.insert(instance, *live);
        }
        Note::Said(id, request) => {
            let Some(live) = all.open.get_mut(&id) else {
                return;
            };
            live.trace.sent(&request, true);
            live.mirror.typed(&request);
            // The user closed the card that shows the answers of before.
            if matches!(*request, Request::Permissions { open: false, .. }) {
                live.asks.clear();
            }
        }
    }
}

/// Write an event into the copy. The answer is for the agents that subscribed, and the caller says
/// it when the lock is free.
fn take(lives: &Lives, event: &Event) -> Option<talk::Heard> {
    // A picture is large and frequent, and the copy does not hold it.
    if matches!(event, Event::HtmlFrame { .. } | Event::Work { .. }) {
        return None;
    }
    let id = event.instance()?;
    let mut all = lives.lock();
    if let Event::Closed { .. } = event {
        if let Some(live) = all.open.remove(&id) {
            all.keep(id, live);
        }
        return Some(talk::Heard::Closed);
    }
    let live = all.open.get_mut(&id)?;
    // An answer that comes later finds nobody.
    if let Event::Evaluated { ask, ok, text, .. } = event {
        if let Some(answer) = live.evals.remove(ask) {
            let _ = answer.send(match ok {
                true => Ok(text.clone()),
                false => Err(text.clone()),
            });
        }
        return None;
    }
    if let Event::Inspect {
        ask: Some(ask),
        value,
        ..
    } = event
    {
        if let Some(answer) = live.looks.remove(ask) {
            let _ = answer.send(value.clone());
        }
        return None;
    }
    live.trace.came(event);
    // Not for the mirror: each agent can read that one, and an answer is for the agent that asked.
    if matches!(event, Event::Called { .. } | Event::Emitted { .. }) {
        return live.talk.take(event);
    }
    match event {
        // An agent may know that the space asks. The list is for the user: it names connections and
        // projects that neither the space nor the agent has to know. So can the text of a step.
        Event::Pick {
            instance,
            pick,
            ask,
        } => {
            let mut ask = ask.clone();
            ask.candidates.clear();
            match &mut ask.what {
                PickWhat::Confirm { body, .. } => body.0.clear(),
                PickWhat::Setup { start } => **start = Default::default(),
                // A tab of the user can be on it.
                PickWhat::Site { origin } => origin.clear(),
                // It holds the state of the sign-in.
                PickWhat::SignIn { url, .. } => url.0.clear(),
                _ => {}
            }
            live.mirror.apply(&Event::Pick {
                instance: *instance,
                pick: *pick,
                ask,
            });
        }
        _ => live.mirror.apply(event),
    }
    let extra = live.mirror.console.len().saturating_sub(CONSOLE_KEPT);
    live.mirror.console.drain(..extra);
    live.dropped += extra as u64;
    let extra = live.mirror.toasts.len().saturating_sub(TOASTS_KEPT);
    live.mirror.toasts.drain(..extra);
    match event {
        Event::Opened { manifest, .. } => {
            let of_app = manifest.space.scope.is_app();
            let moved = std::mem::replace(&mut live.of_app, of_app) != of_app;
            live.id = manifest.space.id.clone();
            live.name = manifest.space.name.clone();
            // Other agents reach it now. They get no event of before, and the ones of before no
            // event of now.
            if moved {
                live.talk.forget();
                return Some(talk::Heard::Closed);
            }
        }
        Event::Consent { rows, .. } => {
            live.asks = rows.iter().map(|r| r.text.clone()).collect();
        }
        // The runtime that had the code is gone, so its answers do not come.
        Event::Ready { .. } => {
            live.starts += 1;
            live.asks.clear();
            live.evals.clear();
        }
        Event::Crashed { .. } => {
            live.asks.clear();
            live.evals.clear();
        }
        _ => {}
    }
    None
}

/// What the engine says to the agents alone. The window does nothing with it.
fn for_agents(event: &Event) -> bool {
    matches!(
        event,
        Event::Evaluated { .. }
            | Event::Inspect { ask: Some(_), .. }
            | Event::Channel { .. }
            | Event::Called { .. }
            | Event::Emitted { .. }
    )
}

impl Copies {
    /// Keep the console of a space that closed. Its surfaces and whoever waits for it go.
    fn keep(&mut self, id: InstanceId, mut live: Live) {
        let whole = std::mem::take(&mut live.mirror);
        live.mirror.console = whole.console;
        live.mirror.crashed = whole.crashed;
        live.asks.clear();
        live.evals.clear();
        live.looks.clear();
        live.talk = Default::default();
        live.trace = Default::default();
        live.window = None;
        let same = |l: &Live| {
            let one = l.project == live.project || (l.of_app && live.of_app);
            l.path == live.path && one
        };
        self.ended.retain(|(_, l)| !same(l));
        self.ended.push_back((id, live));
        if self.ended.len() > ENDED_KEPT {
            self.ended.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use kubiq_spaces::manifest::Manifest;

    use super::*;

    /// The manifest says that a space is of the application, and each load says it again.
    #[test]
    fn a_space_of_the_application_is_of_every_place() {
        let place = || Place {
            owner: ProjectId::generate(),
            root: ProjectId::generate(),
            folder: None,
            window: None,
        };
        let (own, other) = (place(), place());
        let lives = Lives::default();
        let live = Live {
            project: Some(own.root.to_string()),
            ..Live::default()
        };
        note_down(&lives, Note::Open(1, Box::new(live)));
        let reaches = || {
            let all = lives.lock();
            [&own, &other].map(|place| all.open[&1].is_of(place))
        };
        for (scope, both) in [("project", false), ("app", true), ("project", false)] {
            let text = format!(
                "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1\"\nscope = \"{scope}\"\n"
            );
            let opened = Event::Opened {
                instance: 1,
                manifest: Box::new(Manifest::parse(&text).unwrap()),
                source: kubiq_spaces::proto::Source::Folder,
                signer: None,
                keeps: false,
            };
            let before = lives.lock().open[&1].of_app;
            let heard = take(&lives, &opened);
            assert_eq!(heard.is_some(), before != both, "{scope}");
            assert_eq!(reaches(), [true, both], "{scope}");
            let emitted = Event::Emitted {
                instance: 1,
                event: "a".into(),
                data: scope.into(),
            };
            take(&lives, &emitted);
            let all = lives.lock();
            let kept: Vec<_> = all.open[&1].talk.since(0).collect();
            assert_eq!(kept.len(), 1, "no event of the scope before");
        }
    }
}
