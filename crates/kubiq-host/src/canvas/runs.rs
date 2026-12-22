//! The life of a canvas agent: an illustrator (`crate::figures::illustrator`) that stays.
//!
//! 1. A message wakes the canvas ([`Canvases::wake`]). With no process there, the coordinator starts
//!    one ([`Canvases::next_start`], [`Canvases::run`]).
//! 2. A thread drives the process for one turn after another. A turn takes every message and every
//!    page event that waits. What comes while it runs waits for the next one.
//! 3. After [`IDLE`] without work the process stops. Its run directory and its session stay, and the
//!    next message resumes the session. If the harness cannot do that, a new session starts with the
//!    brief, the page and the comments.
//!
//! **To stop a run is to move it to [`Phase::Ending`] and to kill its process.** From then on no call
//! of it has an effect ([`Canvases::still`]). The next process starts only after the thread has let
//! go of the last one, because both use the same run directory.
//!
//! **The page cannot keep its agent at work.** A turn starts for a message ([`Canvases::wake`]) or
//! for events of the page ([`Canvases::nudge`]). A message starts one turn, and one more process
//! when its session does not resume. Events start [`EVENT_TURNS_MAX`] turns at most between two
//! messages, and none after a stop or a failure. So the number of starts has a limit that only a
//! message or *Retry* raises.
//!
//! **Nothing here survives a restart.** The startup sweep takes the run directories, a canvas that
//! still says `Working` reads as failed ([`Canvases::load`]), and *Retry* sends the messages again.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use agent_manager::io::{AgentInput, AgentKill, IoBridge};
use kubiq_proto::canvas::CanvasState;
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;
use serde_json::Value;

use super::store::Stored;
use super::{At, Bag, Canvases, NO_CANVAS, State, prompt};
use crate::conversation::UsageMeter;
use crate::figures::illustrator::Turn;
use crate::shelf::Files;

/// How long an agent without work keeps its process.
pub const IDLE: Duration = Duration::from_secs(10 * 60);
/// The longest one turn may take.
const TURN_MAX: Duration = Duration::from_secs(15 * 60);
/// How many turns in a row the page can start with its events alone. After that its events wait for
/// a message of the user or of the conversation's agent.
const EVENT_TURNS_MAX: u32 = 5;
/// The name the token meter files a canvas agent under.
const METER: &str = "canvas";

/// Every tool of the canvas agent.
pub const TOOLS: &[&str] = &[
    "canvas_write",
    "canvas_patch",
    "canvas_data",
    "canvas_look",
    "canvas_reply",
];

#[derive(Default)]
pub(super) struct Board {
    runs: HashMap<At, Run>,
    /// By the MCP key of the canvas agent.
    keys: HashMap<String, At>,
    /// The runs that need a process, oldest first.
    starts: VecDeque<At>,
    /// The ends that are not on disk yet, oldest first.
    settling: Vec<(At, End)>,
    /// The canvases that were stopped or that failed. The page cannot make their agent work again.
    pub(super) hushed: HashSet<At>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// No process. The session can still be there.
    Parked,
    /// It waits for the coordinator.
    Queued,
    Starting,
    Turn,
    /// The process waits for a message.
    Resting,
    /// The process goes away.
    Ending,
}

struct Run {
    key: AgentId,
    phase: Phase,
    /// A message waits for a turn.
    wake: bool,
    /// Events of the page wait for one.
    nudge: bool,
    /// A message, and not the page, started this turn.
    asked: bool,
    /// The events that this turn read.
    events: Vec<Value>,
    /// The run directory and the session go too.
    retire: bool,
    /// Counts the turns, so that a call of an earlier one is known.
    turn: u64,
    /// How many calls this turn made.
    calls: u32,
    /// How many of the pending messages this turn answers.
    in_flight: usize,
    /// How many turns in a row had page events only.
    event_turns: u32,
    /// The harness session to resume.
    session: Option<String>,
    /// This process resumed a session and has not ended a turn yet.
    resumed: bool,
    kill: Option<Arc<dyn AgentKill>>,
    deadline: Option<Instant>,
    /// Removes what the run left behind.
    clean: Option<Box<dyn FnOnce() + Send>>,
}

