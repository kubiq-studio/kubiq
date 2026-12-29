//! One QuickJS runtime for one loaded space, and the steps that drive it.
//!
//! A `Vm` lives in the worker of its instance: a process of its own, or a thread in the in-process
//! mode. It holds no power. What a script sends, and each call of a power, goes to the host as a
//! frame through its [`Port`], and the host checks it again. Each entry into JavaScript is a
//! **step** with a deadline. The interrupt handler stops a step that passes it, and the drain of
//! promise jobs checks it too.

pub mod compile;
pub mod lint;
pub mod loader;
pub mod transpile;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::promise::PromiseState;
use rquickjs::{
    Context, Ctx, Exception, Function, Module, Object, Persistent, Promise, Runtime, Value as Js,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::canvas;
use crate::channel;
use crate::limits;
use crate::nsh::Told;
use crate::powers::{self, CallError};
use crate::proto::{Event, HeapStats, Hot, InstanceId, Level, WorkerStats};
use crate::wire::{Ask, StateOp, ToHost};
use loader::Sdk;
use transpile::Map;

// The caps of the safe mode. A space meets each one as a clear message, never as a hang.
pub const STACK_BYTES: usize = 1 << 20;
pub const THREAD_STACK_BYTES: usize = 16 << 20;
pub const STATE_CAP: usize = 1 << 20;
pub const MESSAGE_CAP: usize = 4 << 20;
pub const CONSOLE_LINE_CAP: usize = 8 << 10;
pub const CONSOLE_LINES_PER_STEP: usize = 200;
pub const STEP_MESSAGES_CAP: usize = 2_000;
pub const STEP_BYTES_CAP: usize = 32 << 20;
pub const SURFACES_CAP: usize = 64;
pub const TIMERS_CAP: usize = 1_000;
pub const PENDING_CALLS_CAP: usize = 64;
pub const TIMERS_PER_TURN: usize = 100;
/// Timers set or cleared in one step. Each one waits in the host until the step ends, outside the
/// memory limit of the script, so a step that passes this stops the instance.
pub const TIMER_OPS_PER_STEP: usize = 20_000;
/// The arguments of one power call, as JSON: the largest file `fs.write` takes, and its envelope.
pub const CALL_ARGS_CAP: usize = (powers::FILE_CAP as usize) + (64 << 10);
/// The same for `fs.writeBytes`, whose file is base64.
pub const BYTES_ARGS_CAP: usize = (powers::FILE_CAP as usize).div_ceil(3) * 4 + (64 << 10);

pub fn args_cap(op: &str) -> usize {
    match op {
        "fs.writeBytes" => BYTES_ARGS_CAP,
        _ => CALL_ARGS_CAP,
    }
}
/// The frames of one stack that reach the console, and the length of one frame.
pub const STACK_FRAMES: usize = 50;
pub const STACK_LINE_CAP: usize = 512;
/// The answer to one `Request::Eval`. The SDK cuts a value at 16 000 characters.
pub const EVAL_CAP: usize = 64 << 10;
pub const EVENT_NAME_CAP: usize = 1 << 10;
pub const SURFACE_ID_CHARS: usize = 128;
/// The frame of a space is a few words: panel titles, status items, commands, a dialog. One text
/// of it holds this many bytes, and one message this many values.
pub const FRAME_TEXT_CAP: usize = 4 << 10;
pub const FRAME_VALUES_CAP: usize = 4_000;
/// One text for the clipboard.
pub const CLIPBOARD_CAP: usize = 1 << 20;
pub const TOAST_CHARS: usize = 2_000;
/// A step may take this many times `step_ms` on the clock of the wall. A machine that is busy with
/// other work gives the thread less time, and that is not the fault of the script.
const WALL_FACTOR: u32 = 5;

/// The time that this thread has run on a processor. Where the system does not say, it is the time
/// of the wall.
fn busy() -> Duration {
    #[cfg(unix)]
    {
        let mut at = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `at` is a valid place for the answer, and the call keeps no pointer to it.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut at) } == 0 {
            return Duration::new(at.tv_sec as u64, at.tv_nsec as u32);
        }
    }
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// The time that the host held this process back, in microseconds, since the start. The host
/// measures it and says it. A step does not pay for it on the clock of the wall.
static PAUSED_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The host held the process back for `us` more microseconds. One pause is short, so a larger
/// number is not from the host that this code knows.
pub fn paused(us: u64) {
    PAUSED_US.fetch_add(us.min(2_000_000), std::sync::atomic::Ordering::Relaxed);
}

/// The end of a step: `step_ms` of work, or [`WALL_FACTOR`] times that on the wall.
#[derive(Clone, Copy)]
struct Deadline {
    busy: Duration,
    wall: Instant,
    paused: u64,
}

impl Deadline {
    /// To be made on the thread of the instance, because the work is counted for that thread.
    fn after(step: Duration) -> Deadline {
        Deadline {
            busy: busy() + step,
            wall: Instant::now() + step * WALL_FACTOR,
            paused: PAUSED_US.load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    fn passed(self) -> bool {
        if busy() >= self.busy {
            return true;
        }
        let now = Instant::now();
        now >= self.wall && {
            let held = PAUSED_US.load(std::sync::atomic::Ordering::Relaxed) - self.paused;
            now >= self.wall + Duration::from_micros(held)
        }
    }
}

/// This many steps in a row that hit the deadline stop the instance.
pub const STRIKES: u32 = 3;

/// The `state` of an instance. It outlives a reload, so it lives outside the runtime.
#[derive(Default, Debug)]
pub struct StateStore {
    /// Key to the JSON text of its value.
    pub values: BTreeMap<String, String>,
    pub bytes: usize,
    pub dirty: bool,
}

impl StateStore {
    pub fn from_json(text: &str) -> StateStore {
        let mut store = StateStore::default();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) {
            for (k, v) in map {
                let v = v.to_string();
                store.bytes += k.len() + v.len();
                store.values.insert(k, v);
            }
        }
        store
    }

    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(self.bytes + 2);
        out.push('{');
        for (i, (k, v)) in self.values.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&Value::String(k.clone()).to_string());
            out.push(':');
            out.push_str(v);
        }
        out.push('}');
        out
    }

    pub fn set(&mut self, key: String, json: String) -> Result<(), String> {
        if serde_json::from_str::<serde::de::IgnoredAny>(&json).is_err() {
            return Err("state: the value is not JSON.".into());
        }
        let old = self
            .values
            .get(&key)
            .map(|v| key.len() + v.len())
            .unwrap_or(0);
        let next = self.bytes - old + key.len() + json.len();
        if next > STATE_CAP {
            return Err(format!(
                "state: `{key}` does not fit. The state of an instance holds {} KiB, and this write makes it {} KiB.",
                STATE_CAP >> 10,
                next >> 10
            ));
        }
        self.bytes = next;
        self.values.insert(key, json);
        self.dirty = true;
        Ok(())
    }

    pub fn delete(&mut self, key: &str) {
        if let Some(v) = self.values.remove(key) {
            self.bytes -= key.len() + v.len();
            self.dirty = true;
        }
    }

    pub fn clear(&mut self) {
        self.values.clear();
        self.bytes = 0;
        self.dirty = true;
    }

    /// One operation, with the checks of `set`. Both ends of the pipe keep the state by this.
    pub fn apply(&mut self, op: StateOp) -> Result<(), String> {
        match op {
            StateOp::Set(key, json) => self.set(key, json)?,
            StateOp::Delete(key) => self.delete(&key),
            StateOp::Clear => self.clear(),
        }
        Ok(())
    }
}

pub enum Entry {
    Loading,
    Ready,
    Failed(String),
}

