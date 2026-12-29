//! The host's end of one worker: it starts the worker, checks every frame that comes back, and
//! ends it.
//!
//! The rule of this file: **a worker is not trusted.** A fault in QuickJS or in the compiler can
//! give its process to the code of a space. So nothing here believes a frame. A message is
//! checked as if the script had sent it to the host directly, a call runs against the grants that
//! the host keeps, a surface, an instance and a generation are the host's own, and every number
//! that a limit uses is counted or measured here.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::channel::Talk;
use crate::dialogs::{Reply, Show};
use crate::html::{HtmlHost, HtmlOpen};
use crate::picks;
use crate::powers::{self, CallError, Env};
use crate::process::{Life, WorkerMode};
use crate::programs::{Notice, Programs};
use crate::proto::{
    self, ConsoleLine, Event, HostStats, InstanceId, Level, PowerStats, Stats, WorkerStats,
};
use crate::runtime::{
    self, Book, Boot, CONSOLE_LINE_CAP, CONSOLE_LINES_PER_STEP, EVAL_CAP, EVENT_NAME_CAP, Entry,
    HOT_CAP, MESSAGE_CAP, PENDING_CALLS_CAP, STACK_FRAMES, STACK_LINE_CAP, STATE_CAP,
    STEP_BYTES_CAP, STEP_MESSAGES_CAP, StateStore, TIMERS_CAP, cut, loader,
};
use crate::scopes::SpaceScope;
use crate::wire::{self, Ask, OTHER_BUILD, ReadError, StateOp, ToHost, ToWorker};
use crate::workbench::Watcher;
use crate::worker::lock;

/// A worker has this long to say that it runs.
pub const START_TIMEOUT: Duration = Duration::from_secs(20);
/// The host ends a worker whose step is this long past `limits.step_ms`, by the clock of its
/// processor, or this long past five times that on the wall.
pub const STEP_MARGIN: Duration = Duration::from_millis(1_000);
/// As `runtime::WALL_FACTOR`.
const WALL_FACTOR: u32 = 5;
/// Frames of a worker that wait for the loop of the instance. With more, the reader waits, and so
/// does the worker.
const HEARD_CAP: usize = 8 << 20;
/// Frames for a worker that it has not read. With more, the worker does not read, and it ends.
const UNREAD_CAP: usize = 128 << 20;
/// How often the host looks at a step that runs.
const LOOK: Duration = Duration::from_millis(100);
/// How long the inspector waits for the part of the worker.
const INSPECT_WAIT: Duration = Duration::from_secs(2);
/// The report of a worker about itself.
const REPORT_CAP: usize = 64 << 10;
/// The time that the host gives a step for one question of the worker, beside the time that the
/// host took for the answer: the worker compiles what it got. The host sets it from the size of
/// its own answer.
const ASK_BASE: Duration = Duration::from_millis(20);
const ASK_PER_KIB: Duration = Duration::from_millis(2);
/// All questions of one step give it no more than this.
const ASK_CAP: Duration = Duration::from_secs(10);
/// How often the host looks at the memory of a worker that has nothing to do.
const MEMORY_LOOK: Duration = Duration::from_secs(1);
/// The resident memory of a worker may pass the limit of its process by this much: the pages of
/// the executable count for the one and not for the other.
const MEMORY_MARGIN: u64 = 128 << 20;

/// Takes the answer of a call, from any thread, back to the instance's loop.
pub type Answers = Arc<dyn Fn(u64, Result<Value, CallError>) + Send + Sync>;
/// Takes one frame of the worker, or the reason why no more come, to the instance's loop. The
/// number is the bytes that the frame had on the pipe.
pub type Heard = Arc<dyn Fn(usize, Result<ToHost, Lost>) + Send + Sync>;

/// Why the pipe gave no frame.
#[derive(Debug, Clone)]
pub enum Lost {
    /// The worker closed its end: it ended, or something ended it.
    Closed,
    /// The worker sent what the host does not accept. The text says what.
    Broke(String),
}