impl Run {
    fn new() -> Self {
        Self {
            key: AgentId::generate(),
            phase: Phase::Parked,
            wake: false,
            nudge: false,
            asked: false,
            events: Vec::new(),
            retire: false,
            turn: 0,
            calls: 0,
            in_flight: 0,
            event_turns: 0,
            session: None,
            resumed: false,
            kill: None,
            deadline: None,
            clean: None,
        }
    }

    /// It works, or something waits for it.
    fn busy(&self) -> bool {
        self.wake
            || self.nudge
            || matches!(self.phase, Phase::Queued | Phase::Starting | Phase::Turn)
    }
}

impl Board {
    /// Whether somebody works on the canvas, or will.
    pub(super) fn holds(&self, at: &At) -> bool {
        self.runs.get(at).is_some_and(Run::busy) || self.settling.iter().any(|(held, _)| held == at)
    }

    pub(super) fn in_flight(&self, at: &At) -> usize {
        self.runs.get(at).map_or(0, |run| run.in_flight)
    }

    pub(super) fn canvas_of(&self, key: &str) -> Option<&At> {
        self.keys.get(key)
    }

    #[cfg(test)]
    pub(super) fn key_of(&self, at: &At) -> Option<AgentId> {
        self.runs.get(at).map(|run| run.key)
    }

    /// Ask for a process if the run has none and needs one.
    fn queue(&mut self, at: &At) -> bool {
        let needs = |run: &&mut Run| run.phase == Phase::Parked && (run.wake || run.nudge);
        let Some(run) = self.runs.get_mut(at).filter(needs) else {
            return false;
        };
        run.phase = Phase::Queued;
        self.starts.push_back(at.clone());
        true
    }
}

/// Why a run ends.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// The user stopped the turn. The messages that wait go too, and the session stays.
    Stopped,
    /// The conversation or the host went away. The messages stay for *Retry*.
    Cut(String),
    Closed,
}

/// One call's right to change the canvas.
pub(super) struct Seat {
    pub at: At,
    turn: u64,
}

/// A canvas agent that the coordinator has to start.
pub struct Start {
    pub at: At,
    /// The MCP key of the canvas agent.
    pub key: AgentId,
    /// The session to resume.
    pub resume: Option<String>,
}

/// One that has started.
pub struct Started {
    pub at: At,
    pub bridge: Box<dyn IoBridge>,
    pub usage: Option<UsageMeter>,
    /// Removes the run directory, the session and the MCP key.
    pub clean: Box<dyn FnOnce() + Send>,
}

impl Canvases {
    // ── The run loop ────────────────────────────────────────────

    /// Whether a canvas agent works or waits for a process, so that the run loop must not sleep for
    /// long. It takes no lock, because the run loop asks at every pass.
    pub fn working(&self) -> bool {
        self.inner.working.load(Ordering::SeqCst) > 0
    }

    /// Whether a canvas agent works for this conversation, or will.
    pub fn works_for(&self, agent: AgentId) -> bool {
        let state = self.lock();
        let mut runs = state.board.runs.iter();
        runs.any(|(at, run)| at.agent == agent && run.busy())
    }

    fn count(&self, state: &State) {
        let working = state.board.runs.values().filter(|run| run.busy()).count();
        self.inner.working.store(working, Ordering::SeqCst);
    }

    /// The oldest canvas that needs a process.
    pub fn next_start(&self) -> Option<Start> {
        let mut state = self.lock();
        let at = state.board.starts.pop_front()?;
        let run = state.board.runs.get_mut(&at)?;
        run.phase = Phase::Starting;
        run.resumed = run.session.is_some();
        Some(Start {
            key: run.key,
            resume: run.session.clone(),
            at,
        })
    }