/// What the host tells a new runtime, as JSON in the first frame.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Boot {
    /// Counts loads of the instance. It keeps call ids of two runtimes apart.
    pub generation: u64,
    pub memory_mb: u64,
    pub step_ms: u64,
    /// The entry module, as the manifest names it.
    pub entry: String,
    /// The JSON that `__host.info()` gives the SDK.
    pub info: String,
    /// The `state` of the instance: key to the JSON text of its value.
    pub state: BTreeMap<String, String>,
    /// The worker is a process of its own and locks itself down.
    pub lock: bool,
    /// The version of the frames that the host speaks.
    #[serde(default)]
    pub wire: u64,
    /// The worker compiles files and runs none ([`compile`]).
    pub compile: bool,
}

/// The number of a console level on the pipe.
pub fn level_code(level: Level) -> u8 {
    match level {
        Level::Debug => 0,
        Level::Info => 1,
        Level::Warn => 2,
        Level::Error => 3,
        Level::System => 4,
        Level::Eval => 5,
    }
}

pub fn level_of(code: u8) -> Level {
    match code {
        0 => Level::Debug,
        2 => Level::Warn,
        3 => Level::Error,
        4 => Level::System,
        5 => Level::Eval,
        _ => Level::Info,
    }
}

/// The worker's end of the pipe. The frames of a step wait here and leave in one write.
pub struct Port {
    out: RefCell<Vec<u8>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    replies: flume::Receiver<(bool, String)>,
    /// The host has closed the pipe, or has asked this runtime to stop.
    gone: Arc<AtomicBool>,
}

/// Frames that wait leave when they pass this size, so a large step does not hold them all.
const PORT_FLUSH: usize = 256 << 10;

impl Port {
    pub fn new(
        writer: Arc<Mutex<Box<dyn Write + Send>>>,
        replies: flume::Receiver<(bool, String)>,
        gone: Arc<AtomicBool>,
    ) -> Port {
        Port {
            out: RefCell::default(),
            writer,
            replies,
            gone,
        }
    }

    pub fn post(&self, frame: &ToHost) {
        let mut out = self.out.borrow_mut();
        frame.encode_into(&mut out);
        if out.len() > PORT_FLUSH {
            drop(out);
            self.flush();
        }
    }

    pub fn flush(&self) {
        let bytes = std::mem::take(&mut *self.out.borrow_mut());
        if bytes.is_empty() {
            return;
        }
        let mut writer = self.writer.lock().unwrap();
        if crate::wire::write(&mut *writer, &bytes).is_err() {
            self.gone.store(true, Ordering::Relaxed);
        }
    }

    /// A second way to the same pipe, for the loop that holds the runtime.
    pub fn writer(&self) -> Arc<Mutex<Box<dyn Write + Send>>> {
        self.writer.clone()
    }

    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::Relaxed)
    }

    /// Ask the host and wait for its answer. Only the host can end this wait.
    pub fn ask(&self, ask: Ask) -> Result<String, String> {
        self.post(&ToHost::Ask(ask));
        self.flush();
        loop {
            match self.replies.recv_timeout(Duration::from_millis(100)) {
                Ok((true, text)) => return Ok(text),
                Ok((false, text)) => return Err(text),
                Err(flume::RecvTimeoutError::Timeout) if !self.gone() => {}
                Err(_) => return Err("The host is gone.".into()),
            }
        }
    }
}

struct Shared {
    port: Port,
    sdk: Sdk,
    entry: String,
    state: RefCell<StateStore>,
    /// The step that runs is the answer to a press, a key or a command of a person.
    book: RefCell<Book>,
    info: String,
    started: Instant,

    deadline: Cell<Deadline>,
    interrupted: Cell<bool>,
    /// Messages and bytes that the step has sent.
    out_count: Cell<usize>,
    out_bytes: Cell<usize>,
    /// Time of the current step that went into the load and the compile of modules. It is not the
    /// script's.
    host_time: Cell<Duration>,
    flooded: Cell<bool>,
    timer_flood: Cell<bool>,
    lines: Cell<usize>,
    timer_ops: RefCell<Vec<(u32, Option<f64>)>>,
    next_call: Cell<u64>,
    open_calls: RefCell<HashSet<u64>>,
    /// Calls that this end refused. Each one gets its answer in a step of its own.
    refused: RefCell<VecDeque<(u64, CallError)>>,
    maps: RefCell<HashMap<String, Map>>,
    modules: RefCell<Vec<String>>,
    entry_name: RefCell<String>,
    dispatch: RefCell<Option<Persistent<Function<'static>>>>,
    evaluate: RefCell<Option<Persistent<Function<'static>>>>,
    rejections: RefCell<Vec<(Persistent<Js<'static>>, Persistent<Js<'static>>)>>,
}

/// The start of `text`, `cap` bytes at most, with a mark when something was cut.
pub fn cut(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_string();
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{} … [cut]", &text[..end])
}

impl Shared {
    /// Keep one timer operation until the step ends. A step that sends too many is a flood.
    fn timer_op(&self, id: u32, delay: Option<f64>) {
        let mut ops = self.timer_ops.borrow_mut();
        if ops.len() >= TIMER_OPS_PER_STEP {
            self.timer_flood.set(true);
            return;
        }
        ops.push((id, delay));
    }

    /// Count one message for the interface. The answer is the reason when the step has sent too
    /// much.
    fn push(&self, bytes: usize) -> Result<(), String> {
        let total = self.out_bytes.get() + bytes;
        if self.out_count.get() >= STEP_MESSAGES_CAP || total > STEP_BYTES_CAP {
            self.flooded.set(true);
            return Err("Too many messages in one step.".into());
        }
        self.out_bytes.set(total);
        self.out_count.set(self.out_count.get() + 1);
        Ok(())
    }

    /// Map a raw QuickJS stack to the author's files. The answer is the origin and the frames.
    fn map_stack(&self, raw: &str) -> (Option<String>, Option<String>) {
        let maps = self.maps.borrow();
        let mut origin = None;
        let mut frames = Vec::new();
        // The script writes `stack` itself, so its length is the script's choice. A real frame is
        // short, and the console shows the first frames only.
        for line in raw.lines().take(4 * STACK_FRAMES) {
            let line = line.trim();
            if line.len() > STACK_LINE_CAP || frames.len() >= STACK_FRAMES {
                continue;
            }
            let Some(rest) = line.strip_prefix("at ") else {
                continue;
            };
            let (name, place) = match rest.rsplit_once(" (") {
                Some((n, p)) => (Some(n), p.trim_end_matches(')')),
                None => (None, rest),
            };
            let mut parts = place.rsplitn(3, ':');
            let (col, row, file) = (parts.next(), parts.next(), parts.next());
            let (Some(file), Some(row), Some(col)) = (
                file,
                row.and_then(|r| r.parse::<u32>().ok()),
                col.and_then(|c| c.parse::<u32>().ok()),
            ) else {
                continue;
            };
            if file.starts_with(loader::INTERNAL) || name == Some(loader::EVAL_HOOK) {
                continue;
            }
            let (row, col) = maps
                .get(file)
                .map(|m| m.lookup(row, col))
                .unwrap_or((row, col));
            let place = format!("{file}:{row}:{col}");
            if origin.is_none() && file != "<eval>" && file != "eval_script" {
                origin = Some(place.clone());
            }
            frames.push(match name {
                Some(n) if !n.is_empty() && n != "<anonymous>" => format!("    at {n} ({place})"),
                _ => format!("    at {place}"),
            });
        }
        (
            origin,
            if frames.is_empty() {
                None
            } else {
                Some(frames.join("\n"))
            },
        )
    }

    fn line(&self, level: Level, text: &str, raw_stack: &str) {
        let n = self.lines.get() + 1;
        self.lines.set(n);
        if n > CONSOLE_LINES_PER_STEP {
            return;
        }
        // `@` marks a stack that only says where the console call is.
        let (origin, stack) = match raw_stack.strip_prefix('@') {
            Some(site) => (self.map_stack(site).0, None),
            None => self.map_stack(raw_stack),
        };
        self.port.post(&ToHost::Console {
            level: level_code(level),
            text: cut(text, CONSOLE_LINE_CAP),
            origin,
            stack,
        });
    }