/// Bytes that the reader has handed on and the loop has not handled yet.
#[derive(Default)]
struct Credit {
    waiting: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Credit {
    /// Wait for room, then count `bytes`. False when nobody listens any more.
    fn take(&self, bytes: usize) -> bool {
        let mut waiting = self.waiting.lock().unwrap();
        while waiting.0 > 0 && waiting.0 + bytes > HEARD_CAP && !waiting.1 {
            waiting = self.changed.wait(waiting).unwrap();
        }
        waiting.0 += bytes;
        !waiting.1
    }

    fn give(&self, bytes: usize) {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.0 = waiting.0.saturating_sub(bytes);
        self.changed.notify_all();
    }

    fn close(&self) {
        self.waiting.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

pub struct RemoteOptions {
    pub instance: InstanceId,
    pub env: Arc<Env>,
    pub state: Arc<Mutex<StateStore>>,
    pub html: Arc<dyn HtmlHost>,
    pub answers: Answers,
    /// Where the thread of a program says that it has output. `Remote::output` takes it.
    pub output: Notice,
    pub heard: Heard,
    /// Counts loads of this instance. It keeps call ids of two runtimes apart.
    pub generation: u64,
    pub reloaded: bool,
    pub theme: (bool, BTreeMap<String, String>),
    pub settings: Value,
    /// The instance's clock, for `ConsoleLine::at`.
    pub opened: Instant,
    pub mode: WorkerMode,
}

/// A step of the worker that the host knows has started.
struct Step {
    began: Instant,
    /// The processor time of the worker at that moment, where the system gives it.
    cpu: Option<Duration>,
    /// A person started it. The flag holds for the limit of a step and not longer.
    by_user: bool,
}

/// A call that waits for its answer.
struct Call {
    /// `fs`, `http` and so on ([`power_of`]), for the counts. Empty for anything else.
    power: &'static str,
    dialog: bool,
    began: Instant,
}

pub struct Remote {
    instance: InstanceId,
    generation: u64,
    env: Arc<Env>,
    state: Arc<Mutex<StateStore>>,
    html: Arc<dyn HtmlHost>,
    answers: Answers,
    output: Notice,
    programs: Programs,
    /// The lists of Kubiq that the script listens to.
    watcher: Watcher,
    /// What agents of Kubiq have of the script.
    talk: Talk,
    opened: Instant,
    step_limit: Duration,

    to: flume::Sender<Vec<u8>>,
    unread: Arc<AtomicUsize>,
    /// An answer to a question of the worker waits for the pipe. The writer clears it.
    replying: Arc<AtomicBool>,
    /// The worker is a process that must lock itself down.
    locks: bool,
    credit: Arc<Credit>,
    life: Box<dyn Life>,

    book: Book,
    /// The pages that run in a browser in the window. The host sees no press on them.
    live: BTreeSet<String>,
    calls: HashMap<u64, Call>,
    last_call: u64,
    /// The events of the step that runs. They leave together when it ends.
    staged: Vec<Event>,
    staged_bytes: usize,
    lines: usize,
    out: Vec<Event>,
    /// Every byte that came since `take_out`, and the frames that made work and no event: a
    /// message that was refused, a call, a question. The rate of the instance counts them.
    heard_bytes: usize,
    heard_frames: usize,
    step: Option<Step>,
    /// Requests that the worker has not answered, and if a person started each.
    owed: HashMap<u64, bool>,
    /// When the wait for the oldest of them started, on the clock of the host. The end of a step
    /// starts it again.
    owed_since: Option<Instant>,
    /// The time that the questions of the worker gave the step that runs or comes next.
    extra: Duration,
    next_seq: u64,
    close_seq: Option<u64>,
    closed: bool,
    /// The tokens of the addresses of the pages. The console does not show them.
    tokens: Vec<String>,
    entry: Option<Result<(), String>>,
    fatal: Option<String>,
    hello: Option<String>,
    started: Instant,
    /// When the worker was stopped, and until when.
    paused: Option<(Instant, Instant)>,
    memory_at: Instant,
    inspected: Option<Value>,
    /// The request of the inspector that the worker has not answered, and when it went.
    inspect_seq: Option<(u64, Instant)>,

    memory: u64,
    timers: u32,
    events: u64,
    messages: u64,
    longest: Duration,
    worker: WorkerStats,
    powers: BTreeMap<String, PowerStats>,
    cpu_seen: Option<(Instant, Duration)>,
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.shut();
    }
}

fn power_of(op: &str) -> &'static str {
    match op.split('.').next() {
        Some("fs") => "fs",
        Some("http") => "http",
        Some("proc") => "proc",
        // The picker of a project and of an agent is a part of this one.
        Some("kubiq" | "projects") => "kubiq",
        Some("connections") => "connections",
        Some("secrets") => "secrets",
        Some("oidc") => "oidc",
        Some("agents") => "agents",
        Some("shell") => "shell",
        Some("tools") => "tools",
        _ => "",
    }
}

impl Remote {
    /// Start a worker and give it what it needs to load the space. The worker has not said
    /// anything yet when this returns.
    pub fn start(options: RemoteOptions) -> Result<Remote, String> {
        let manifest = &options.env.manifest;
        let line = options.env.line;
        let info = json!({
            "id": manifest.space.id,
            "name": manifest.space.name,
            "version": manifest.space.version,
            "api": line.version.to_string(),
            "settings": options.settings,
            "reloaded": options.reloaded,
            "theme": { "dark": options.theme.0, "tokens": options.theme.1 },
            "channel": manifest.permissions.channel,
        })
        .to_string();
        let boot = Boot {
            generation: options.generation,
            memory_mb: manifest.limits.memory_mb as u64,
            step_ms: manifest.limits.step_ms as u64,
            entry: manifest.space.entry.clone(),
            info,
            state: options.state.lock().unwrap().values.clone(),
            lock: options.mode.locks(),
            wire: wire::VERSION,
            compile: false,
        };
        // The SDK is compiled once in the host, from its own files, and each worker gets the
        // result. So a worker starts without that work, and a test can give a line of its own.
        let init = ToWorker::Init {
            boot: serde_json::to_string(&boot).map_err(|e| e.to_string())?,
            modules: line
                .modules
                .iter()
                .map(|(name, file)| (name.to_string(), file.to_string()))
                .collect(),
            files: line
                .compiled()
                .iter()
                .map(|(name, c)| (name.to_string(), c.code.clone(), c.map.to_words()))
                .collect(),
        };
        let link = options
            .mode
            .connect()
            .map_err(|e| format!("Cannot start the process of the space: {e}"))?;

        // One thread writes, so a worker that does not read holds nobody.
        let (to, frames) = flume::unbounded::<Vec<u8>>();
        let unread = Arc::new(AtomicUsize::new(0));
        let replying = Arc::new(AtomicBool::new(false));
        let (mut writer, counted, open) = (link.writer, unread.clone(), replying.clone());
        let _ = std::thread::Builder::new()
            .name("space-to-worker".into())
            .spawn(move || {
                for bytes in frames.iter() {
                    // The answer to a question is on its way. The worker may ask again when it
                    // has read it, and not before.
                    if bytes.get(4) == Some(&wire::REPLY) {
                        open.store(false, Ordering::Relaxed);
                    }
                    let done = wire::write(&mut writer, &bytes);
                    counted.fetch_sub(bytes.len(), Ordering::Relaxed);
                    if done.is_err() {
                        break;
                    }
                }
            });
        // One thread reads, so a worker that sends slowly, in pieces or not at all holds nobody.
        let credit = Arc::new(Credit::default());
        let (mut reader, room, heard) = (link.reader, credit.clone(), options.heard);
        let _ = std::thread::Builder::new()
            .name("space-from-worker".into())
            .spawn(move || {
                loop {
                    let (bytes, frame) = read_frame(&mut reader);
                    let last = frame.is_err();
                    if !room.take(bytes) {
                        break;
                    }
                    heard(bytes, frame);
                    if last {
                        break;
                    }
                }
            });

        let now = Instant::now();
        let remote = Remote {
            instance: options.instance,
            generation: options.generation,
            step_limit: Duration::from_millis(manifest.limits.step_ms as u64),
            env: options.env,
            state: options.state,
            html: options.html,
            answers: options.answers,
            output: options.output,
            programs: Programs::default(),
            watcher: Watcher::default(),
            talk: Talk::default(),
            opened: options.opened,
            to,
            unread,
            replying,
            locks: options.mode.locks(),
            credit,
            life: link.life,
            book: Book::default(),
            live: BTreeSet::new(),
            calls: HashMap::new(),
            last_call: options.generation << 32,
            staged: Vec::new(),
            staged_bytes: 0,
            lines: 0,
            out: Vec::new(),
            heard_bytes: 0,
            heard_frames: 0,
            step: None,
            owed: HashMap::new(),
            owed_since: None,
            extra: Duration::ZERO,
            next_seq: 1,
            close_seq: None,
            closed: false,
            tokens: Vec::new(),
            entry: None,
            fatal: None,
            hello: None,
            started: now,
            paused: None,
            memory_at: now,
            inspected: None,
            inspect_seq: None,
            memory: 0,
            timers: 0,
            events: 0,
            messages: 0,
            longest: Duration::ZERO,
            worker: WorkerStats::default(),
            powers: BTreeMap::new(),
            cpu_seen: None,
        };
        remote.write(init.encode());
        Ok(remote)
    }