    /// Drive a started canvas agent, on a thread of its own.
    pub fn run(&self, started: Started) {
        let at = started.at.clone();
        let kill = started.bridge.killer();
        let stopped = {
            let mut state = self.lock();
            let Some(run) = state.board.runs.get_mut(&at) else {
                return;
            };
            run.kill = kill.clone();
            run.clean = Some(started.clean);
            run.phase == Phase::Ending
        };
        // It was closed while it started.
        if stopped && let Some(kill) = kill {
            self.kill_later(kill);
        }
        let (canvases, mut bridge, usage) = (self.clone(), started.bridge, started.usage);
        let place = at.clone();
        let spawned = std::thread::Builder::new()
            .name("canvas-agent".to_string())
            .spawn(move || {
                while let Some(prompt) = canvases.next_turn(&place) {
                    let turn = Turn {
                        who: "The canvas agent",
                        tools: TOOLS,
                        usage: usage.as_ref().map(|meter| (meter, METER)),
                    };
                    let ended = turn.run(bridge.as_mut(), prompt, |session, model| {
                        canvases.named(&place, session, model);
                    });
                    if !canvases.turn_ended(&place, ended) {
                        break;
                    }
                }
                let _ = bridge.send(AgentInput::Shutdown);
                // It waits for the process.
                drop(bridge);
                canvases.gone(&place);
            });
        if let Err(error) = spawned {
            self.not_started(&at, format!("Kubiq could not start a thread: {error}"));
        }
    }

    /// The harness did not start.
    pub fn not_started(&self, at: &At, reason: String) {
        let mut state = self.lock();
        if let Some(run) = state.board.runs.get_mut(at) {
            run.phase = Phase::Parked;
            run.wake = false;
            run.nudge = false;
            // Whatever is there, a new start does better without it.
            run.session = None;
        }
        state.board.hushed.insert(at.clone());
        state.board.settling.push((at.clone(), End::Cut(reason)));
        self.retire_parked(&mut state, at);
        self.count(&state);
        drop(state);
        self.settle_later(at.clone());
    }

    /// Stop the turns that take too long.
    pub fn stop_overdue(&self, now: Instant) {
        let late: Vec<At> = {
            let state = self.lock();
            let runs = state.board.runs.iter();
            runs.filter(|(_, run)| run.deadline.is_some_and(|deadline| deadline <= now))
                .map(|(at, _)| at.clone())
                .collect()
        };
        for at in late {
            let minutes = TURN_MAX.as_secs() / 60;
            let reason = format!("The canvas agent took more than {minutes} minutes.");
            self.end(at, End::Cut(reason));
        }
    }

    /// Stop the canvas agents of one conversation, whose harness went away. Their sessions go too.
    pub fn stop_for(&self, agent: AgentId, reason: &str) {
        self.stop_where(reason, |at| at.agent == agent);
    }

    /// Stop every canvas agent: the user turned the canvas off, or the host stops.
    pub fn stop_all(&self, reason: Option<&str>) {
        self.stop_where(reason.unwrap_or(super::OFF), |_| true);
    }

    fn stop_where(&self, reason: &str, which: impl Fn(&At) -> bool) {
        let ats: Vec<At> = {
            let mut state = self.lock();
            state.watching.retain(|at| !which(at));
            state
                .board
                .runs
                .keys()
                .filter(|at| which(at))
                .cloned()
                .collect()
        };
        for at in ats {
            let mut state = self.lock();
            if let Some(run) = state.board.runs.get_mut(&at) {
                run.retire = true;
            }
            drop(state);
            self.end(at, End::Cut(reason.to_string()));
        }
    }

    /// End a run now, and let the worker write it.
    pub(super) fn end(&self, at: At, end: End) {
        self.cut(&at, end);
        self.settle_later(at);
    }

    // ── Any thread ──────────────────────────────────────────────

    /// A message of the user or of the conversation's agent waits, or a *Retry*. Only this ends the
    /// silence after a stop or a failure.
    pub(super) fn wake(&self, at: &At) -> Result<(), String> {
        self.rouse(at, true);
        // The setting can go off after the last look at it. Whoever turned it off stopped the runs
        // that were there, and this one can be later.
        self.on()
            .inspect_err(|_| self.stop_where(super::OFF, |held| held == at))
    }

    /// Events of the page wait. They start a turn only for an agent that nobody stopped, that did
    /// not fail, and that had fewer than [`EVENT_TURNS_MAX`] such turns since the last message.
    pub(super) fn nudge(&self, at: &At) {
        self.rouse(at, false);
    }