    fn system(&self, text: &str) {
        self.port.post(&ToHost::Console {
            level: level_code(Level::System),
            text: text.into(),
            origin: None,
            stack: None,
        });
    }

    /// What a thrown value says: `Name: message` and its stack.
    fn describe(&self, value: &Js<'_>) -> (String, String) {
        if let Some(obj) = value.as_object() {
            let get = |k: &str| {
                obj.get::<_, Js>(k)
                    .ok()
                    .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
            };
            let name = cut(&get("name").unwrap_or_else(|| "Error".into()), 256);
            let stack = get("stack").unwrap_or_default();
            if let Some(message) = get("message") {
                // The text becomes a console line and the reason of a stop. Both have a limit.
                let message = cut(&message, CONSOLE_LINE_CAP);
                return (
                    if message.is_empty() {
                        name
                    } else {
                        format!("{name}: {message}")
                    },
                    stack,
                );
            }
        }
        let text = value
            .as_string()
            .and_then(|s| s.to_string().ok())
            .or_else(|| {
                value
                    .ctx()
                    .json_stringify(value.clone())
                    .ok()
                    .flatten()
                    .and_then(|s| s.to_string().ok())
            })
            .unwrap_or_else(|| "a value that has no text form".into());
        (cut(&text, CONSOLE_LINE_CAP), String::new())
    }

    /// Put an error that reached Rust on the console.
    fn report(&self, ctx: &Ctx<'_>, error: rquickjs::Error, prefix: &str) -> String {
        let (text, stack) = match error {
            rquickjs::Error::Exception => self.describe(&ctx.catch()),
            other => (other.to_string(), String::new()),
        };
        if self.interrupted.get() {
            // The deadline message is written once, by the step.
            return text;
        }
        self.line(
            Level::Error,
            &format!("{prefix}{text}"),
            if stack.is_empty() { "\n" } else { &stack },
        );
        text
    }
}

/// Check a message for the frame of the space: the layout, the status line, the commands, a
/// dialog. The interface draws each text of it as one line, so a text has a small limit.
pub fn frame_ok(kind: &str, value: &Value) -> Result<(), String> {
    fn walk(value: &Value, left: &mut usize) -> Result<(), String> {
        *left = left
            .checked_sub(1)
            .ok_or_else(|| format!("holds more than {FRAME_VALUES_CAP} values."))?;
        let text = |t: &str| match t.len() > FRAME_TEXT_CAP {
            true => Err(format!(
                "holds a text of {} KiB. A text of it holds {} KiB.",
                t.len() >> 10,
                FRAME_TEXT_CAP >> 10
            )),
            false => Ok(()),
        };
        match value {
            Value::String(t) => text(t),
            Value::Array(list) => list.iter().try_for_each(|v| walk(v, left)),
            Value::Object(map) => map.iter().try_for_each(|(k, v)| {
                text(k)?;
                walk(v, left)
            }),
            _ => Ok(()),
        }
    }
    walk(value, &mut FRAME_VALUES_CAP.clone()).map_err(|why| format!("The `{kind}` message {why}"))
}

/// The surfaces of one runtime, and who started the step that runs. Each end of the pipe keeps one.
#[derive(Default)]
pub struct Book {
    /// Surface id to its kind.
    pub surfaces: BTreeMap<String, String>,
    /// The pages that ask for a browser in the window.
    pub live: BTreeSet<String>,
    /// The step that runs is the answer to a press, a key or a command of a person.
    pub by_user: bool,
    /// That step opened a web page.
    pub linked: bool,
}

impl Book {
    /// A step begins or ends. `by_user` is for one that answers a person.
    pub fn step(&mut self, by_user: bool) {
        (self.by_user, self.linked) = (by_user, false);
    }
}

/// What one message of a script is, after its checks.
pub struct Sent {
    /// For the interface. `open` has none.
    pub event: Option<Event>,
    /// The message closed a surface that was a page.
    pub closed_page: Option<String>,
    /// What the checks changed in the message, for the console. The host is the one that says it.
    pub note: Option<String>,
}

