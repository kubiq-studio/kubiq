//! The companion canvas: a live page beside a conversation, which a background agent writes
//! (proposal, §11).
//!
//! 1. The conversation's agent opens a canvas and sends messages to it, over the `kubiq-canvas`
//!    server (`crate::mcp::canvas`). Each call answers at once.
//! 2. The canvas agent writes the page with the tools of `kubiq-canvas-page` ([`page`]). It has no
//!    other tool. [`runs`] starts it, joins the messages that wait, and stops it when it is idle.
//! 3. The window that drives the conversation shows the page, and sends what the user does there as
//!    [`CanvasRequest`] ([`Canvases::request`]).
//!
//! **What the page says is data.** An event, an error text and a comment's anchor can all be forged
//! by the page. The canvas agent gets them marked as such, and the conversation's agent never does.
//!
//! **Locks and files.** [`State`] holds memory only. The files of an agent need its
//! [`Files`], shared with the figures (`crate::shelf`), and whoever has them may take the state lock
//! after that, never before. A change is said to the window while the files are held, so the window
//! hears the changes in their order. The run loop never takes the files: it hands the work to the
//! shelf's worker.

mod bundle;
pub mod page;
mod prompt;
pub mod runs;
mod save;
pub mod store;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use kubiq_proto::bus::Voice;
use kubiq_proto::canvas::{
    Anchor, CANVASES_MAX, COMMENTS_MAX, CanvasComment, CanvasEvent, CanvasId, CanvasRecord,
    CanvasRequest, CanvasState, CommentEntry, EVENT_BYTES_MAX, Looked, Pack, SNAPSHOT_BYTES_MAX,
    Snapshot, TEXT_BYTES_MAX,
};
use kubiq_proto::conversation::{ConvUpdate, Subagent};
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;
use serde_json::Value;

use crate::figures::Figures;
use crate::figures::placing::Feed;
use crate::mcp::{AgentFacts, FigureWindow};
use crate::settings::Settings;
use crate::shelf::{Files, Shelf};
use crate::web_assets::WebAssets;
use store::{Store, Stored};

/// The most canvases one conversation keeps, the closed ones included.
const KEPT_MAX: usize = 20;
/// The most messages that wait for one canvas agent.
const PENDING_MAX: usize = 50;
/// The most entries in the thread of one comment.
const THREAD_MAX: usize = 50;
/// The most page events that wait for the next turn.
const EVENTS_MAX: usize = 50;
/// The most page events in [`EVENTS_SPAN`].
const EVENTS_RATE: usize = 30;
const EVENTS_SPAN: Duration = Duration::from_secs(10);
/// The most lines of errors, and of findings, that one look carries.
const LOOK_LINES_MAX: usize = 40;

const OFF: &str = "The canvas is turned off in the settings.";
/// Why a canvas that no agent works on is not ready.
const LEFT_BEHIND: &str = "Kubiq stopped before the canvas agent finished.";
const NO_CANVAS: &str = "This conversation does not have this canvas.";
const CLOSED: &str = "This canvas is closed. Its page stays readable.";

/// One canvas of one conversation. A fork has canvases with the same ids, so the id is not enough.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct At {
    pub agent: AgentId,
    pub id: CanvasId,
}

/// The canvas service. Cheap to clone.
#[derive(Clone)]
pub struct Canvases {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    shelf: Arc<Shelf>,
    figures: Figures,
    settings: Arc<Settings>,
    /// A window that draws an SVG, for a look and for a pin.
    window: FigureWindow,
    voice: Voice,
    /// Memory only. Never held over disk work or over a call to a harness.
    state: Mutex<State>,
    /// A run has work, or it has to end.
    changed: Condvar,
    /// How many canvas agents work, so that the run loop can ask without the lock.
    working: AtomicUsize,
    /// How long an agent without work keeps its process.
    idle: Duration,
}