    fn rouse(&self, at: &At, message: bool) {
        let mut state = self.lock();
        let board = &mut state.board;
        if message {
            board.hushed.remove(at);
        } else if board.hushed.contains(at) {
            return;
        }
        let run = board.runs.entry(at.clone()).or_insert_with(Run::new);
        if !message && run.event_turns >= EVENT_TURNS_MAX {
            return;
        }
        board.keys.insert(run.key.to_string(), at.clone());
        run.wake |= message;
        run.nudge |= !message;
        let start = board.queue(at);
        self.count(&state);
        drop(state);
        self.inner.changed.notify_all();
        if start {
            self.ping();
        }
    }

    /// The coordinator starts a process, and it can be asleep.
    fn ping(&self) {
        self.inner.voice.say(Message::Ping { nonce: 0 });
    }

    /// Kill a process. It waits for a program of the system, so the worker does it.
    fn kill_later(&self, kill: Arc<dyn AgentKill>) {
        self.inner.shelf.later(move || {
            if let Err(error) = kill.kill() {
                tracing::warn!("a canvas agent was not killed: {error:#}");
            }
        });
    }

    /// Stop a run in memory. What it does from here on changes nothing. [`Self::settle`] has to
    /// follow, because until then the canvas counts as one that somebody works on.
    pub(super) fn cut(&self, at: &At, end: End) {
        let mut state = self.lock();
        let state = &mut *state;
        let closed = end == End::Closed;
        state.looks.retain(|_, (held, _)| held != at);
        if end != End::Stopped {
            state.bags.remove(at);
        }
        state.board.hushed.insert(at.clone());
        state.board.settling.push((at.clone(), end));
        let mut kill = None;
        if let Some(run) = state.board.runs.get_mut(at) {
            run.wake = false;
            run.nudge = false;
            run.in_flight = 0;
            run.retire |= closed;
            match run.phase {
                Phase::Queued => {
                    state.board.starts.retain(|held| held != at);
                    run.phase = Phase::Parked;
                }
                // Nothing runs, so there is nothing to stop.
                Phase::Resting if !run.retire => {}
                Phase::Starting | Phase::Turn | Phase::Resting => {
                    run.phase = Phase::Ending;
                    run.deadline = None;
                    kill = run.kill.take();
                }
                Phase::Parked | Phase::Ending => {}
            }
        }
        self.retire_parked(state, at);
        self.count(state);
        self.inner.changed.notify_all();
        if let Some(kill) = kill {
            self.kill_later(kill);
        }
    }

    /// Let go of a run that has no process and that nobody resumes. A message that came after the
    /// stop gets a new run.
    fn retire_parked(&self, state: &mut State, at: &At) {
        let board = &mut state.board;
        let done = |run: &Run| run.retire && run.phase == Phase::Parked;
        if board.runs.get(at).is_some_and(done)
            && let Some(run) = board.runs.remove(at)
        {
            board.keys.remove(&run.key.to_string());
            if run.wake {
                let mut next = Run::new();
                next.wake = true;
                board.keys.insert(next.key.to_string(), at.clone());
                board.runs.insert(at.clone(), next);
            }
            if let Some(clean) = run.clean {
                self.inner.shelf.later(clean);
            }
        }
    }

    fn settle_later(&self, at: At) {
        self.later(move |canvases| {
            if let Err(reason) = canvases.settle(&at) {
                canvases.refuse(&at, reason);
            }
        });
    }

    /// Write how a run ended. After [`Self::cut`].
    pub(super) fn settle(&self, at: &At) -> Result<(), String> {
        self.settled(&self.files(at.agent), at).map(|_| ())
    }