/// Check one message of a script and turn it into an event. The worker runs this to give the
/// script its error at once. The host runs it again on what came through the pipe, and only the
/// answer of the host counts.
pub fn send(book: &mut Book, instance: InstanceId, kind: &str, text: &str) -> Result<Sent, String> {
    if text.len() > MESSAGE_CAP {
        return Err(format!(
            "The message is {} KiB. One message holds {} KiB.",
            text.len() >> 10,
            MESSAGE_CAP >> 10
        ));
    }
    let bad = |e: serde_json::Error| format!("The `{kind}` message is not valid: {e}");
    let mut value: Value = serde_json::from_str(text).map_err(bad)?;
    if matches!(kind, "layout" | "status" | "commands") {
        frame_ok(kind, &value)?;
    }
    let surface = value
        .get("surface")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    // Every message that names a surface keeps to the length of an id, because the interface
    // keeps what it draws by that id.
    if surface.chars().count() > SURFACE_ID_CHARS {
        return Err(format!(
            "A surface id is a string of 1 to {SURFACE_ID_CHARS} characters."
        ));
    }
    let mut closed_page = None;
    let mut note = None;
    let event = match kind {
        "open" => {
            let kind = value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if surface.is_empty() {
                return Err(format!(
                    "A surface id is a string of 1 to {SURFACE_ID_CHARS} characters."
                ));
            }
            if kind.len() > 16 {
                return Err("The kind of a surface is `a2ui`, `canvas`, `html` or `nsh`.".into());
            }
            match value["live"] == true && kind == "html" {
                true => book.live.insert(surface.clone()),
                false => book.live.remove(&surface),
            };
            let surfaces = &mut book.surfaces;
            if surfaces.len() >= SURFACES_CAP && !surfaces.contains_key(&surface) {
                return Err(format!(
                    "An instance holds {SURFACES_CAP} surfaces. Close one before you open `{surface}`."
                ));
            }
            surfaces.insert(surface, kind);
            return Ok(Sent {
                event: None,
                closed_page: None,
                note: None,
            });
        }
        "close" => {
            if book.surfaces.remove(&surface).as_deref() == Some("html") {
                closed_page = Some(surface.clone());
            }
            Event::SurfaceClosed { instance, surface }
        }
        "a2ui" => {
            let envelope = value["envelope"].take();
            limits::message_ok(&envelope)?;
            Event::A2ui {
                instance,
                surface,
                envelope,
            }
        }
        "canvas" => {
            let mut ops: Vec<canvas::Op> = serde_json::from_value(value["ops"].take())
                .map_err(|e| format!("A canvas operation of `{surface}` is not valid: {e}"))?;
            note = limits::tidy(&mut ops).map(|what| format!("Canvas `{surface}`: {what}"));
            Event::Canvas {
                instance,
                surface,
                ops,
            }
        }
        "nsh" => {
            if book.surfaces.get(&surface).map(String::as_str) != Some("nsh") {
                return Err(format!("`{surface}` is no NSH surface."));
            }
            let told = serde_json::from_value(value["told"].take()).map_err(bad)?;
            if let Told::Emit { name, .. } = &told
                && name.len() > EVENT_NAME_CAP
            {
                return Err(format!(
                    "The name of an event is longer than {EVENT_NAME_CAP} bytes."
                ));
            }
            Event::NshTold {
                instance,
                surface,
                told,
            }
        }
        "layout" => {
            let layout = serde_json::from_value(value).map_err(bad)?;
            limits::layout_ok(&layout)?;
            Event::Layout { instance, layout }
        }
        "toast" => {
            let tone = serde_json::from_value(value["tone"].take()).unwrap_or_default();
            let text = value["text"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(TOAST_CHARS)
                .collect();
            let id = value["id"].as_str().map(str::to_string);
            if id.as_ref().is_some_and(|id| id.len() > EVENT_NAME_CAP) {
                return Err(format!(
                    "The id of a toast is longer than {EVENT_NAME_CAP} bytes."
                ));
            }
            Event::Toast {
                instance,
                tone,
                text,
                id,
            }
        }
        "clipboard" => {
            if !book.by_user {
                return Err("ui.clipboard.write works only in the handler of an action of the user: a click, a key or a command. Call it before the first `await` that waits for something else.".into());
            }
            let text = value.as_str().unwrap_or_default().to_string();
            if text.len() > CLIPBOARD_CAP {
                return Err(format!(
                    "The text for the clipboard is {} KiB. It holds {} KiB.",
                    text.len() >> 10,
                    CLIPBOARD_CAP >> 10
                ));
            }
            Event::Clipboard { instance, text }
        }
        "openFile" => {
            if !book.by_user {
                return Err("editor.open works only in the handler of an action of the user: a click, a key or a command. Call it before the first `await` that waits for something else.".into());
            }
            let path = value["path"].as_str().and_then(crate::editor::clean);
            let path = path.ok_or("editor.open takes the path of a file in the project.")?;
            let line = value["line"].as_u64().and_then(|n| u32::try_from(n).ok());
            Event::OpenFile {
                instance,
                path,
                line: line.filter(|n| *n > 0),
            }
        }
        "openLink" => {
            if !book.by_user {
                return Err("links.open works only in the handler of an action of the user: a click, a key or a command. Call it before the first `await` that waits for something else.".into());
            }
            let url = value["url"].as_str().and_then(crate::links::clean);
            let url = url.ok_or("links.open takes a full http or https address, with no user name and with each special character encoded (`encodeURI`).")?;
            if std::mem::replace(&mut book.linked, true) {
                return Err("links.open opens one page for each action of the user.".into());
            }
            Event::OpenLink {
                instance,
                url: url.into(),
            }
        }
        "status" => Event::Status {
            instance,
            items: serde_json::from_value(value).map_err(bad)?,
        },
        "commands" => Event::Commands {
            instance,
            commands: serde_json::from_value(value).map_err(bad)?,
        },
        "channel" => Event::Channel {
            instance,
            channel: channel::listed(value)?,
        },
        "emit" => channel::emitted(instance, value)?,
        "called" => channel::called(instance, value)?,
        other => return Err(format!("Unknown message `{}`.", cut(other, 64))),
    };
    Ok(Sent {
        event: Some(event),
        closed_page,
        note,
    })
}

fn uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    // `RandomState` is seeded by the system for each value, which is all the entropy this needs.
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(Instant::now().elapsed().as_nanos() as u64);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h = crate::grants::hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Bytes as the text that a call carries. `None` for a value that is not an array of bytes, or that
/// is larger than a call.
fn to_base64(bytes: rquickjs::TypedArray<'_, u8>) -> Option<String> {
    use base64::Engine;
    // SAFETY: no script runs while this borrows the bytes, so nothing changes or detaches them.
    let bytes = unsafe { bytes.as_bytes() }?;
    (bytes.len() as u64 <= powers::FILE_CAP).then(|| base64::prelude::BASE64_STANDARD.encode(bytes))
}

fn from_base64<'js>(
    ctx: Ctx<'js>,
    text: String,
) -> rquickjs::Result<rquickjs::TypedArray<'js, u8>> {
    use base64::Engine;
    let bytes = base64::prelude::BASE64_STANDARD.decode(text);
    rquickjs::TypedArray::new(ctx, bytes.unwrap_or_default())
}