#[derive(Default)]
struct State {
    /// The agents that have a transcript, by their MCP key.
    live: HashMap<String, Live>,
    /// The canvases whose document the driving window follows.
    watching: HashSet<At>,
    /// What each page emitted and no turn has read.
    bags: HashMap<At, Bag>,
    looks: HashMap<u64, (At, mpsc::Sender<Result<Looked, String>>)>,
    last_look: u64,
    board: runs::Board,
}

#[derive(Default)]
struct Live {
    /// Opened and not yet placed in the transcript.
    fresh: Vec<CanvasId>,
}

#[derive(Default)]
struct Bag {
    events: Vec<Value>,
    /// How many were refused for their size, their number or their rate.
    dropped: u32,
    recent: VecDeque<Instant>,
    /// The worker will look at this bag.
    scheduled: bool,
}

/// Where a request of the window can write.
pub struct Desk {
    /// The conversation, for the window that draws a pinned picture.
    pub facts: AgentFacts,
    /// The project folder, or why nothing can be saved there.
    pub folder: Result<PathBuf, String>,
    /// Has the libraries, or downloads them to this host.
    pub packs: Arc<Mutex<WebAssets>>,
}

/// At most `max` characters of `text`.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// `text` as one line of at most `max` characters.
fn line(text: &str, max: usize) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    clip(&words.join(" "), max)
}

/// A message to the canvas agent, or why it is none.
fn message(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("The message is empty.".to_string());
    }
    if text.len() > TEXT_BYTES_MAX {
        return Err(format!(
            "The message is larger than {} KB.",
            TEXT_BYTES_MAX / 1024
        ));
    }
    Ok(text)
}