    /// One canvas, with each end that is not on disk yet written first. Every reader comes through
    /// here, so an end takes only the messages that were there before it, and never one that was
    /// added after it.
    pub(super) fn settled(&self, files: &Files, at: &At) -> Result<Option<Stored>, String> {
        let stored = self.inner.store.load(&files.agent, &at.id);
        let (ends, held) = {
            let board = &mut self.lock().board;
            let mine = board.settling.extract_if(.., |(held, _)| held == at);
            let ends: Vec<End> = mine.map(|(_, end)| end).collect();
            (ends, board.holds(at))
        };
        let Some(mut stored) = stored else {
            // The conversation can be deleted by now.
            return match ends.iter().all(|end| matches!(end, End::Cut(_))) {
                true => Ok(None),
                false => Err(NO_CANVAS.to_string()),
            };
        };
        let mut changed = false;
        for end in ends {
            if stored.closed() {
                break;
            }
            let worked = stored.record.state == CanvasState::Working;
            stored.record.state = match end {
                End::Closed => CanvasState::Closed,
                End::Stopped if worked => CanvasState::Idle,
                End::Cut(reason) if worked => CanvasState::Failed { reason },
                End::Stopped | End::Cut(_) => continue,
            };
            // The messages stay after a failure, for *Retry*.
            if !matches!(stored.record.state, CanvasState::Failed { .. }) {
                stored.pending.clear();
            }
            changed = true;
        }
        if changed {
            self.save(files, at, &mut stored)?;
        }
        if stored.record.state == CanvasState::Working && !held {
            stored.record.state = CanvasState::Failed {
                reason: super::LEFT_BEHIND.to_string(),
            };
        }
        Ok(Some(stored))
    }

    // ── The thread of a run ─────────────────────────────────────