/// Build the `__host` object. The SDK takes it and deletes the global before any space code runs.
///
/// No native here has a power. Each one checks what it can, so the script gets its error at once,
/// and posts a frame. The host checks the frame again.
fn natives<'js>(ctx: &Ctx<'js>, shared: &Rc<Shared>) -> rquickjs::Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;

    let s = shared.clone();
    host.set(
        "send",
        Function::new(ctx.clone(), move |kind: String, text: String| -> String {
            let sent = match send(&mut s.book.borrow_mut(), 0, &kind, &text) {
                Ok(sent) => sent,
                Err(e) => return e,
            };
            if sent.event.is_some()
                && let Err(e) = s.push(text.len())
            {
                return e;
            }
            s.port.post(&ToHost::Send { kind, text });
            String::new()
        })?,
    )?;

    let s = shared.clone();
    host.set(
        "console",
        Function::new(
            ctx.clone(),
            move |level: String, text: String, stack: String| {
                let level = match level.as_str() {
                    "debug" => Level::Debug,
                    "warn" => Level::Warn,
                    "error" => Level::Error,
                    "eval" => Level::Eval,
                    _ => Level::Info,
                };
                s.line(level, &text, &stack);
            },
        )?,
    )?;

    let s = shared.clone();
    host.set(
        "call",
        Function::new(ctx.clone(), move |op: String, text: String| -> f64 {
            let id = s.next_call.get();
            s.next_call.set(id + 1);
            let over = s.open_calls.borrow().len() >= PENDING_CALLS_CAP;
            s.open_calls.borrow_mut().insert(id);
            if text.len() > args_cap(&op) {
                let e = CallError::fail(format!(
                    "The arguments of `{op}` are larger than {} MiB.",
                    args_cap(&op) >> 20
                ));
                s.refused.borrow_mut().push_back((id, e));
            } else if over {
                let e = CallError::fail(format!("{PENDING_CALLS_CAP} calls are waiting for an answer. Wait for one before you start another."));
                s.refused.borrow_mut().push_back((id, e));
            } else {
                s.port.post(&ToHost::Call { id, op, text });
            }
            id as f64
        })?,
    )?;

    let s = shared.clone();
    host.set(
        "kill",
        Function::new(ctx.clone(), move |id: f64| {
            s.port.post(&ToHost::Kill { id: id as u64 })
        })?,
    )?;

    let s = shared.clone();
    host.set(
        "evaluated",
        Function::new(ctx.clone(), move |ask: f64, ok: bool, text: String| {
            let ask = ask as u64;
            s.port.post(&ToHost::Evaluated { ask, ok, text })
        })?,
    )?;

    let s = shared.clone();
    host.set(
        "timer",
        Function::new(ctx.clone(), move |id: f64, ms: f64| {
            s.timer_op(
                id as u32,
                Some(if ms.is_finite() { ms.max(0.) } else { 0. }),
            );
        })?,
    )?;
    let s = shared.clone();
    host.set(
        "clearTimer",
        Function::new(ctx.clone(), move |id: f64| {
            s.timer_op(id as u32, None);
        })?,
    )?;

    // The state is a copy of what the host keeps. A read needs no way through the pipe.
    let s = shared.clone();
    host.set(
        "stateGet",
        Function::new(ctx.clone(), move |key: String| -> Option<String> {
            s.state.borrow().values.get(&key).cloned()
        })?,
    )?;
    let s = shared.clone();
    host.set(
        "stateSet",
        Function::new(ctx.clone(), move |key: String, text: String| -> String {
            match s.state.borrow_mut().set(key.clone(), text.clone()) {
                Ok(()) => {
                    s.port.post(&ToHost::State(StateOp::Set(key, text)));
                    String::new()
                }
                Err(e) => e,
            }
        })?,
    )?;
    let s = shared.clone();
    host.set(
        "stateDelete",
        Function::new(ctx.clone(), move |key: String| {
            s.state.borrow_mut().delete(&key);
            s.port.post(&ToHost::State(StateOp::Delete(key)));
        })?,
    )?;
    let s = shared.clone();
    host.set(
        "stateKeys",
        Function::new(ctx.clone(), move || -> String {
            json!(s.state.borrow().values.keys().collect::<Vec<_>>()).to_string()
        })?,
    )?;
    let s = shared.clone();
    host.set(
        "stateClear",
        Function::new(ctx.clone(), move || {
            s.state.borrow_mut().clear();
            s.port.post(&ToHost::State(StateOp::Clear));
        })?,
    )?;

    let s = shared.clone();
    host.set(
        "htmlOpen",
        Function::new(
            ctx.clone(),
            move |surface: String, page: String, data: String| -> String {
                if data.len() > MESSAGE_CAP {
                    let error = format!(
                        "The `data` of a page is {} KiB. It holds {} KiB.",
                        data.len() >> 10,
                        MESSAGE_CAP >> 10
                    );
                    return json!({ "error": error }).to_string();
                }
                // The host has the files and the origin. The time of the wait is not the script's.
                let began = Instant::now();
                let answer = s.port.ask(Ask::HtmlOpen {
                    surface,
                    page,
                    data,
                });
                s.host_time.set(s.host_time.get() + began.elapsed());
                match answer.and_then(|url| s.push(url.len()).map(|_| url)) {
                    Ok(url) => json!({ "url": url }).to_string(),
                    Err(error) => json!({ "error": error }).to_string(),
                }
            },
        )?,
    )?;
    let s = shared.clone();
    host.set(
        "nshOpen",
        Function::new(
            ctx.clone(),
            move |surface: String, file: String, data: String, look: String| -> String {
                if data.len() > MESSAGE_CAP {
                    let error = format!(
                        "The `data` of a view is {} KiB. It holds {} KiB.",
                        data.len() >> 10,
                        MESSAGE_CAP >> 10
                    );
                    return json!({ "error": error }).to_string();
                }
                // The host has the files. The compiler runs here, as for a module of the program, and
                // its time is not the script's.
                let began = Instant::now();
                let (lead, read) = (
                    |base: &str, spec: &str| {
                        let (base, spec) = (base.to_string(), spec.to_string());
                        s.port.ask(Ask::Resolve { base, spec })
                    },
                    |name: &str| s.port.ask(Ask::Load { name: name.into() }),
                );
                let may = Ask::NshMay {
                    surface: surface.clone(),
                };
                let answer = s
                    .port
                    .ask(may)
                    .and_then(|_| crate::nsh::build(&file, lead, read))
                    .and_then(|modules| {
                        s.port.ask(Ask::NshOpen {
                            surface,
                            modules: json!(modules).to_string(),
                            data,
                            look,
                        })
                    });
                s.host_time.set(s.host_time.get() + began.elapsed());
                match answer {
                    Ok(_) => "{}".into(),
                    Err(error) => json!({ "error": error }).to_string(),
                }
            },
        )?,
    )?;
    let s = shared.clone();
    host.set(
        "htmlEmit",
        Function::new(
            ctx.clone(),
            move |surface: String, name: String, data: String| {
                if data.len() > MESSAGE_CAP || name.len() > EVENT_NAME_CAP {
                    let name = cut(&name, 64);
                    let text = format!("The event `{name}` for the page of `{surface}` is too large and was not sent. An event holds {} KiB.", MESSAGE_CAP >> 10);
                    s.line(Level::Error, &text, "\n");
                } else if s.book.borrow().surfaces.get(&surface).map(String::as_str) == Some("html")
                {
                    s.port.post(&ToHost::HtmlEmit {
                        surface,
                        name,
                        data,
                    });
                }
            },
        )?,
    )?;
    let s = shared.clone();
    host.set(
        "htmlAnswer",
        Function::new(
            ctx.clone(),
            move |surface: String, call: f64, ok: bool, data: String| {
                if data.len() <= MESSAGE_CAP {
                    s.port.post(&ToHost::HtmlAnswer {
                        surface,
                        call: call as u64,
                        ok,
                        data,
                    });
                }
            },
        )?,
    )?;

    let s = shared.clone();
    host.set(
        "now",
        Function::new(ctx.clone(), move || -> f64 {
            s.started.elapsed().as_secs_f64() * 1000.
        })?,
    )?;
    host.set("uuid", Function::new(ctx.clone(), uuid)?)?;
    host.set("toBase64", Function::new(ctx.clone(), to_base64)?)?;
    host.set("fromBase64", Function::new(ctx.clone(), from_base64)?)?;
    let s = shared.clone();
    host.set(
        "info",
        Function::new(ctx.clone(), move || -> String { s.info.clone() })?,
    )?;

    let s = shared.clone();
    host.set(
        "setDispatch",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, dispatch: Function<'js>, evaluate: Function<'js>| {
                // Only the first call counts. A later one could only come from code that is not the SDK.
                if s.dispatch.borrow().is_none() {
                    *s.dispatch.borrow_mut() = Some(Persistent::save(&ctx, dispatch));
                    *s.evaluate.borrow_mut() = Some(Persistent::save(&ctx, evaluate));
                }
            },
        )?,
    )?;
    Ok(host)
}

/// Give a promise a handler that does nothing, so its rejection is not reported as unhandled.
/// The host reads the state of such a promise itself.
fn quiet<'js>(ctx: &Ctx<'js>, promise: &Promise<'js>) {
    if let (Ok(catch), Ok(noop)) = (promise.catch(), Function::new(ctx.clone(), || {})) {
        let _ = catch.call::<_, Js>((rquickjs::function::This(promise.clone()), noop));
    }
}

struct Resolve(Rc<Shared>);

/// Where `spec` leads from `base`. The SDK answers for its own modules. The host answers for the
/// files of the space, because it has them.
fn resolve(shared: &Shared, base: &str, spec: &str) -> Result<String, String> {
    if let Some(answer) = shared.sdk.resolve(base, spec) {
        return answer;
    }
    shared.port.ask(Ask::Resolve {
        base: base.into(),
        spec: spec.into(),
    })
}

impl Resolver for Resolve {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        let began = Instant::now();
        let found = resolve(&self.0, base, name);
        self.0
            .host_time
            .set(self.0.host_time.get() + began.elapsed());
        found.map_err(|e| Exception::throw_message(ctx, &e))
    }
}

struct Load(Rc<Shared>);

impl Loader for Load {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js>> {
        let s = &self.0;
        let began = Instant::now();
        let loaded = match name.strip_prefix(loader::INTERNAL) {
            Some(file) => match s.sdk.files.get(file) {
                Some(c) => Ok((c.code.clone(), c.map.clone())),
                None => Err(format!("No SDK module `{file}`.")),
            },
            // The source comes from the host. The compiler runs here, where it can reach nothing.
            None => s
                .port
                .ask(Ask::Load { name: name.into() })
                .and_then(|source| loader::build(name, source))
                .map(|l| (l.code, l.map)),
        };
        s.host_time.set(s.host_time.get() + began.elapsed());
        let (mut code, map) = loaded.map_err(|e| Exception::throw_syntax(ctx, &e))?;
        if *s.entry_name.borrow() == name {
            // Direct `eval` inside the module sees the module's own bindings. The console uses it.
            code.push_str(&format!(
                "\nexport function {}(__code) {{ return eval(__code); }}\n",
                loader::EVAL_HOOK
            ));
        }
        s.maps.borrow_mut().insert(name.to_string(), map);
        if !name.starts_with(loader::INTERNAL) {
            s.modules.borrow_mut().push(name.to_string());
        }
        Module::declare(ctx.clone(), name, code)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Due {
    at: std::cmp::Reverse<Instant>,
    seq: std::cmp::Reverse<u64>,
    id: u32,
}

/// What the worker measures about its own steps, for `WorkerStats`.
struct Meter {
    /// The last steps, in microseconds.
    steps: VecDeque<u32>,
    since: Instant,
    busy: Duration,
    timer_delay: Duration,
    hot: HashMap<String, Hot>,
}

const METER_STEPS: usize = 512;
const METER_NAMES: usize = 64;
const METER_NAME_CAP: usize = 96;
/// The handlers and timers that a report names.
pub const HOT_CAP: usize = 10;

impl Meter {
    fn new() -> Meter {
        Meter {
            steps: VecDeque::new(),
            since: Instant::now(),
            busy: Duration::ZERO,
            timer_delay: Duration::ZERO,
            hot: HashMap::new(),
        }
    }