impl Canvases {
    /// `root` is the config root. `figures` lends its shelf, because both kinds of card are in the
    /// same directory of a conversation.
    pub fn new(
        root: PathBuf,
        figures: Figures,
        settings: Arc<Settings>,
        window: FigureWindow,
        voice: Voice,
        idle: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store: Store::new(root.join("sessions")),
                shelf: figures.shelf(),
                figures,
                settings,
                window,
                voice,
                state: Mutex::default(),
                changed: Condvar::new(),
                working: AtomicUsize::new(0),
                idle,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn files(&self, agent: AgentId) -> Files {
        self.inner.shelf.take(&agent.to_string())
    }

    fn later(&self, work: impl FnOnce(&Canvases) + Send + 'static) {
        let canvases = self.clone();
        self.inner.shelf.later(move || work(&canvases));
    }

    fn on(&self) -> Result<(), String> {
        match self.inner.settings.host_shared().canvas {
            true => Ok(()),
            false => Err(OFF.to_string()),
        }
    }

    fn say(&self, at: &At, event: CanvasEvent) {
        self.inner.voice.say(Message::CanvasEvent {
            agent_id: at.agent,
            canvas_id: at.id.clone(),
            event: Box::new(event),
        });
    }

    /// Say something that only a window with the page open needs.
    fn say_open(&self, at: &At, event: impl FnOnce() -> CanvasEvent) {
        if self.lock().watching.contains(at) {
            self.say(at, event());
        }
    }

    fn refuse(&self, at: &At, reason: impl Into<String>) {
        let reason = reason.into();
        self.say(at, CanvasEvent::Refused { reason });
    }

    /// One canvas as it is now. One that says `Working` with no agent behind it failed: the host
    /// stopped, or its files are from another process.
    fn load(&self, files: &Files, at: &At) -> Option<Stored> {
        self.settled(files, at).unwrap_or_else(|error| {
            tracing::warn!(canvas = %at.id, "{error}");
            None
        })
    }

    /// Write a canvas and tell the window. A conversation that was deleted meanwhile gets no
    /// directory back.
    fn save(&self, files: &Files, at: &At, stored: &mut Stored) -> Result<(), String> {
        let read = self.lock().board.in_flight(at);
        stored.record.waiting = stored.pending.len().saturating_sub(read) as u32;
        stored.record.saves += 1;
        self.inner
            .store
            .save(&files.agent, stored)
            .map_err(|error| format!("Kubiq could not write the canvas: {error}"))?;
        if self.inner.shelf.is_gone(&files.agent) {
            self.inner.store.remove(&files.agent);
            return Err("This conversation was deleted.".to_string());
        }
        self.say(at, CanvasEvent::Changed(Box::new(stored.record.clone())));
        Ok(())
    }

    // ── The conversation's agent ────────────────────────────────

    /// Open a canvas and give its agent the brief.
    pub fn open(
        &self,
        asker: &str,
        title: &str,
        brief: &str,
        packs: Vec<Pack>,
    ) -> Result<CanvasId, String> {
        self.on()?;
        let agent = self.chat(asker)?;
        let title = line(title, 120);
        if title.is_empty() {
            return Err("`title` is required".to_string());
        }
        let brief = message(brief).map_err(|error| format!("`brief`: {error}"))?;
        let files = self.files(agent);
        if self.inner.shelf.is_gone(asker) {
            return Err("This conversation was deleted.".to_string());
        }
        let ids = self.inner.store.ids(asker);
        let open = ids
            .iter()
            .filter_map(|id| self.inner.store.load(asker, id))
            .filter(|held| !held.closed())
            .map(|held| format!("{} \"{}\"", held.record.id, held.record.title))
            .collect::<Vec<_>>();
        if open.len() >= CANVASES_MAX {
            return Err(format!(
                "this conversation has {CANVASES_MAX} open canvases, which is the limit: {}. Send a \
                 message to one of them, or close one.",
                open.join(", ")
            ));
        }
        if ids.len() >= KEPT_MAX {
            return Err(format!(
                "this conversation has {KEPT_MAX} canvases, which is the limit"
            ));
        }
        let mut stored = Stored::new(asker, title, brief.to_string(), packs);
        stored.pending = vec![prompt::FIRST.to_string()];
        stored.record.state = CanvasState::Working;
        let at = At {
            agent,
            id: stored.record.id.clone(),
        };
        self.save(&files, &at, &mut stored)?;
        // The pump places the card, by the answer that names the id or at the end of the turn.
        if let Some(live) = self.lock().live.get_mut(asker) {
            live.fresh.push(at.id.clone());
        }
        self.wake(&at)?;
        Ok(at.id)
    }

    /// Send a message of the conversation's agent to the canvas agent.
    pub fn send(&self, asker: &str, id: &CanvasId, text: &str) -> Result<(), String> {
        self.on()?;
        let at = self.at(asker, id)?;
        let text = message(text)?;
        self.enqueue(&at, prompt::from_agent(text))
    }

    pub fn status(&self, asker: &str, id: &CanvasId) -> Result<CanvasRecord, String> {
        self.on()?;
        let at = self.at(asker, id)?;
        let stored = self.load(&self.files(at.agent), &at);
        Ok(stored.ok_or(NO_CANVAS)?.record)
    }

    pub fn close(&self, asker: &str, id: &CanvasId) -> Result<(), String> {
        self.on()?;
        let at = self.at(asker, id)?;
        self.cut(&at, runs::End::Closed);
        self.settle(&at)
    }

    /// The conversation behind a key. Only one with a transcript has a place for the card.
    fn chat(&self, asker: &str) -> Result<AgentId, String> {
        let state = self.lock();
        if state.board.canvas_of(asker).is_some() {
            return Err("you write the page of a canvas, so you cannot open one".to_string());
        }
        asker
            .parse()
            .ok()
            .filter(|_| state.live.contains_key(asker))
            .ok_or_else(|| "only an agent in a chat can use a canvas".to_string())
    }

    fn at(&self, asker: &str, id: &CanvasId) -> Result<At, String> {
        Ok(At {
            agent: self.chat(asker)?,
            id: id.clone(),
        })
    }

    /// Add one message for the canvas agent, and start its turn if none runs.
    fn enqueue(&self, at: &At, note: String) -> Result<(), String> {
        let files = self.files(at.agent);
        let mut stored = self.load(&files, at).ok_or(NO_CANVAS)?;
        self.enqueue_in(&files, at, &mut stored, note)
    }

    fn enqueue_in(
        &self,
        files: &Files,
        at: &At,
        stored: &mut Stored,
        note: String,
    ) -> Result<(), String> {
        // The caller waited for the files, and the setting can be off by now.
        self.on()?;
        if stored.closed() {
            return Err(CLOSED.to_string());
        }
        if stored.pending.len() >= PENDING_MAX {
            return Err(format!(
                "{PENDING_MAX} messages already wait for the canvas agent. Wait until it has read them."
            ));
        }
        stored.pending.push(note);
        stored.record.state = CanvasState::Working;
        self.save(files, at, stored)?;
        self.wake(at)
    }

    // ── The window ──────────────────────────────────────────────

    /// A request of the window that drives the conversation. The run loop calls this, so it changes
    /// memory here and hands the rest to a thread.
    pub fn request(&self, at: At, request: CanvasRequest, desk: Desk) {
        match request {
            CanvasRequest::Leave => {
                let mut state = self.lock();
                state.watching.remove(&at);
                state.looks.retain(|_, (held, _)| *held != at);
                return;
            }
            CanvasRequest::Looked { look, result } => {
                let mut state = self.lock();
                if state.looks.get(&look).is_some_and(|(held, _)| *held == at)
                    && let Some((_, answer)) = state.looks.remove(&look)
                {
                    let _ = answer.send(result.map(|looked| trimmed(*looked)));
                }
                return;
            }
            _ => {}
        }
        if let Err(reason) = self.on() {
            return self.refuse(&at, reason);
        }
        match request {
            CanvasRequest::PageEvent {
                revision,
                name,
                value,
            } => self.page_event(at, revision, &name, value),
            CanvasRequest::Stop => self.end(at, runs::End::Stopped),
            CanvasRequest::Close => self.end(at, runs::End::Closed),
            // These two wait for a window or copy large files, so they do not hold up the worker.
            CanvasRequest::Pin { snapshot } => self.apart(at, move |canvases, at| {
                canvases.pin(at, snapshot, &desk.facts)
            }),
            CanvasRequest::Save => self.apart(at, move |canvases, at| {
                let path = canvases.save_to(at, &desk.folder?, &desk.packs)?;
                canvases.say(at, CanvasEvent::Saved { path });
                Ok(())
            }),
            CanvasRequest::Watch => {
                self.lock().watching.insert(at.clone());
                self.later(move |canvases| {
                    if let Err(reason) = canvases.show(&at) {
                        canvases.refuse(&at, reason);
                    }
                });
            }
            request => self.later(move |canvases| {
                if let Err(reason) = canvases.edit(&at, request) {
                    canvases.refuse(&at, reason);
                }
            }),
        }
    }

    fn apart(
        &self,
        at: At,
        work: impl FnOnce(&Canvases, &At) -> Result<(), String> + Send + 'static,
    ) {
        let canvases = self.clone();
        let to = at.clone();
        let spawned = std::thread::Builder::new()
            .name("canvas-export".to_string())
            .spawn(move || {
                if let Err(reason) = work(&canvases, &at) {
                    canvases.refuse(&at, reason);
                }
            });
        if let Err(error) = spawned {
            self.refuse(&to, format!("Kubiq could not start a thread: {error}"));
        }
    }

    /// Everything a window needs to show the page.
    fn show(&self, at: &At) -> Result<(), String> {
        let files = self.files(at.agent);
        let stored = self.load(&files, at).ok_or(NO_CANVAS)?;
        self.say(at, CanvasEvent::Changed(Box::new(stored.record.clone())));
        // A canvas without a page yet says so by its record.
        if let Some(doc) = self
            .inner
            .store
            .doc(&files.agent, &at.id, stored.record.current)
        {
            self.say(at, CanvasEvent::Doc(Box::new(doc)));
        }
        self.say(at, CanvasEvent::Comments(stored.comments));
        Ok(())
    }

    /// What the user did to the canvas. The error is for the user.
    fn edit(&self, at: &At, request: CanvasRequest) -> Result<(), String> {
        let files = self.files(at.agent);
        let mut stored = self.load(&files, at).ok_or(NO_CANVAS)?;
        let now = crate::coordinator::now_ms();
        let entry = |text: &str| CommentEntry {
            from_agent: false,
            text: text.to_string(),
            at: now,
        };
        match request {
            CanvasRequest::Prompt { text } => {
                let note = prompt::from_user(message(&text)?);
                self.enqueue_in(&files, at, &mut stored, note)?;
            }
            CanvasRequest::Comment { anchor, text } => {
                let text = message(&text)?;
                if stored.comments.len() >= COMMENTS_MAX {
                    return Err(format!("A canvas has {COMMENTS_MAX} comments at most."));
                }
                let comment = CanvasComment {
                    number: stored
                        .comments
                        .iter()
                        .map(|it| it.number)
                        .max()
                        .unwrap_or(0)
                        + 1,
                    anchor: held_anchor(anchor),
                    thread: vec![entry(text)],
                    resolved: false,
                };
                let note = prompt::commented(&comment, text);
                stored.comments.push(comment);
                self.enqueue_in(&files, at, &mut stored, note)?;
                self.say_open(at, || CanvasEvent::Comments(stored.comments));
            }
            CanvasRequest::ReplyComment { number, text } => {
                let text = message(&text)?;
                let comment = comment_mut(&mut stored, number)?;
                room(comment)?;
                comment.thread.push(entry(text));
                comment.resolved = false;
                let note = prompt::commented(comment, text);
                self.enqueue_in(&files, at, &mut stored, note)?;
                self.say_open(at, || CanvasEvent::Comments(stored.comments));
            }
            CanvasRequest::ResolveComment { number, resolved } => {
                comment_mut(&mut stored, number)?.resolved = resolved;
                self.save(&files, at, &mut stored)?;
                self.say_open(at, || CanvasEvent::Comments(stored.comments));
            }
            CanvasRequest::ShowRevision { number } => {
                let known = stored.record.revisions.iter().any(|it| it.number == number);
                let doc = known
                    .then(|| self.inner.store.doc(&files.agent, &at.id, number))
                    .flatten()
                    .ok_or("Kubiq does not have this revision any more.")?;
                stored.record.current = number;
                stored.record.packs = doc.packs.clone();
                self.save(&files, at, &mut stored)?;
                self.say_open(at, || CanvasEvent::Doc(Box::new(doc)));
            }
            CanvasRequest::Retry => {
                if !matches!(stored.record.state, CanvasState::Failed { .. }) {
                    return Err("The canvas did not fail.".to_string());
                }
                if stored.pending.is_empty() {
                    let note = prompt::AGAIN.to_string();
                    return self.enqueue_in(&files, at, &mut stored, note);
                }
                stored.record.state = CanvasState::Working;
                self.save(&files, at, &mut stored)?;
                self.wake(at)?;
            }
            other => tracing::warn!("a canvas request took the wrong way: {other:?}"),
        }
        Ok(())
    }

    /// The page emitted an event. It waits in memory for the next turn, and an idle agent gets one
    /// ([`Canvases::events_came`]).
    fn page_event(&self, at: At, revision: u64, name: &str, value: Value) {
        let mut state = self.lock();
        // A window that shows no page has none that can emit.
        if !state.watching.contains(&at) {
            return;
        }
        let bag = state.bags.entry(at.clone()).or_default();
        let now = Instant::now();
        while bag
            .recent
            .front()
            .is_some_and(|then| now.duration_since(*then) > EVENTS_SPAN)
        {
            bag.recent.pop_front();
        }
        let event =
            serde_json::json!({"revision": revision, "name": line(name, 64), "value": value});
        if bag.recent.len() >= EVENTS_RATE
            || bag.events.len() >= EVENTS_MAX
            || event.to_string().len() > EVENT_BYTES_MAX
        {
            bag.dropped = bag.dropped.saturating_add(1);
            return;
        }
        bag.recent.push_back(now);
        bag.events.push(event);
        if !std::mem::replace(&mut bag.scheduled, true) {
            drop(state);
            self.later(move |canvases| canvases.events_came(&at));
        }
    }

    fn events_came(&self, at: &At) {
        let files = self.files(at.agent);
        let stored = self.load(&files, at);
        let takes = stored.is_some_and(|stored| {
            matches!(
                stored.record.state,
                CanvasState::Idle | CanvasState::Working
            ) && stored.record.current > 0
        });
        let mut state = self.lock();
        if !takes {
            // A page cannot make a canvas that failed or that is closed work again.
            state.bags.remove(at);
            return;
        }
        if let Some(bag) = state.bags.get_mut(at) {
            bag.scheduled = false;
        }
        drop(state);
        self.nudge(at);
    }

    /// Make a figure of a picture of the page, and place it in the transcript.
    fn pin(&self, at: &At, snapshot: Snapshot, facts: &AgentFacts) -> Result<(), String> {
        let stored = {
            let files = self.files(at.agent);
            self.load(&files, at).ok_or(NO_CANVAS)?
        };
        let svg = match snapshot {
            Snapshot::Svg(svg) if svg.len() <= SNAPSHOT_BYTES_MAX => svg,
            Snapshot::Svg(_) => return Err("The picture is too large to pin.".to_string()),
            // The checks of an SVG figure refuse an image in it, so a wrapped PNG cannot pass.
            Snapshot::Png(_) => {
                return Err(
                    "This page draws pixels, and a figure needs an SVG. Ask the canvas for an SVG \
                     version to pin it."
                        .to_string(),
                );
            }
        };
        let title = stored.record.title;
        let (drawn, _) = self
            .inner
            .window
            .draw_svg(&self.inner.figures, facts, &title, svg)
            .map_err(|reason| format!("The picture cannot be a figure: {reason}"))?;
        let figure = self
            .inner
            .figures
            .pin(&at.agent.to_string(), title, drawn)?;
        // No turn claims it, so the run loop puts it at the end of the transcript.
        self.inner.voice.say(Message::ConversationUpdate {
            agent_id: at.agent,
            seq: 0,
            update: Box::new(ConvUpdate::Figure(Box::new(
                kubiq_proto::figure::FigureBlock {
                    figure,
                    tool_call: None,
                    subagent: None,
                },
            ))),
            raw: None,
        });
        Ok(())
    }

    // ── The life of the conversation ────────────────────────────

    /// The feed a conversation's pump places its cards from. It also says that this agent has a
    /// transcript, so take it before the harness can call the tool.
    pub fn feed(&self, agent: AgentId) -> CanvasFeed {
        self.lock().live.entry(agent.to_string()).or_default();
        CanvasFeed {
            canvases: self.clone(),
            agent,
        }
    }

    /// The user deleted this conversation. [`Figures::forget`] takes the directory away.
    pub fn forget(&self, agent: AgentId) {
        self.stop_for(agent, "The conversation was deleted.");
        let mut state = self.lock();
        state.live.remove(&agent.to_string());
        state.bags.retain(|at, _| at.agent != agent);
        state.board.hushed.retain(|at| at.agent != agent);
    }

    /// Copy the canvases of `from` for its fork, whose `files` the caller has. The fork's canvases
    /// are idle: the messages that wait belong to the first conversation.
    pub fn copy(&self, files: &Files, from: AgentId) {
        let from = from.to_string();
        let store = &self.inner.store;
        for id in store.ids(&from) {
            if self.inner.shelf.is_gone(&files.agent) {
                break;
            }
            let Some(mut stored) = store.load(&from, &id) else {
                continue;
            };
            stored.owner = files.agent.clone();
            stored.pending.clear();
            stored.record.waiting = 0;
            if !stored.closed() {
                stored.record.state = CanvasState::Idle;
            }
            // A revision can go away while this reads.
            stored.record.revisions.retain(|it| {
                store
                    .doc(&from, &id, it.number)
                    .is_some_and(|doc| store.save_doc(&files.agent, &id, &doc).is_ok())
            });
            let kept = |number| stored.record.revisions.iter().any(|it| it.number == number);
            if !kept(stored.record.current) {
                stored.record.current = stored.record.revisions.last().map_or(0, |it| it.number);
            }
            stored.record.saves += 1;
            if let Err(error) = store.save(&files.agent, &stored) {
                tracing::warn!(canvas = %id, "a canvas was not copied to the fork: {error}");
            }
            if self.inner.shelf.is_gone(&files.agent) {
                store.remove(&files.agent);
            }
        }
    }
}

fn comment_mut(stored: &mut Stored, number: u64) -> Result<&mut CanvasComment, String> {
    stored
        .comments
        .iter_mut()
        .find(|it| it.number == number)
        .ok_or_else(|| format!("This canvas has no comment {number}."))
}

fn room(comment: &CanvasComment) -> Result<(), String> {
    match comment.thread.len() < THREAD_MAX {
        true => Ok(()),
        false => Err(format!("A comment has {THREAD_MAX} answers at most.")),
    }
}

/// An anchor inside its limits. The page can forge each field.
fn held_anchor(anchor: Anchor) -> Anchor {
    let part = |value: f32| match value.is_finite() {
        true => value.clamp(0.0, 1.0),
        false => 0.0,
    };
    Anchor {
        data_id: anchor.data_id.map(|it| line(&it, 200)),
        path: anchor.path.map(|it| line(&it, 500)),
        text: line(&anchor.text, 200),
        x: part(anchor.x),
        y: part(anchor.y),
        revision: anchor.revision,
    }
}

/// What a window saw, inside its limits.
fn trimmed(mut looked: Looked) -> Looked {
    let lines = |lines: Vec<String>| -> Vec<String> {
        let few = lines.iter().take(LOOK_LINES_MAX);
        few.map(|it| line(it, 400)).collect()
    };
    looked.errors = lines(looked.errors);
    looked.findings = lines(looked.findings);
    let size = match &looked.snapshot {
        Some(Snapshot::Svg(text) | Snapshot::Png(text)) => text.len(),
        None => 0,
    };
    if size > SNAPSHOT_BYTES_MAX {
        looked.snapshot = None;
        looked
            .findings
            .push("Kubiq left the picture out, because it is too large.".to_string());
    }
    looked
}

/// The canvases of one conversation, as its pump asks for them.
pub struct CanvasFeed {
    canvases: Canvases,
    agent: AgentId,
}

impl Feed for CanvasFeed {
    type Id = CanvasId;
    const TOOL: &'static str = crate::mcp::catalogue::KUBIQ_CANVAS;

    fn find(text: &str) -> Vec<CanvasId> {
        CanvasId::find_all(text)
    }

    fn take_fresh(&self) -> Vec<CanvasId> {
        match self.canvases.lock().live.get_mut(&self.agent.to_string()) {
            Some(live) => std::mem::take(&mut live.fresh),
            None => Vec::new(),
        }
    }

    fn all(&self) -> Vec<CanvasId> {
        let files = self.canvases.files(self.agent);
        self.canvases.inner.store.ids(&files.agent)
    }

    fn placed(&self, id: &CanvasId) {
        if let Some(live) = self.canvases.lock().live.get_mut(&self.agent.to_string()) {
            live.fresh.retain(|held| held != id);
        }
    }

    fn card(
        &self,
        id: &CanvasId,
        _tool_call: Option<String>,
        _subagent: Option<Subagent>,
    ) -> Option<(ConvUpdate, u64)> {
        let at = At {
            agent: self.agent,
            id: id.clone(),
        };
        let files = self.canvases.files(self.agent);
        let record = self.canvases.load(&files, &at)?.record;
        let saves = record.saves;
        Some((ConvUpdate::Canvas(Box::new(record)), saves))
    }
}

#[cfg(test)]
mod tests;