    /// Wait for work. `None` when the process has to go: it was stopped, or it was idle too long.
    fn rest(&self, at: &At) -> Option<bool> {
        let until = Instant::now() + self.inner.idle;
        let mut state = self.lock();
        loop {
            let run = state.board.runs.get_mut(at)?;
            if run.phase == Phase::Ending {
                return None;
            }
            if run.wake || run.nudge {
                run.asked = std::mem::take(&mut run.wake);
                run.nudge = false;
                run.phase = Phase::Turn;
                run.turn += 1;
                run.calls = 0;
                run.deadline = Some(Instant::now() + TURN_MAX);
                // A session that knows nothing yet gets the whole canvas.
                let new = run.session.is_none();
                self.count(&state);
                return Some(new);
            }
            let now = Instant::now();
            if now >= until {
                run.phase = Phase::Ending;
                self.count(&state);
                return None;
            }
            run.phase = Phase::Resting;
            run.deadline = None;
            self.count(&state);
            let wait = self.inner.changed.wait_timeout(state, until - now);
            state = wait.unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// The prompt of the next turn: every message and every event that waits.
    fn next_turn(&self, at: &At) -> Option<String> {
        loop {
            let new = self.rest(at)?;
            let files = self.files(at.agent);
            let stored = self.load(&files, at).filter(|stored| !stored.closed());
            let Some(mut stored) = stored else {
                if let Some(run) = self.lock().board.runs.get_mut(at) {
                    run.phase = Phase::Ending;
                    run.retire = true;
                }
                return None;
            };
            let events = {
                let mut state = self.lock();
                let state = &mut *state;
                let run = state.board.runs.get_mut(at)?;
                if run.phase != Phase::Turn {
                    return None;
                }
                let events = state
                    .bags
                    .get_mut(at)
                    .map(|bag: &mut Bag| {
                        let dropped = std::mem::take(&mut bag.dropped);
                        (std::mem::take(&mut bag.events), dropped)
                    })
                    .unwrap_or_default();
                run.in_flight = stored.pending.len();
                run.events = events.0.clone();
                // A message that waits does not say who started the turn: it stays after a failure.
                match run.asked {
                    true => run.event_turns = 0,
                    false if events.0.is_empty() => {}
                    false => run.event_turns += 1,
                }
                events
            };
            // The turn before this one read it already.
            if stored.pending.is_empty() && events.0.is_empty() {
                if stored.record.state == CanvasState::Working {
                    stored.record.state = CanvasState::Idle;
                    self.keep(&files, at, &mut stored);
                }
                continue;
            }
            let doc = self
                .inner
                .store
                .doc(&files.agent, &at.id, stored.record.current);
            let prompt = prompt::turn(&stored, doc.as_ref(), new, &events.0, events.1);
            stored.agent_revision = stored.record.current;
            stored.record.state = CanvasState::Working;
            self.keep(&files, at, &mut stored);
            return Some(prompt);
        }
    }

    fn keep(&self, files: &crate::shelf::Files, at: &At, stored: &mut Stored) {
        if let Err(error) = self.save(files, at, stored) {
            tracing::warn!(canvas = %at.id, "{error}");
        }
    }

    /// The harness named its session and its model.
    fn named(&self, at: &At, session: Option<String>, model: Option<String>) {
        if let Some(run) = self.lock().board.runs.get_mut(at)
            && session.is_some()
        {
            run.session = session;
        }
        let Some(model) = model else {
            return;
        };
        let files = self.files(at.agent);
        if let Some(mut stored) = self.load(&files, at)
            && stored.record.model.as_ref() != Some(&model)
        {
            stored.record.model = Some(model);
            self.keep(&files, at, &mut stored);
        }
    }

    /// Write how a turn ended. `false` when the process has to go.
    fn turn_ended(&self, at: &At, ended: Result<(), String>) -> bool {
        let files = self.files(at.agent);
        let read = {
            let mut state = self.lock();
            let state = &mut *state;
            let Some(run) = state.board.runs.get_mut(at) else {
                return false;
            };
            // Whoever stopped it writes the end.
            if run.phase != Phase::Turn {
                return false;
            }
            run.deadline = None;
            let read = std::mem::take(&mut run.in_flight);
            let resumed = std::mem::replace(&mut run.resumed, false);
            let events = std::mem::take(&mut run.events);
            if ended.is_err() {
                run.phase = Phase::Ending;
                if resumed && run.calls == 0 {
                    // The session cannot be resumed, so the same messages go to a new one.
                    tracing::info!(canvas = %at.id, "a canvas session did not resume: {ended:?}");
                    run.session = None;
                    run.wake |= run.asked;
                    run.nudge |= !run.asked;
                    if let Some(bag) = state.bags.get_mut(at) {
                        bag.events.splice(0..0, events);
                    }
                    self.count(state);
                    return false;
                }
                // Its messages stay, and only a new one or *Retry* sends them again.
                run.nudge = false;
                if !run.wake {
                    state.board.hushed.insert(at.clone());
                }
            } else {
                run.phase = Phase::Resting;
            }
            self.count(state);
            read
        };
        let good = ended.is_ok();
        if let Some(mut stored) = self.load_as_is(&files, at) {
            stored.record.state = match ended {
                Err(reason) => CanvasState::Failed { reason },
                Ok(()) => {
                    stored.pending.drain(..read.min(stored.pending.len()));
                    match stored.pending.is_empty() {
                        true => CanvasState::Idle,
                        false => CanvasState::Working,
                    }
                }
            };
            self.keep(&files, at, &mut stored);
        }
        good
    }

    fn load_as_is(&self, files: &crate::shelf::Files, at: &At) -> Option<Stored> {
        let stored = self.inner.store.load(&files.agent, &at.id);
        stored.filter(|stored| !stored.closed())
    }

    /// The process is gone. A message that came meanwhile starts the next one.
    fn gone(&self, at: &At) {
        let mut state = self.lock();
        let Some(run) = state.board.runs.get_mut(at) else {
            return;
        };
        run.phase = Phase::Parked;
        run.kill = None;
        self.retire_parked(&mut state, at);
        let start = state.board.queue(at);
        self.count(&state);
        drop(state);
        if start {
            self.ping();
        }
    }

    // ── The calls of the canvas agent ───────────────────────────

    /// The canvas of the agent that calls, while its turn runs.
    pub(super) fn seat(&self, key: &str) -> Result<Seat, String> {
        self.on()?;
        let mut state = self.lock();
        let board = &mut state.board;
        let at = board
            .keys
            .get(key)
            .ok_or("only the agent of a canvas can use this tool")?;
        let run = board
            .runs
            .get_mut(at)
            .filter(|run| run.phase == Phase::Turn)
            .ok_or("this canvas agent was stopped. End your turn.")?;
        run.calls += 1;
        Ok(Seat {
            at: at.clone(),
            turn: run.turn,
        })
    }

    /// Whether the turn that made a call still runs. Ask it with the files in hand.
    pub(super) fn still(&self, seat: &Seat) -> Result<(), String> {
        let state = self.lock();
        let run = state.board.runs.get(&seat.at);
        match run.is_some_and(|run| run.phase == Phase::Turn && run.turn == seat.turn) {
            true => Ok(()),
            false => Err("this canvas agent was stopped. End your turn.".to_string()),
        }
    }
}