    fn step(&mut self, label: &str, took: Duration) {
        if self.steps.len() >= METER_STEPS {
            self.steps.pop_front();
        }
        let us = took.as_micros() as u64;
        self.steps.push_back(us.min(u32::MAX as u64) as u32);
        self.busy += took;
        if label.is_empty() {
            return;
        }
        // The table has a size. What does not fit counts under one name.
        let name = match self.hot.len() >= METER_NAMES && !self.hot.contains_key(label) {
            true => "other",
            false => label,
        };
        let hot = self.hot.entry(cut(name, METER_NAME_CAP)).or_default();
        hot.count += 1;
        hot.total_us += us;
        hot.longest_us = hot.longest_us.max(us);
    }

    fn report(&mut self, queue: u32) -> WorkerStats {
        let mut steps: Vec<u32> = self.steps.iter().copied().collect();
        steps.sort_unstable();
        let at = |q: f64| match steps.is_empty() {
            true => 0,
            false => steps[((steps.len() - 1) as f64 * q).round() as usize] as u64,
        };
        let wall = self.since.elapsed().as_secs_f32().max(1e-6);
        let mut top: Vec<Hot> = self
            .hot
            .drain()
            .map(|(name, hot)| Hot { name, ..hot })
            .collect();
        top.sort_by(|a, b| b.total_us.cmp(&a.total_us).then(a.name.cmp(&b.name)));
        top.truncate(HOT_CAP);
        let stats = WorkerStats {
            queue,
            timer_delay_us: self.timer_delay.as_micros() as u64,
            step_median_us: at(0.5),
            step_p95_us: at(0.95),
            busy: (self.busy.as_secs_f32() / wall).min(1.),
            top,
            heap: None,
        };
        self.since = Instant::now();
        self.busy = Duration::ZERO;
        self.timer_delay = Duration::ZERO;
        stats
    }
}

pub struct Vm {
    shared: Rc<Shared>,
    entry: Option<Persistent<Promise<'static>>>,
    hook: Option<Persistent<Function<'static>>>,
    ready: bool,
    timers: BinaryHeap<Due>,
    /// A timer that waits: its place in the order, and its delay in milliseconds.
    live: HashMap<u32, (u64, f64)>,
    seq: u64,
    step: Duration,
    memory_limit: usize,
    memory: u64,
    strikes: u32,
    /// Who waits for the answer of the eval that runs. 0 is nobody.
    asked: u64,
    /// The call of an agent whose first step runs.
    called: Option<String>,
    fatal: Option<String>,
    /// The request of the host that the next step answers, and a name for that step.
    request: u64,
    label: String,
    meter: Meter,
    // Declared last: a field drops in order, and every handle above must go before the runtime.
    context: Context,
    runtime: Runtime,
}

impl Drop for Vm {
    fn drop(&mut self) {
        // Every saved JavaScript value must go while the runtime lives.
        self.entry = None;
        self.hook = None;
        *self.shared.dispatch.borrow_mut() = None;
        *self.shared.evaluate.borrow_mut() = None;
        self.shared.rejections.borrow_mut().clear();
    }
}

impl Vm {
    /// Build the runtime and load the SDK. The space's own code has not run yet.
    pub fn new(boot: Boot, sdk: Sdk, port: Port) -> Result<Vm, String> {
        let memory_limit = (boot.memory_mb as usize) << 20;
        let step = Duration::from_millis(boot.step_ms);
        let mut state = StateStore::default();
        for (k, v) in boot.state {
            state.bytes += k.len() + v.len();
            state.values.insert(k, v);
        }
        let shared = Rc::new(Shared {
            port,
            sdk,
            entry: boot.entry,
            state: RefCell::new(state),
            book: RefCell::default(),
            info: boot.info,
            started: Instant::now(),
            deadline: Cell::new(Deadline::after(step)),
            interrupted: Cell::new(false),
            out_count: Cell::new(0),
            out_bytes: Cell::new(0),
            host_time: Cell::new(Duration::ZERO),
            flooded: Cell::new(false),
            timer_flood: Cell::new(false),
            lines: Cell::new(0),
            timer_ops: RefCell::default(),
            next_call: Cell::new((boot.generation << 32) + 1),
            open_calls: RefCell::default(),
            refused: RefCell::default(),
            maps: RefCell::default(),
            modules: RefCell::default(),
            entry_name: RefCell::default(),
            dispatch: RefCell::default(),
            evaluate: RefCell::default(),
            rejections: RefCell::default(),
        });

        let fail = |e: rquickjs::Error| format!("Cannot start QuickJS: {e}");
        let runtime = Runtime::new().map_err(fail)?;
        runtime.set_memory_limit(memory_limit);
        runtime.set_max_stack_size(STACK_BYTES);
        let s = shared.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if s.interrupted.get() || s.port.gone() || s.deadline.get().passed() {
                s.interrupted.set(true);
                return true;
            }
            false
        })));
        let s = shared.clone();
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |ctx, promise, reason, handled| {
                let mut list = s.rejections.borrow_mut();
                if handled {
                    list.retain(|(p, _)| {
                        p.clone()
                            .restore(&ctx)
                            .map(|p| p != promise)
                            .unwrap_or(false)
                    });
                } else if list.len() < 100 {
                    list.push((
                        Persistent::save(&ctx, promise),
                        Persistent::save(&ctx, reason),
                    ));
                }
            },
        )));
        runtime.set_loader(Resolve(shared.clone()), Load(shared.clone()));
        let context = Context::full(&runtime).map_err(fail)?;

        let mut vm = Vm {
            shared,
            entry: None,
            hook: None,
            ready: false,
            timers: BinaryHeap::new(),
            live: HashMap::new(),
            seq: 0,
            step,
            memory_limit,
            memory: 0,
            strikes: 0,
            asked: 0,
            called: None,
            fatal: None,
            request: 0,
            label: "load".into(),
            meter: Meter::new(),
            context,
            runtime,
        };
        let booted = vm.run(
            |ctx, shared| -> Result<Persistent<Promise<'static>>, String> {
                let host = natives(ctx, shared).map_err(|e| shared.report(ctx, e, ""))?;
                ctx.globals()
                    .set("__host", host)
                    .map_err(|e| shared.report(ctx, e, ""))?;
                let promise =
                    Module::import(ctx, "kubiq").map_err(|e| shared.report(ctx, e, "SDK: "))?;
                quiet(ctx, &promise);
                Ok(Persistent::save(ctx, promise))
            },
        )?;
        let state = vm.context.with(|ctx| {
            let promise = booted.restore(&ctx).map_err(|e| e.to_string())?;
            match promise.state() {
                PromiseState::Resolved if !ctx.globals().contains_key("__host").unwrap_or(true) => {
                    Ok(())
                }
                PromiseState::Rejected => Err(vm
                    .shared
                    .describe(
                        &promise
                            .result::<Js>()
                            .and_then(|r| r.err())
                            .map(|_| ctx.catch())
                            .unwrap_or_else(|| Js::new_undefined(ctx.clone())),
                    )
                    .0),
                _ => Err("The SDK did not load.".to_string()),
            }
        });
        state.map_err(|e| format!("SDK: {e}"))?;
        if vm.shared.dispatch.borrow().is_none() {
            return Err("SDK: no dispatch function.".into());
        }
        Ok(vm)
    }

    /// The next step answers the request `seq` of the host. `label` names it in a report.
    pub fn answers(&mut self, seq: u64, label: String) {
        self.request = seq;
        self.label = label;
    }

    /// Tell the host that a request is done, when it made no step.
    pub fn done(&mut self) {
        let seq = std::mem::take(&mut self.request);
        if seq != 0 {
            self.shared.port.post(&ToHost::End {
                seq,
                took_us: 0,
                memory: self.memory,
                timers: self.live.len() as u64,
            });
            self.shared.port.flush();
        }
    }

    /// One step: run `f`, drain the promise jobs, report what was left unhandled, check the limits.
    /// The host hears the start at once, and everything that the step made at its end.
    fn run<R>(&mut self, f: impl FnOnce(&Ctx<'_>, &Rc<Shared>) -> R) -> R {
        let shared = self.shared.clone();
        let seq = std::mem::take(&mut self.request);
        let label = std::mem::take(&mut self.label);
        shared.port.post(&ToHost::Begin { seq });
        shared.port.flush();
        let began = Instant::now();
        let worked = busy();
        shared.deadline.set(Deadline::after(self.step));
        shared.interrupted.set(false);
        shared.host_time.set(Duration::ZERO);
        shared.lines.set(0);
        shared.out_count.set(0);
        shared.out_bytes.set(0);
        let out = self.context.with(|ctx| {
            let out = f(&ctx, &shared);
            while ctx.execute_pending_job() {
                if shared.interrupted.get() || shared.deadline.get().passed() || shared.port.gone()
                {
                    shared.interrupted.set(true);
                    break;
                }
            }
            let rejected: Vec<_> = shared.rejections.borrow_mut().drain(..).collect();
            for (_, reason) in rejected {
                if let Ok(reason) = reason.restore(&ctx) {
                    let (text, stack) = shared.describe(&reason);
                    shared.line(
                        Level::Error,
                        &format!("Unhandled rejection: {text}"),
                        if stack.is_empty() { "\n" } else { &stack },
                    );
                }
            }
            out
        });
        let took = began.elapsed();
        self.meter
            .step(&label, took.saturating_sub(shared.host_time.get()));

        let dropped = shared.lines.get().saturating_sub(CONSOLE_LINES_PER_STEP);
        if dropped > 0 {
            shared.system(&format!("{dropped} console lines of one step were dropped. A step shows {CONSOLE_LINES_PER_STEP}."));
        }
        let stopped = shared.interrupted.get();
        // QuickJS asks the interrupt handler only now and then, so a step of a few slow calls ends
        // by itself after its deadline. It is as much a strike as one that was stopped.
        let worked = busy().saturating_sub(worked);
        let late = worked.saturating_sub(shared.host_time.get()) > self.step;
        if (stopped || late) && !shared.port.gone() {
            self.strikes += 1;
            let ms = self.step.as_millis();
            if stopped {
                let text = format!(
                    "A step ran longer than {ms} ms and was stopped. Raise `limits.step_ms` in space.toml, or do the work in smaller steps."
                );
                shared.line(Level::Error, &text, "\n");
                // The same for a function that an agent called.
                if let Some(ask) = self.called.take() {
                    let text = json!({"ask": ask, "ok": false, "value": text}).to_string();
                    let kind = "called".into();
                    shared.port.post(&ToHost::Send { kind, text });
                }
                // The code of an eval was cut off, so it never says its answer.
                let ask = std::mem::take(&mut self.asked);
                if ask != 0 {
                    let ok = false;
                    shared.port.post(&ToHost::Evaluated { ask, ok, text });
                }
            } else {
                shared.system(&format!("A step ran {} ms, longer than the {ms} ms of `limits.step_ms`. {STRIKES} such steps in a row stop the space.", worked.as_millis()));
            }
            if self.strikes >= STRIKES {
                self.fatal
                    .get_or_insert(format!("{STRIKES} steps in a row ran longer than {ms} ms."));
            }
        } else {
            self.strikes = 0;
        }
        if shared.timer_flood.replace(false) {
            self.fatal.get_or_insert(format!(
                "More than {TIMER_OPS_PER_STEP} timers set or cleared in one step."
            ));
        }
        if shared.flooded.replace(false) {
            self.fatal.get_or_insert(format!(
                "More than {STEP_MESSAGES_CAP} messages or {} MiB in one step.",
                STEP_BYTES_CAP >> 20
            ));
        }
        self.apply_timers();
        let mut used = self.runtime.memory_usage().malloc_size as usize;
        if used > self.memory_limit / 10 * 9 {
            self.runtime.run_gc();
            used = self.runtime.memory_usage().malloc_size as usize;
            if used > self.memory_limit / 10 * 9 {
                self.fatal.get_or_insert(format!(
                    "Memory limit of {} MiB reached. Raise `limits.memory_mb` in space.toml.",
                    self.memory_limit >> 20
                ));
            }
        }
        self.memory = used as u64;
        shared.port.post(&ToHost::End {
            seq,
            took_us: took.as_micros() as u64,
            memory: self.memory,
            timers: self.live.len() as u64,
        });
        shared.port.flush();
        out
    }

    fn apply_timers(&mut self) {
        let ops: Vec<_> = self.shared.timer_ops.borrow_mut().drain(..).collect();
        let now = Instant::now();
        for (id, delay) in ops {
            match delay {
                None => {
                    self.live.remove(&id);
                }
                Some(ms) => {
                    if self.live.len() >= TIMERS_CAP && !self.live.contains_key(&id) {
                        self.shared.line(
                            Level::Error,
                            &format!(
                                "An instance holds {TIMERS_CAP} timers. This one was not set."
                            ),
                            "\n",
                        );
                        continue;
                    }
                    self.seq += 1;
                    self.live.insert(id, (self.seq, ms));
                    let at = now + Duration::from_secs_f64((ms / 1000.).min(86_400. * 30.));
                    self.timers.push(Due {
                        at: std::cmp::Reverse(at),
                        seq: std::cmp::Reverse(self.seq),
                        id,
                    });
                }
            }
        }
        // Cleared timers stay in the heap until they are due. Rebuild it when they pile up.
        if self.timers.len() > 2 * self.live.len() + 64 {
            let live = &self.live;
            self.timers
                .retain(|d| live.get(&d.id).map(|l| l.0) == Some(d.seq.0));
        }
    }

    /// Call the SDK's dispatch with one message. `text` is JSON, or empty for no payload. An
    /// error that escapes goes to the console.
    pub fn deliver(&mut self, kind: &str, text: String, by_user: bool) -> Option<String> {
        if self.fatal.is_some() {
            self.done();
            return None;
        }
        // The host decides again if a person started the step. This copy gives the script its
        // error at once.
        self.shared.book.borrow_mut().step(by_user);
        if kind == "call" {
            let msg: Value = serde_json::from_str(&text).unwrap_or_default();
            self.called = msg["ask"].as_str().map(str::to_string);
        }
        let shared = self.shared.clone();
        let out = self.run(|ctx, shared| {
            let dispatch = shared.dispatch.borrow().clone()?.restore(ctx).ok()?;
            match dispatch.call::<_, Option<String>>((kind, text)) {
                Ok(answer) => answer,
                Err(e) => {
                    shared.report(ctx, e, "");
                    None
                }
            }
        });
        shared.book.borrow_mut().step(false);
        self.called = None;
        out
    }

    /// Start the entry module. `entry()` says when it has loaded.
    pub fn start(&mut self) {
        self.label = "load".into();
        let entry = self.shared.entry.clone();
        let started = self.run(
            |ctx, shared| -> Result<Persistent<Promise<'static>>, String> {
                let began = Instant::now();
                let name = resolve(shared, "", &entry);
                shared
                    .host_time
                    .set(shared.host_time.get() + began.elapsed());
                let name = name?;
                *shared.entry_name.borrow_mut() = name.clone();
                let promise = Module::import(ctx, name).map_err(|e| shared.report(ctx, e, ""))?;
                quiet(ctx, &promise);
                Ok(Persistent::save(ctx, promise))
            },
        );
        match started {
            Ok(promise) => self.entry = Some(promise),
            Err(e) => {
                self.fatal.get_or_insert(e);
            }
        }
    }

    /// Has the entry module finished? A top-level `await` keeps it `Loading` across steps.
    pub fn entry(&mut self) -> Entry {
        if self.ready {
            return Entry::Ready;
        }
        if let Some(reason) = &self.fatal {
            return Entry::Failed(reason.clone());
        }
        let Some(saved) = self.entry.clone() else {
            return Entry::Loading;
        };
        let shared = self.shared.clone();
        let state = self.context.with(
            |ctx| -> Result<Option<Option<Persistent<Function<'static>>>>, String> {
                let promise = saved.restore(&ctx).map_err(|e| e.to_string())?;
                match promise.state() {
                    PromiseState::Pending => Ok(None),
                    PromiseState::Resolved => {
                        let hook = promise
                            .result::<Object>()
                            .and_then(|r| r.ok())
                            .and_then(|ns| ns.get::<_, Function>(loader::EVAL_HOOK).ok())
                            .map(|f| Persistent::save(&ctx, f));
                        Ok(Some(hook))
                    }
                    PromiseState::Rejected => {
                        let reason = match promise.result::<Js>() {
                            Some(Err(_)) => ctx.catch(),
                            _ => Js::new_undefined(ctx.clone()),
                        };
                        let (text, stack) = shared.describe(&reason);
                        shared.line(
                            Level::Error,
                            &text,
                            if stack.is_empty() { "\n" } else { &stack },
                        );
                        shared.port.flush();
                        Err(text)
                    }
                }
            },
        );
        match state {
            Ok(None) => Entry::Loading,
            Ok(Some(hook)) => {
                self.hook = hook;
                self.ready = true;
                self.entry = None;
                self.label = "ready".into();
                self.deliver("ready", String::new(), false);
                Entry::Ready
            }
            Err(e) => {
                self.entry = None;
                self.fatal.get_or_insert(e.clone());
                Entry::Failed(e)
            }
        }
    }

    /// The answer of a power call or of a dialog, as the JSON of its value or of its error. False
    /// when this runtime did not ask.
    pub fn answer(&mut self, call: u64, ok: bool, text: &str) -> bool {
        if !self.shared.open_calls.borrow_mut().remove(&call) {
            self.done();
            return false;
        }
        let payload = match ok {
            true => format!("{{\"id\":{call},\"ok\":true,\"value\":{text}}}"),
            false => format!("{{\"id\":{call},\"ok\":false,\"error\":{text}}}"),
        };
        self.deliver("answer", payload, false);
        true
    }

    /// Answer the calls that this end refused. True when there was one.
    pub fn run_refused(&mut self) -> bool {
        let Some((call, error)) = self.shared.refused.borrow_mut().pop_front() else {
            return false;
        };
        self.label = "answer".into();
        self.answer(call, false, &error.to_json().to_string());
        true
    }

    /// True when a step ended with promise jobs still in the queue, because it hit its deadline.
    pub fn jobs_wait(&self) -> bool {
        self.fatal.is_none() && self.runtime.is_job_pending()
    }

    /// A step that only runs the promise jobs that wait.
    pub fn run_jobs(&mut self) {
        self.label = "jobs".into();
        self.run(|_, _| ());
    }

    pub fn next_timer(&self) -> Option<Instant> {
        self.timers
            .iter()
            .filter(|d| self.live.get(&d.id).map(|l| l.0) == Some(d.seq.0))
            .map(|d| d.at.0)
            .min()
    }

    /// Fire the timers that are due, a bounded number of them. True when one fired.
    pub fn run_timers(&mut self) -> bool {
        let mut fired = 0;
        while fired < TIMERS_PER_TURN && self.fatal.is_none() {
            let now = Instant::now();
            match self.timers.peek() {
                Some(d) if d.at.0 <= now => {}
                _ => break,
            }
            let due = self.timers.pop().unwrap();
            let Some((seq, ms)) = self.live.get(&due.id).copied() else {
                continue;
            };
            if seq != due.seq.0 {
                continue;
            }
            self.live.remove(&due.id);
            let late = now.duration_since(due.at.0);
            self.meter.timer_delay = self.meter.timer_delay.max(late);
            self.label = format!("timer {ms} ms");
            self.deliver("timer", due.id.to_string(), false);
            fired += 1;
        }
        fired > 0
    }

    /// The console's prompt. The answer goes to the console as an `Eval` line, and to `ask` when
    /// that is not 0.
    pub fn eval(&mut self, source: &str, ask: u64) {
        self.shared.port.post(&ToHost::Console {
            level: level_code(Level::Eval),
            text: format!("> {source}"),
            origin: None,
            stack: None,
        });
        // An expression first, so `{a: 1}` is an object and `await x` works. Then statements.
        let trimmed = source.trim().trim_end_matches(';');
        let candidates = if source.contains("await") {
            vec![
                format!("(async () => ({trimmed}\n))()"),
                format!("(async () => {{ {source}\n }})()"),
            ]
        } else {
            vec![format!("({trimmed}\n)"), source.to_string()]
        };
        let mut code = None;
        let mut refusal = None;
        for candidate in &candidates {
            match transpile::snippet(candidate) {
                Ok(c) => {
                    code = Some(c);
                    break;
                }
                Err(e) => refusal = Some(e),
            }
        }
        let Some(code) = code else {
            let e = refusal.map(|e| e.message).unwrap_or_default();
            let text = format!("SyntaxError: {e}");
            self.shared.line(Level::Error, &text, "\n");
            if ask != 0 {
                let ok = false;
                self.shared.port.post(&ToHost::Evaluated { ask, ok, text });
            }
            self.shared.port.flush();
            self.done();
            return;
        };
        let hook = self.hook.clone();
        self.asked = ask;
        self.run(|ctx, shared| {
            let Some(evaluate) = shared
                .evaluate
                .borrow()
                .clone()
                .and_then(|f| f.restore(ctx).ok())
            else {
                return;
            };
            let hook = hook.and_then(|h| h.restore(ctx).ok());
            if let Err(e) = evaluate.call::<_, ()>((hook, code, ask as f64)) {
                shared.report(ctx, e, "");
            }
        });
        self.asked = 0;
    }

    pub fn fatal(&self) -> Option<&str> {
        self.fatal.as_deref()
    }

    /// Change the copy of the state. Another runtime of the instance wrote it.
    pub fn state(&mut self, op: StateOp) {
        let _ = self.shared.state.borrow_mut().apply(op);
    }

    /// What this runtime says about itself. `heap` walks the heap for its counts.
    pub fn report(&mut self, queue: u32, heap: bool) -> WorkerStats {
        let mut stats = self.meter.report(queue);
        if heap {
            let m = self.runtime.memory_usage();
            stats.heap = Some(HeapStats {
                objects: m.obj_count as u64,
                strings: m.str_count as u64,
                functions: m.js_func_count as u64,
                arrays: m.array_count as u64,
                shapes: m.shape_count as u64,
                atoms: m.atom_count as u64,
            });
        }
        stats
    }

    /// The script's part of the inspector, as JSON.
    pub fn inspect(&mut self) -> String {
        self.label = "inspect".into();
        let script: Value = self
            .deliver("inspect", String::new(), false)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        json!({
            "script": script,
            "modules": self.shared.modules.borrow().clone(),
            "timers": self.live.len(),
            "pendingCalls": self.shared.open_calls.borrow().len(),
            "fatal": self.fatal,
        })
        .to_string()
    }

    /// Tell the space that it closes, so `space.onClose` runs.
    pub fn close(&mut self) {
        if self.ready {
            self.label = "close".into();
            self.deliver("close", String::new(), false);
        } else {
            self.done();
        }
    }
}