    fn write(&self, bytes: Vec<u8>) {
        self.unread.fetch_add(bytes.len(), Ordering::Relaxed);
        let _ = self.to.send(bytes);
    }

    fn tell(&self, frame: ToWorker) {
        if self.fatal.is_none() {
            self.write(frame.encode());
        }
    }

    /// A request that the worker answers with the end of a step.
    fn ask(&mut self, by_user: bool) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.owed_since.is_none() {
            // The wait for an answer starts now, on the clock of the host.
            self.owed_since = Some(Instant::now());
        }
        self.owed.insert(seq, by_user);
        seq
    }

    /// End the worker for the reason `reason`. The interface shows it on the crash card.
    pub fn fail(&mut self, reason: impl Into<String>) {
        if self.fatal.is_none() {
            let reason = self.clean(cut(&reason.into(), CONSOLE_LINE_CAP));
            self.fatal = Some(reason);
            // What the last step said before it stopped helps the author.
            self.out.append(&mut self.staged);
        }
        self.shut();
    }

    /// End the worker, its programs and its pages. Nothing of it can act after this.
    fn shut(&mut self) {
        if self.paused.take().is_some() {
            self.life.pause(false);
        }
        self.life.kill();
        self.credit.close();
        self.programs.stop();
        self.watcher.stop();
        self.env.dialogs.close();
        for (surface, kind) in std::mem::take(&mut self.book.surfaces) {
            if kind == "html" {
                self.html.close(self.instance, self.generation, &surface);
            }
        }
    }

    /// Take the tokens of the pages out of a text for a person.
    fn clean(&self, mut text: String) -> String {
        for token in &self.tokens {
            if text.contains(token.as_str()) {
                text = text.replace(token.as_str(), "…");
            }
        }
        text
    }

    fn at(&self) -> u64 {
        self.opened.elapsed().as_millis() as u64
    }

    /// A line from the host about this runtime.
    pub fn system(&mut self, text: &str) {
        let line = ConsoleLine {
            level: Level::System,
            text: text.into(),
            at: self.at(),
            origin: None,
            stack: None,
        };
        self.out.push(Event::Console {
            instance: self.instance,
            line,
        });
    }

    /// Keep one event of the step that runs. A worker that sends more than a step may send is
    /// not the worker that this build made, and it ends.
    fn stage(&mut self, event: Event, bytes: usize) {
        if self.staged.len() >= STEP_MESSAGES_CAP || self.staged_bytes + bytes > STEP_BYTES_CAP {
            return self.fail(format!(
                "More than {STEP_MESSAGES_CAP} messages or {} MiB in one step.",
                STEP_BYTES_CAP >> 20
            ));
        }
        self.staged_bytes += bytes;
        self.messages += 1;
        self.staged.push(event);
    }

    /// A line of the host about a message of the step that runs. It counts as a line of the script.
    fn note(&mut self, text: String) {
        self.lines += 1;
        if self.lines <= CONSOLE_LINES_PER_STEP {
            let line = ConsoleLine {
                level: Level::Warn,
                text: self.clean(cut(&text, CONSOLE_LINE_CAP)),
                at: self.at(),
                origin: None,
                stack: None,
            };
            self.staged.push(Event::Console {
                instance: self.instance,
                line,
            });
        }
    }

    /// One frame of the worker, or the end of its pipe. The answer is a change of the state that
    /// the other runtime of the instance has to hear.
    pub fn heard(&mut self, bytes: usize, frame: Result<ToHost, Lost>) -> Option<StateOp> {
        self.credit.give(bytes);
        self.heard_bytes += bytes;
        self.expire();
        if self.fatal.is_some() {
            return None;
        }
        let frame = match frame {
            Ok(frame) => frame,
            Err(Lost::Broke(_)) if self.hello.is_none() => {
                self.fail(OTHER_BUILD);
                return None;
            }
            Err(Lost::Broke(what)) => {
                self.fail(format!("The process of the space was ended: {what}."));
                return None;
            }
            Err(Lost::Closed) => {
                let how = self
                    .life
                    .ended()
                    .unwrap_or_else(|| "its pipe closed".into());
                let how = how.trim_end_matches('.');
                self.fail(format!("The process of the space ended: {how}."));
                return None;
            }
        };
        match frame {
            // Only the first one counts. A worker cannot say later that it holds more or less.
            ToHost::Hello { .. } if self.hello.is_some() => {}
            ToHost::Hello { version, lock } => {
                let lock = cut(&lock, 256);
                if version != wire::VERSION {
                    self.fail(OTHER_BUILD);
                } else if let Some(missing) = self.locks.then(|| lock::missing(&lock)).flatten() {
                    // The worker says the same and stops. The host does not take its word for it.
                    self.fail(missing);
                }
                self.hello = Some(lock);
                // The start of the process is not the time of a request.
                if self.owed_since.is_some() {
                    self.owed_since = Some(Instant::now());
                }
            }
            ToHost::Begin { .. } if self.step.is_some() => {
                // A second start would give the step a new clock and a new count of lines.
                self.fail("The process of the space was ended: a step inside a step.");
            }
            ToHost::Begin { seq } => {
                let by_user = self.owed.get(&seq).copied().unwrap_or(false);
                self.step = Some(Step {
                    began: Instant::now(),
                    cpu: self.life.cpu(),
                    by_user,
                });
                self.book.step(by_user);
                self.lines = 0;
            }
            ToHost::End {
                seq,
                memory,
                timers,
                ..
            } => {
                if let Some(step) = self.step.take() {
                    self.longest = self.longest.max(step.began.elapsed());
                    self.events += 1;
                }
                self.owed.remove(&seq);
                self.extra = Duration::ZERO;
                self.owed_since = (!self.owed.is_empty()).then(Instant::now);
                if self.close_seq == Some(seq) {
                    self.closed = true;
                }
                self.book.step(false);
                self.memory = memory;
                self.timers = timers.min(TIMERS_CAP as u64) as u32;
                self.staged_bytes = 0;
                self.out.append(&mut self.staged);
            }
            ToHost::Send { kind, text } => {
                // An agent gets no address of a page. A token has no character that JSON escapes.
                let text = match kind.as_str() {
                    "channel" | "called" | "emit" => self.clean(text),
                    _ => text,
                };
                // The same check that the worker made. Only this answer counts.
                match runtime::send(&mut self.book, self.instance, &kind, &text) {
                    Ok(sent) => {
                        if let Some(page) = sent.closed_page {
                            self.html.close(self.instance, self.generation, &page);
                        }
                        match sent.event {
                            Some(Event::Clipboard { .. })
                                if self.env.grants.is_off(SpaceScope::Clipboard) =>
                            {
                                self.heard_frames += 1;
                                self.note("ui.clipboard.write: the scope `clipboard` is off for this space in the settings of Kubiq.".into());
                            }
                            Some(
                                event @ (Event::Channel { .. }
                                | Event::Called { .. }
                                | Event::Emitted { .. }),
                            ) => self.talks(event, text.len()),
                            Some(event) => self.stage(event, text.len()),
                            None => self.heard_frames += 1,
                        }
                        if let Some(text) = sent.note {
                            self.note(text);
                        }
                    }
                    Err(_) => self.heard_frames += 1,
                }
            }
            ToHost::Console {
                level,
                text,
                origin,
                stack,
            } => {
                self.lines += 1;
                if self.lines <= CONSOLE_LINES_PER_STEP + 1 {
                    let line = ConsoleLine {
                        level: runtime::level_of(level),
                        text: self.clean(cut(&text, CONSOLE_LINE_CAP)),
                        at: self.at(),
                        origin: origin.filter(|o| o.len() <= STACK_LINE_CAP),
                        stack: stack.map(|s| {
                            s.lines()
                                .filter(|l| l.len() <= STACK_LINE_CAP + 16)
                                .take(STACK_FRAMES)
                                .collect::<Vec<_>>()
                                .join("\n")
                        }),
                    };
                    // A console line counts for the bytes of the step, and the count of lines
                    // is its own limit. It does not count as a message of the script.
                    let size = line.text.len() + line.stack.as_ref().map_or(0, String::len);
                    if self.staged_bytes + size > STEP_BYTES_CAP {
                        return {
                            self.fail(format!(
                                "More than {} MiB in one step.",
                                STEP_BYTES_CAP >> 20
                            ));
                            None
                        };
                    }
                    self.staged_bytes += size;
                    self.staged.push(Event::Console {
                        instance: self.instance,
                        line,
                    });
                }
            }
            ToHost::Call { id, op, text } => {
                self.heard_frames += 1;
                self.call(id, op, text)
            }
            ToHost::Kill { id } => self.programs.kill(id),
            ToHost::State(op) => {
                let size = match &op {
                    StateOp::Set(k, v) => k.len() + v.len(),
                    StateOp::Delete(k) => k.len(),
                    StateOp::Clear => 0,
                };
                if size <= STATE_CAP && self.state.lock().unwrap().apply(op.clone()).is_ok() {
                    return Some(op);
                }
                // The worker counted its own copy. The store also has the keys of the others.
                if let StateOp::Set(key, _) = &op {
                    self.note(format!(
                        "`{}` was not saved. All instances of this space store {} KiB together, and there is no room for it.",
                        cut(key, 100),
                        STATE_CAP >> 10
                    ));
                }
            }
            ToHost::HtmlEmit {
                surface,
                name,
                data,
            } => {
                self.heard_frames += 1;
                let page = self.book.surfaces.get(&surface).map(String::as_str) == Some("html");
                if page && data.len() <= MESSAGE_CAP && name.len() <= EVENT_NAME_CAP {
                    let data = serde_json::from_str(&data).unwrap_or(Value::Null);
                    self.html
                        .emit(self.instance, self.generation, &surface, &name, &data);
                }
            }
            ToHost::HtmlAnswer {
                surface,
                call,
                ok,
                data,
            } => {
                self.heard_frames += 1;
                let page = self.book.surfaces.get(&surface).map(String::as_str) == Some("html");
                if page && data.len() <= MESSAGE_CAP {
                    let value: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                    let result = match ok {
                        true => Ok(value),
                        false => Err(value
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| value.to_string())),
                    };
                    // The page is one of this runtime. The page host knows the calls of each
                    // page, and an answer that no page asked for does nothing there.
                    self.html
                        .answer(self.instance, self.generation, &surface, call, result);
                }
            }
            ToHost::Ask(ask) => {
                self.heard_frames += 1;
                // The worker waits for each answer. One that asks again before the answer has
                // left does not, and its answers would fill the memory of the host.
                if self.replying.swap(true, Ordering::Relaxed) {
                    self.fail("The process of the space was ended: a second request before the answer to the first one was read.");
                    return None;
                }
                let began = Instant::now();
                let (ok, text) = match self.answer_ask(ask) {
                    Ok(text) => (true, text),
                    Err(text) => (false, text),
                };
                // The time of the host for the answer is not the script's, and the worker
                // compiles what it got. The host sets both numbers. The worker says nothing.
                let compile = ASK_BASE + ASK_PER_KIB * (text.len() >> 10) as u32;
                self.extra = (self.extra + began.elapsed() + compile).min(ASK_CAP);
                self.tell(ToWorker::Reply { ok, text });
            }
            ToHost::Entry { ok, reason } => {
                // The lines of a load that failed are not inside a step.
                self.out.append(&mut self.staged);
                if self.entry.is_none() {
                    self.entry = Some(match ok {
                        true => Ok(()),
                        false => Err(self.clean(cut(&reason, CONSOLE_LINE_CAP))),
                    });
                }
            }
            ToHost::Fatal { reason } => self.fail(reason),
            ToHost::Inspected { seq, text } => {
                // Only the answer to the question that is open counts.
                if self.inspect_seq.is_some_and(|(s, _)| s == seq) && text.len() <= MESSAGE_CAP {
                    self.inspect_seq = None;
                    self.inspected =
                        Some(serde_json::from_str(&text).unwrap_or_else(|_| json!({})));
                }
            }
            ToHost::Evaluated { ask, ok, text } => {
                let text = self.clean(cut(&text, EVAL_CAP));
                let bytes = text.len();
                let event = Event::Evaluated {
                    instance: self.instance,
                    ask,
                    ok,
                    text,
                };
                self.stage(event, bytes);
            }
            // Only a worker that compiles has this answer.
            ToHost::Compiled { .. } => {}
            ToHost::Report { text } => {
                if text.len() <= REPORT_CAP
                    && let Ok(mut report) = serde_json::from_str::<WorkerStats>(&text)
                {
                    report.top.truncate(HOT_CAP);
                    for hot in &mut report.top {
                        hot.name = self.clean(cut(&hot.name, 128));
                    }
                    self.worker = report;
                }
            }
        }
        None
    }

    /// One call of a power. The worker names an operation and gives arguments. What the call may
    /// do is in `self.env`, which the worker cannot change.
    fn call(&mut self, id: u64, op: String, text: String) {
        // An id belongs to this runtime and is used once.
        if id <= self.last_call || id >> 32 != self.generation {
            return;
        }
        self.last_call = id;
        let refuse = |me: &Remote, message: String| {
            let text = CallError::fail(message).to_json().to_string();
            me.tell(ToWorker::Answer {
                seq: 0,
                id,
                ok: false,
                text,
            });
        };
        if self.calls.len() >= PENDING_CALLS_CAP {
            return refuse(
                self,
                format!(
                    "{PENDING_CALLS_CAP} calls are waiting for an answer. Wait for one before you start another."
                ),
            );
        }
        if text.len() > runtime::args_cap(&op) || op.len() > 64 {
            return refuse(
                self,
                format!(
                    "The arguments of a call are larger than {} MiB.",
                    runtime::args_cap(&op) >> 20
                ),
            );
        }
        let power = power_of(&op);
        if !power.is_empty() {
            let stats = self.powers.entry(power.into()).or_default();
            stats.calls += 1;
            stats.bytes_in += text.len() as u64;
        }
        self.calls.insert(
            id,
            Call {
                power,
                dialog: op == "ui.dialog",
                began: Instant::now(),
            },
        );
        let args: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if op == "ui.dialog" {
            if let Err(e) = self.env.dialogs.may_open_own() {
                return (self.answers)(id, Err(e));
            }
            let spec = runtime::frame_ok("dialog", &args).and_then(|_| {
                serde_json::from_value::<proto::Dialog>(args).map_err(|e| e.to_string())
            });
            match spec {
                Ok(spec) => {
                    let event = Event::Dialog {
                        instance: self.instance,
                        dialog: id,
                        spec,
                    };
                    self.stage(event, text.len());
                }
                Err(e) => (self.answers)(
                    id,
                    Err(CallError::fail(format!("The dialog is not valid: {e}"))),
                ),
            }
        } else if op == "kubiq.watch" {
            let (output, generation) = (self.output.clone(), self.generation);
            let notice = Arc::new(move || output(generation));
            let result = self.watcher.watch(&self.env, &args, notice);
            let result = result.map_err(|e| powers::explain(&self.env, &op, e));
            (self.answers)(id, result);
        } else if picks::is_pick(&op) {
            self.pick(id, op, args);
        } else if op == "proc.spawn" || op == "shell.spawn" {
            let prepare = match op.as_str() {
                "proc.spawn" => powers::proc_ready,
                _ => crate::shell::ready,
            };
            let answers = self.answers.clone();
            let env = self.env.clone();
            let end = Box::new(move |result: Result<Value, CallError>| {
                answers(id, result.map_err(|e| powers::explain(&env, &op, e)))
            });
            let (env, output) = (self.env.clone(), self.output.clone());
            self.programs.spawn(id, env, args, prepare, output, end);
        } else {
            let env = self.env.clone();
            self.on_thread(id, move || powers::run(&env, &op, &args));
        }
    }

    /// Do `work` off the loop of the instance. Its answer goes to the call `id`.
    fn on_thread(&self, id: u64, work: impl FnOnce() -> Result<Value, CallError> + Send + 'static) {
        let answers = self.answers.clone();
        let spawned = std::thread::Builder::new()
            .name("space-call".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                    .unwrap_or_else(|_| Err(CallError::fail("The call failed inside the host.")));
                answers(id, result);
            });
        if spawned.is_err() {
            (self.answers)(
                id,
                Err(CallError::fail("The host cannot start a worker thread.")),
            );
        }
    }

    /// A call that opens a dialog of Kubiq. It takes its turn here, so the first call is the first one,
    /// and waits on its thread.
    fn pick(&mut self, id: u64, op: String, args: Value) {
        let env = self.env.clone();
        let turn = match picks::claim(&env, &op, &args) {
            Ok(turn) => turn,
            Err(e) => return (self.answers)(id, Err(e)),
        };
        self.on_thread(id, move || {
            let result = picks::run(&env, turn, &op, &args);
            result.map_err(|e| powers::explain(&env, &op, e))
        });
    }

    /// The answer of the user to the dialog `pick`. An answer to another one does nothing.
    pub fn picked(&mut self, pick: u64, reply: Reply) -> bool {
        self.env.dialogs.answer(pick, reply)
    }

    /// The dialog that the window shows for this runtime.
    pub fn open_pick(&self) -> Option<u64> {
        self.env.dialogs.open()
    }

    /// Tell the window about the dialogs that opened, and about the ones that nobody waits for.
    pub fn show_dialogs(&mut self) {
        for show in self.env.dialogs.take() {
            let instance = self.instance;
            self.out.push(match show {
                Show::Open(pick, ask) => Event::Pick {
                    instance,
                    pick,
                    ask,
                },
                Show::Over(pick) => Event::PickOver { instance, pick },
            });
        }
    }

    /// The manifest and the grants let the space open this NSH surface.
    fn nsh_may(&self, surface: &str) -> Result<(), String> {
        if self.book.surfaces.get(surface).map(String::as_str) != Some("nsh") {
            return Err(format!("`{}` is no NSH surface.", cut(surface, 128)));
        }
        if !self.env.manifest.ui.nsh {
            return Err("An NSH surface needs `nsh = true` under `[ui]` in space.toml.".into());
        }
        if !self.env.grants.nsh() {
            return Err(crate::grants::NSH_REFUSED.into());
        }
        Ok(())
    }

    /// What the worker cannot do itself, because it has no file and no origin.
    fn answer_ask(&mut self, ask: Ask) -> Result<String, String> {
        let env = self.env.clone();
        match ask {
            Ask::Resolve { base, spec } => {
                if base.len() > EVENT_NAME_CAP || spec.len() > EVENT_NAME_CAP {
                    return Err("The name of a module is too long.".into());
                }
                loader::resolve(&env.bundle, &env.manifest, env.line, &base, &spec)
            }
            Ask::Load { name } => loader::read(&env.bundle, &env.manifest, &name),
            Ask::NshMay { surface } => self.nsh_may(&surface).map(|()| String::new()),
            Ask::NshOpen {
                surface,
                modules,
                data,
                look,
            } => {
                self.nsh_may(&surface)?;
                let look = crate::nsh::Look::parse(&look)?;
                if data.len() > MESSAGE_CAP {
                    return Err("The `data` of a view is too large.".into());
                }
                let modules: Vec<crate::nsh::Module> =
                    serde_json::from_str(&modules).map_err(|e| e.to_string())?;
                if !crate::nsh::within(&modules) {
                    return Err("The view is too large.".into());
                }
                let size = modules
                    .iter()
                    .map(|m| m.name.len() + m.code.len())
                    .sum::<usize>();
                let event = Event::Nsh {
                    instance: self.instance,
                    surface,
                    modules,
                    data: serde_json::from_str(&data).unwrap_or(Value::Null),
                    look,
                };
                self.stage(event, size + data.len());
                Ok(String::new())
            }
            Ask::HtmlOpen {
                surface,
                page,
                data,
            } => {
                // The host keeps the data for as long as the page is open.
                if data.len() > MESSAGE_CAP {
                    return Err(format!(
                        "The `data` of a page is {} KiB. It holds {} KiB.",
                        data.len() >> 10,
                        MESSAGE_CAP >> 10
                    ));
                }
                if self.book.surfaces.get(&surface).map(String::as_str) != Some("html") {
                    return Err(format!("`{}` is no HTML surface.", cut(&surface, 128)));
                }
                let page = crate::paths::normalize(&page)
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| {
                        format!("`{}` is not a path inside the space.", cut(&page, 256))
                    })?;
                if !env.bundle.is_file(&page) {
                    return Err(format!("The page `{page}` is not in the space."));
                }
                let live = self.book.live.contains(&surface);
                if live && !env.manifest.web.live {
                    return Err(
                        "A live page needs `live = true` under `[web]` in space.toml.".into(),
                    );
                }
                let url = self.html.open(HtmlOpen {
                    instance: self.instance,
                    generation: self.generation,
                    surface: surface.clone(),
                    space: env.manifest.space.id.clone(),
                    line: env.line,
                    page,
                    data: serde_json::from_str(&data).unwrap_or(Value::Null),
                    bundle: env.bundle.clone(),
                    web: env.grants.web(&env.manifest.web),
                    libs: env.manifest.libs.clone(),
                    opened: self.opened,
                })?;
                // `http://127.0.0.1:<port>/<token>/<page>`
                if let Some(token) = url.split('/').nth(3).filter(|t| t.len() == 64) {
                    self.tokens.push(token.to_string());
                }
                let live = live && env.grants.web(&env.manifest.web).live;
                match live {
                    true => self.live.insert(surface.clone()),
                    false => self.live.remove(&surface),
                };
                let event = Event::Html {
                    instance: self.instance,
                    surface,
                    url: url.clone(),
                    live,
                };
                self.stage(event, url.len());
                Ok(url)
            }
        }
    }

    /// Give the worker one message for the dispatch function of the SDK.
    pub fn deliver(&mut self, kind: &str, payload: &Value) {
        if self.fatal.is_some() {
            return;
        }
        let text = match payload.is_null() {
            true => String::new(),
            false => payload.to_string(),
        };
        // What a page says is not here: a page can say it with no person near. The view of a canvas
        // also changes by itself.
        let user = match kind {
            "action" | "command" => true,
            "canvas" => payload["event"]["type"] != "view",
            _ => false,
        };
        let word = |key: &str| cut(payload[key].as_str().unwrap_or_default(), 48);
        let label = match kind {
            "action" => format!("action {} {}", word("surface"), word("name")),
            "input" => format!("input {} {}", word("surface"), word("pointer")),
            "canvas" => {
                let event = cut(payload["event"]["type"].as_str().unwrap_or_default(), 48);
                format!("canvas {} {event}", word("surface"))
            }
            "command" => format!("command {}", word("id")),
            "html" => format!("page {} {}", word("surface"), word("name")),
            "nsh" => format!("view {} {}", word("surface"), word("name")),
            "kubiq" => format!("kubiq {}", word("list")),
            "call" => format!("call {}", word("function")),
            other => other.to_string(),
        };
        let seq = self.ask(user);
        self.tell(ToWorker::Deliver {
            seq,
            user,
            label,
            kind: kind.into(),
            text,
        });
    }

    /// A message of the script for agents. Only what the user allowed and what waits for it counts.
    fn talks(&mut self, event: Event, bytes: usize) {
        let instance = self.instance;
        let (event, notes) = match event {
            Event::Channel { channel, .. } => {
                let (channel, notes) = self.talk.list(channel, &self.env.grants);
                let event = channel.map(|channel| Event::Channel { instance, channel });
                (event, notes)
            }
            Event::Called { ask, .. } if !self.talk.answers(ask) => (None, Vec::new()),
            Event::Emitted {
                event: name, data, ..
            } => match self.talk.sends(&name) {
                Ok(()) => {
                    let event = Event::Emitted {
                        instance,
                        event: name,
                        data,
                    };
                    (Some(event), Vec::new())
                }
                Err(note) => (None, note.into_iter().collect()),
            },
            other => (Some(other), Vec::new()),
        };
        match event {
            Some(event) => self.stage(event, bytes),
            None => self.heard_frames += 1,
        }
        for note in notes {
            self.note(note);
        }
    }

    /// An agent calls a function of the space. `Event::Called` brings the answer. An error is the
    /// answer when the call does not reach the script. It is no action of the user.
    pub fn call_function(
        &mut self,
        ask: u64,
        function: &str,
        args: Value,
        agent: &str,
    ) -> Result<(), String> {
        let env = self.env.clone();
        self.talk.ask(ask, function, &args, &env.grants)?;
        let agent = picks::plain(&cut(agent, 256)).unwrap_or_default();
        let shown = match agent.as_str() {
            "" => "with no name",
            name => name,
        };
        self.system(&format!("Agent {shown} called {function}."));
        self.deliver(
            "call",
            &json!({"ask": ask.to_string(), "function": function, "args": args, "agent": agent}),
        );
        Ok(())
    }

    /// Does the space have something for agents now?
    pub fn talks_to_agents(&self) -> bool {
        !self.talk.is_empty()
    }

    /// The answer to `ui.dialog`. It reaches no other call: the answer of a power is the host's own.
    pub fn answer_dialog(&mut self, dialog: u64, value: Value) -> bool {
        if !self.calls.get(&dialog).is_some_and(|c| c.dialog) {
            return false;
        }
        let yes = !matches!(value, Value::Null | Value::Bool(false));
        self.env.dialogs.answered_own(yes);
        self.answer(dialog, Ok(value))
    }

    /// The answer of a power call or of a dialog. False when this runtime did not ask.
    pub fn answer(&mut self, call: u64, result: Result<Value, CallError>) -> bool {
        let Some(asked) = self.calls.remove(&call) else {
            return false;
        };
        let (ok, text) = match &result {
            Ok(value) => (true, value.to_string()),
            Err(e) => (false, e.to_json().to_string()),
        };
        if !asked.power.is_empty() {
            let stats = self.powers.entry(asked.power.into()).or_default();
            let took = asked.began.elapsed().as_micros() as u64;
            stats.errors += !ok as u64;
            stats.bytes_out += text.len() as u64;
            stats.total_us += took;
            stats.longest_us = stats.longest_us.max(took);
        }
        let seq = self.ask(false);
        self.tell(ToWorker::Answer {
            seq,
            id: call,
            ok,
            text,
        });
        true
    }

    /// Give the script the next output of one of its programs. The answer is the number of bytes,
    /// or `None` when this runtime has no such program.
    ///
    /// The number of the generation is no program. It stands for the lists of Kubiq that changed,
    /// so they wait and join in the same way.
    pub fn output(&mut self, program: u64) -> Option<usize> {
        if program == self.generation {
            let mut bytes = 0;
            for payload in self.watcher.take() {
                bytes += payload.to_string().len();
                self.deliver("kubiq", &payload);
            }
            return Some(bytes);
        }
        if !self.calls.contains_key(&program) {
            return None;
        }
        let Some((payload, bytes)) = self.programs.take(program) else {
            return Some(0);
        };
        self.deliver("output", &payload);
        Some(bytes)
    }

    /// The console's prompt. The answer goes to the console as an `Eval` line, and to `ask`.
    pub fn eval(&mut self, source: &str, ask: Option<u64>) {
        let seq = self.ask(false);
        self.tell(ToWorker::Eval {
            seq,
            ask: ask.unwrap_or(0),
            source: source.into(),
        });
    }

    /// Ask the worker for its part of the inspector. `inspected` gives the whole when it came.
    pub fn inspect(&mut self) {
        let seq = self.ask(false);
        self.inspect_seq = Some((seq, Instant::now()));
        self.tell(ToWorker::Inspect { seq });
    }

    /// Everything about the runtime, for the inspector, once the worker has answered.
    pub fn inspected(&mut self) -> Option<Value> {
        let said = match self.inspected.take() {
            Some(said) => said,
            // A worker that does not answer leaves its part empty. The inspector does not wait.
            None if self
                .inspect_seq
                .is_some_and(|(_, at)| at.elapsed() > INSPECT_WAIT) =>
            {
                self.inspect_seq = None;
                json!({})
            }
            None => return None,
        };
        let state = self.state.lock().unwrap();
        let keys: Vec<&String> = state.values.keys().collect();
        Some(json!({
            // These three are what the worker says.
            "script": said["script"],
            "modules": said["modules"],
            "timers": said["timers"],
            "surfaces": self.book.surfaces,
            "pendingCalls": self.calls.len(),
            "grants": self.env.grants.report(),
            "state": { "keys": keys, "bytes": state.bytes },
            "stats": self.peek_stats(),
            "fatal": self.fatal,
            "worker": { "pid": self.life.pid(), "lock": self.hello },
        }))
    }

    /// Ask the worker for the report about itself. It comes with a later `stats`.
    pub fn report(&mut self, heap: bool) {
        self.tell(ToWorker::Report { heap });
    }

    /// Tell the space that it closes, so `space.onClose` runs. `closed` says when that is done.
    pub fn close(&mut self) {
        if self.close_seq.is_none() && self.fatal.is_none() {
            let seq = self.ask(false);
            self.close_seq = Some(seq);
            self.tell(ToWorker::Close { seq });
        }
    }

    /// Requests that the worker has not answered.
    pub fn owed(&self) -> usize {
        self.owed.len()
    }

    /// True when the worker has run `space.onClose`, or cannot.
    pub fn closed(&self) -> bool {
        self.closed || self.fatal.is_some()
    }

    /// Another runtime of the instance changed the state.
    pub fn state_changed(&mut self, op: StateOp) {
        self.tell(ToWorker::State(op));
    }

    /// Has the entry module finished?
    pub fn entry(&self) -> Entry {
        match (&self.fatal, &self.entry) {
            (Some(reason), _) => Entry::Failed(reason.clone()),
            (None, Some(Ok(()))) => Entry::Ready,
            (None, Some(Err(reason))) => Entry::Failed(reason.clone()),
            (None, None) => Entry::Loading,
        }
    }

    /// The events of the steps that ended since the last call, and the bytes and frames that
    /// came for them and for everything else. The rate of the instance counts the larger numbers.
    pub fn take_out(&mut self) -> (Vec<Event>, usize, usize) {
        let out = std::mem::take(&mut self.out);
        let frames = std::mem::take(&mut self.heard_frames) + out.len();
        (out, std::mem::take(&mut self.heard_bytes), frames)
    }

    pub fn fatal(&self) -> Option<&str> {
        self.fatal.as_deref()
    }

    /// Is this page in a browser in the window?
    pub fn is_live(&self, surface: &str) -> bool {
        self.live.contains(surface)
    }

    pub fn surfaces(&self) -> Vec<String> {
        self.book.surfaces.keys().cloned().collect()
    }

    /// The NSH surfaces.
    pub fn views(&self) -> Vec<String> {
        let nsh = |(id, kind): (&String, &String)| (kind == "nsh").then(|| id.clone());
        self.book.surfaces.iter().filter_map(nsh).collect()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn env(&self) -> &Arc<Env> {
        &self.env
    }

    /// The processor time of the worker, measured from outside.
    pub fn cpu(&self) -> Option<Duration> {
        self.life.cpu()
    }

    /// Stop the worker until `until`, for its share of processor time. False where the system
    /// cannot stop a process.
    pub fn pause(&mut self, until: Instant) -> bool {
        if self.fatal.is_some() || self.paused.is_some() || !self.life.pause(true) {
            return false;
        }
        self.paused = Some((Instant::now(), until));
        true
    }

    /// Let a stopped worker go on when its time has come, or at once with `now`.
    pub fn resume(&mut self, now: bool) {
        let Some((since, until)) = self.paused else {
            return;
        };
        if !now && Instant::now() < until {
            return;
        }
        self.paused = None;
        self.life.pause(false);
        // The time that the worker stood still is not the time of its step: not on the clock of
        // the host, and not on the clock of the worker, which hears how long it was.
        let held = since.elapsed();
        if let Some(step) = &mut self.step {
            step.began += held;
        }
        if let Some(owed) = &mut self.owed_since {
            *owed += held;
        }
        self.tell(ToWorker::Paused {
            us: held.as_micros() as u64,
        });
    }

    /// The flag of a person is for the step that the person started, for the time of a step. A
    /// worker that keeps the step open does not keep the flag.
    fn expire(&mut self) {
        let limit = self.step_limit + self.extra;
        if self.book.by_user
            && !(self.step.as_ref()).is_some_and(|s| s.by_user && s.began.elapsed() <= limit)
        {
            self.book.by_user = false;
        }
    }

    /// Look at the worker without a frame from it: has it started, does its step end, does it
    /// read? This is what ends a worker that hangs in a native call.
    pub fn check(&mut self) {
        if self.fatal.is_some() || self.paused.is_some() {
            return;
        }
        let limit = self.step_limit;
        let wall = limit * WALL_FACTOR + STEP_MARGIN + self.extra;
        self.expire();
        if self.memory_at.elapsed() >= MEMORY_LOOK {
            self.memory_at = Instant::now();
            let most = ((self.env.manifest.limits.memory_mb as u64) << 20)
                + lock::MEMORY_BESIDE
                + MEMORY_MARGIN;
            if self.life.rss().is_some_and(|rss| rss > most) {
                return self.fail(format!(
                    "The process of the space was ended: more than {} MiB of memory used.",
                    most >> 20
                ));
            }
        }
        if self.hello.is_none() && self.started.elapsed() > START_TIMEOUT {
            return self.fail(format!(
                "The process of the space did not start in {} s.",
                START_TIMEOUT.as_secs()
            ));
        }
        if self.unread.load(Ordering::Relaxed) > UNREAD_CAP {
            return self.fail(
                "The process of the space was ended: the messages of the host were not read.",
            );
        }
        let late = match &self.step {
            Some(step) => {
                let worked = match (step.cpu, self.life.cpu()) {
                    (Some(then), Some(now)) => now.saturating_sub(then),
                    _ => Duration::ZERO,
                };
                worked > limit + STEP_MARGIN + self.extra || step.began.elapsed() > wall
            }
            None => false,
        };
        // A request has no answer. This clock started in the host, and only the end of a step
        // starts it again: a worker that says nothing, or says other things, does not move it.
        let silent = self.hello.is_some() && self.owed_since.is_some_and(|t| t.elapsed() > wall);
        let late = late || silent;
        if late {
            let ms = limit.as_millis();
            self.fail(match self.step.is_some() {
                true => format!("A step did not end. The limit of a step is {ms} ms, and the host ended the process of the space {} ms after it.", STEP_MARGIN.as_millis()),
                false => "The process of the space was ended: no answer from it.".into(),
            });
        }
    }

    /// When `check` has to run next, when it has something to wait for.
    pub fn next_check(&self) -> Option<Instant> {
        if self.fatal.is_some() {
            return None;
        }
        if let Some((_, until)) = self.paused {
            return Some(until);
        }
        let waits = self.step.is_some() || !self.owed.is_empty() || self.hello.is_none();
        match waits {
            true => Some(Instant::now() + LOOK),
            // A worker can use memory without a step. Only a process has a number for it.
            false => (self.life.pid().is_some()).then(|| self.memory_at + MEMORY_LOOK),
        }
    }

    fn peek_stats(&self) -> Stats {
        Stats {
            memory: self.memory,
            memory_limit: (self.env.manifest.limits.memory_mb as u64) << 20,
            timers: self.timers,
            pending: self.calls.len() as u32,
            surfaces: self.book.surfaces.len() as u32,
            events: self.events,
            messages: self.messages,
            longest_us: self.longest.as_micros() as u64,
            host: HostStats {
                pid: self.life.pid(),
                step_ms: (self.step.as_ref()).map(|s| s.began.elapsed().as_millis() as u64),
                rss: self.life.rss(),
                powers: self.powers.clone(),
                programs: self.programs.list(),
                ..HostStats::default()
            },
            worker: self.worker.clone(),
            html: None,
        }
    }

    /// The numbers for `Event::Stats`. Reading them resets the longest step and starts a new
    /// span for the share of the processor.
    pub fn stats(&mut self) -> Stats {
        let mut stats = self.peek_stats();
        self.longest = Duration::ZERO;
        if let Some(cpu) = self.life.cpu() {
            let now = Instant::now();
            stats.host.cpu_ms = Some(cpu.as_millis() as u64);
            if let Some((then, before)) = self.cpu_seen {
                let span = now.duration_since(then).as_secs_f32().max(1e-3);
                let used = cpu.saturating_sub(before).as_secs_f32();
                stats.host.cpu_percent = Some(100. * used / span);
            }
            self.cpu_seen = Some((now, cpu));
        }
        stats
    }
}

/// Read one frame and its size on the pipe. The size is checked before the frame is read, and the
/// frame is parsed here, off the loop of the instance.
fn read_frame(reader: &mut Box<dyn Read + Send>) -> (usize, Result<ToHost, Lost>) {
    match wire::read(reader, wire::FRAME_CAP) {
        Ok(body) => {
            let frame = ToHost::decode(&body)
                .map_err(|_| Lost::Broke("a frame that is not readable".into()));
            (body.len() + 4, frame)
        }
        Err(ReadError::TooLarge(n)) => {
            let what = match n {
                0 => "an empty frame".to_string(),
                n => format!(
                    "a frame of {} KiB, and the limit is {} KiB",
                    n >> 10,
                    wire::FRAME_CAP >> 10
                ),
            };
            (4, Err(Lost::Broke(what)))
        }
        Err(ReadError::Closed | ReadError::Io(_)) => (0, Err(Lost::Closed)),
    }
}
