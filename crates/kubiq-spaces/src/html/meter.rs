//! Collects the numbers of `stats.rs`.
//!
//! One thread asks, at most once each second, and only while somebody wants the numbers. It never
//! waits for an answer: the thread that reads the pipe of the browser puts it down when it comes.
//! So a page that hangs keeps its old numbers and holds up nobody. A reader gets what was put down.
//!
//! The domains `Performance`, `Network` and `Audits` of the protocol only report. None of them
//! gives something to the page. `Network` keeps no body, because its buffers are set to zero.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::cdp::Browser;
use super::stats::{BrowserStats, PageStats, Tally};

/// The time between two collections.
pub const EVERY: Duration = Duration::from_secs(1);
/// What the browser may report about the requests of one page in one second. A page can start
/// thousands of requests that never leave the browser, and each one is about five messages in the
/// pipe that also carries the pictures of the other pages.
const MESSAGES_CAP: u32 = 5_000;
const BYTES_CAP: usize = 16 << 20;

/// What `Performance.getMetrics` said once.
#[derive(Clone, Copy, Default)]
struct Sample {
    /// Seconds on the clock of the browser.
    clock: Option<f64>,
    process: Option<f64>,
    heap_used: Option<f64>,
    heap_total: Option<f64>,
    nodes: Option<f64>,
    listeners: Option<f64>,
    layout: Option<f64>,
    style: Option<f64>,
    script: Option<f64>,
    task: Option<f64>,
}

impl Sample {
    fn read(answer: &Value) -> Sample {
        let mut s = Sample::default();
        for metric in answer["metrics"].as_array().into_iter().flatten() {
            let field = match metric["name"].as_str().unwrap_or_default() {
                "Timestamp" => &mut s.clock,
                "ProcessTime" => &mut s.process,
                "JSHeapUsedSize" => &mut s.heap_used,
                "JSHeapTotalSize" => &mut s.heap_total,
                "Nodes" => &mut s.nodes,
                "JSEventListeners" => &mut s.listeners,
                "LayoutDuration" => &mut s.layout,
                "RecalcStyleDuration" => &mut s.style,
                "ScriptDuration" => &mut s.script,
                "TaskDuration" => &mut s.task,
                _ => continue,
            };
            *field = metric["value"].as_f64();
        }
        s
    }
}

/// What the host counts itself.
#[derive(Clone, Copy, Default)]
struct Counts {
    frames: u64,
    frame_bytes: u64,
    requests: u64,
    bridge: u64,
    blocked: u64,
    bytes: u64,
}

#[derive(Default)]
struct Numbers {
    /// The last answer with the time it came, and the one before.
    answer: Option<(Instant, Sample)>,
    before: Option<Sample>,
    /// A question has no answer yet. No other one goes out until it has.
    asked: bool,
    /// Counts the collections of this page. An answer to an older one is dropped.
    round: u64,
    counts: Option<(Instant, Counts)>,
    counts_before: Option<(Instant, Counts)>,
}

#[derive(Default)]
struct Link {
    /// The browser and the session of the page, while it is drawn.
    session: Option<(Weak<Browser>, String)>,
    on: bool,
}

struct Window {
    from: Instant,
    messages: u32,
    bytes: usize,
}

/// The numbers of one page.
pub struct Meter {
    /// `http://127.0.0.1:<port>/<token>/`
    base: String,
    frames: AtomicU64,
    frame_bytes: AtomicU64,
    /// These four count only while `counting`.
    requests: AtomicU64,
    bridge: AtomicU64,
    blocked: AtomicU64,
    bytes: AtomicU64,
    counting: AtomicBool,
    flooded: AtomicBool,
    window: Mutex<Window>,
    /// Held while something is written to the browser. `stats` does not take it.
    link: Mutex<Link>,
    /// Held for a few lines only.
    numbers: Mutex<Numbers>,
}

/// The parts of a message of `Network` and `Audits` that count. The rest is not even copied.
#[derive(Deserialize)]
struct Report<'a> {
    method: &'a str,
    #[serde(borrow)]
    params: Params<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Params<'a> {
    #[serde(borrow)]
    request: Option<Asked<'a>>,
    data_length: Option<f64>,
    #[serde(borrow)]
    blocked_reason: Option<Cow<'a, str>>,
    issue: Option<Issue>,
}

#[derive(Deserialize)]
struct Asked<'a> {
    #[serde(borrow)]
    url: Cow<'a, str>,
}

#[derive(Deserialize)]
struct Issue {
    details: Details,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    content_security_policy_issue_details: Option<Refusal>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Refusal {
    content_security_policy_violation_type: String,
}

impl Meter {
    pub fn new(base: String) -> Meter {
        Meter {
            base,
            frames: AtomicU64::new(0),
            frame_bytes: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            bridge: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            counting: AtomicBool::new(false),
            flooded: AtomicBool::new(false),
            window: Mutex::new(Window {
                from: Instant::now(),
                messages: 0,
                bytes: 0,
            }),
            link: Mutex::default(),
            numbers: Mutex::default(),
        }
    }

    /// The page has a session. Called before it loads, so its first requests count.
    pub fn begin(&self, browser: &Arc<Browser>, session: &str, wanted: &AtomicBool) {
        let mut link = self.link.lock().unwrap();
        link.session = Some((Arc::downgrade(browser), session.to_string()));
        link.on = false;
        // Read under the lock. The switch changes first and the thread takes the lock after it.
        self.set(&mut link, wanted.load(Relaxed));
    }

    /// The session is gone, and its numbers with it.
    pub fn end(&self) {
        let mut link = self.link.lock().unwrap();
        *link = Link::default();
        self.counting.store(false, Relaxed);
        self.reset();
    }

    pub fn switch(&self, on: bool) {
        self.set(&mut self.link.lock().unwrap(), on);
    }

    fn set(&self, link: &mut Link, on: bool) {
        if link.on == on {
            return;
        }
        let Some((browser, session)) = &link.session else {
            return;
        };
        let Some(browser) = browser.upgrade() else {
            return;
        };
        let post = |method: &str, params: Value| browser.post(Some(session), method, params);
        self.counting.store(false, Relaxed);
        self.reset();
        if on {
            for counter in [&self.requests, &self.bridge, &self.blocked, &self.bytes] {
                counter.store(0, Relaxed);
            }
            self.flooded.store(false, Relaxed);
            self.counting.store(true, Relaxed);
            // No answer is waited for. A page that hangs would not give one.
            post("Performance.enable", json!({}));
            post(
                "Network.enable",
                json!({"maxTotalBufferSize": 0, "maxResourceBufferSize": 0, "maxPostDataSize": 0}),
            );
            post("Audits.enable", json!({}));
        } else {
            for domain in ["Performance", "Network", "Audits"] {
                post(&format!("{domain}.disable"), json!({}));
            }
        }
        link.on = on;
    }

    fn reset(&self) {
        let mut n = self.numbers.lock().unwrap();
        *n = Numbers {
            round: n.round + 1,
            ..Numbers::default()
        };
    }

    /// One collection. It asks the browser and keeps what the host has counted.
    pub fn collect(self: &Arc<Self>) {
        let link = self.link.lock().unwrap();
        let (true, Some((browser, session))) = (link.on, &link.session) else {
            return;
        };
        let round = {
            let mut n = self.numbers.lock().unwrap();
            n.counts_before = n.counts.take();
            n.counts = Some((Instant::now(), self.counts()));
            if std::mem::replace(&mut n.asked, true) {
                return;
            }
            n.round
        };
        if let Some(browser) = browser.upgrade() {
            let meter = self.clone();
            browser.ask(
                Some(session),
                "Performance.getMetrics",
                json!({}),
                move |answer| meter.answer(round, answer),
            );
        }
    }

    /// On the thread that reads the pipe.
    fn answer(&self, round: u64, answer: Result<Value, String>) {
        let mut n = self.numbers.lock().unwrap();
        if n.round != round {
            return;
        }
        n.asked = false;
        if let Ok(answer) = answer {
            let new = (Instant::now(), Sample::read(&answer));
            n.before = n.answer.replace(new).map(|(_, s)| s);
        }
    }

    fn counts(&self) -> Counts {
        Counts {
            frames: self.frames.load(Relaxed),
            frame_bytes: self.frame_bytes.load(Relaxed),
            requests: self.requests.load(Relaxed),
            bridge: self.bridge.load(Relaxed),
            blocked: self.blocked.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
        }
    }

    pub fn frame(&self, base64: usize) {
        self.frames.fetch_add(1, Relaxed);
        self.frame_bytes.fetch_add(base64 as u64 / 4 * 3, Relaxed);
    }

    /// The host refused a navigation.
    pub fn refused(&self) {
        if self.counting.load(Relaxed) {
            self.blocked.fetch_add(1, Relaxed);
        }
    }

    /// A message of `Network` or `Audits`, on the thread that reads the pipe for all pages.
    pub fn report(&self, browser: &Browser, session: &str, message: &[u8]) {
        if !self.counting.load(Relaxed) || self.flooded.load(Relaxed) {
            return;
        }
        {
            let mut w = self.window.lock().unwrap();
            if w.from.elapsed() >= Duration::from_secs(1) {
                *w = Window {
                    from: Instant::now(),
                    messages: 0,
                    bytes: 0,
                };
            }
            w.messages += 1;
            w.bytes += message.len();
            if w.messages > MESSAGES_CAP || w.bytes > BYTES_CAP {
                self.flooded.store(true, Relaxed);
                browser.post(Some(session), "Network.disable", json!({}));
                browser.post(Some(session), "Audits.disable", json!({}));
                return;
            }
        }
        let Ok(Report { method, params }) = serde_json::from_slice::<Report>(message) else {
            return;
        };
        let add = |counter: &AtomicU64, n: u64| {
            counter.fetch_add(n, Relaxed);
        };
        match method {
            "Network.requestWillBeSent" => {
                let url = params.request.map(|r| r.url).unwrap_or_default();
                let bridge = url
                    .strip_prefix(&self.base)
                    .and_then(|p| p.strip_prefix("_kubiq/"))
                    .is_some_and(|p| p == "send" || p.starts_with("events"));
                if bridge {
                    add(&self.bridge, 1);
                } else if !url.starts_with("data:") && !url.starts_with("blob:") {
                    add(&self.requests, 1);
                }
            }
            "Network.webSocketCreated" => add(&self.requests, 1),
            "Network.dataReceived" => add(&self.bytes, params.data_length.unwrap_or(0.) as u64),
            "Network.loadingFailed" => {
                if let Some(reason) = params.blocked_reason {
                    // It was announced as a request, and it never left.
                    let _ = self
                        .requests
                        .try_update(Relaxed, Relaxed, |n| n.checked_sub(1));
                    // The policy tells each refusal as an issue too, and some only so.
                    if reason != "csp" {
                        add(&self.blocked, 1);
                    }
                }
            }
            "Audits.issueAdded" => {
                let refusal = params
                    .issue
                    .and_then(|i| i.details.content_security_policy_issue_details);
                if refusal
                    .is_some_and(|r| r.content_security_policy_violation_type == "kURLViolation")
                {
                    add(&self.blocked, 1);
                }
            }
            _ => {}
        }
    }

    /// Does a browser hold the page? It can wait for a write to the browser.
    pub fn drawn(&self) -> bool {
        self.link.lock().unwrap().session.is_some()
    }

    pub fn stats(&self) -> PageStats {
        let mut page = PageStats {
            flooded: self.flooded.load(Relaxed),
            ..PageStats::default()
        };
        let n = self.numbers.lock().unwrap();
        if let Some((came, now)) = &n.answer {
            let before = n.before.as_ref();
            let tally = |get: fn(&Sample) -> Option<f64>, unit: f64| {
                let whole = |s: &Sample| get(s).map(|v| (v * unit).max(0.) as u64);
                Some(Tally::new(whole(now)?, before.and_then(whole)))
            };
            let past = |get: fn(&Sample) -> Option<f64>| Some(get(now)? - get(before?)?);
            page.age_ms = Some(came.elapsed().as_millis() as u64);
            page.heap_used = tally(|s| s.heap_used, 1.);
            page.heap_total = tally(|s| s.heap_total, 1.);
            page.nodes = tally(|s| s.nodes, 1.);
            page.listeners = tally(|s| s.listeners, 1.);
            page.layout_us = tally(|s| s.layout, 1e6);
            page.style_us = tally(|s| s.style, 1e6);
            page.script_us = tally(|s| s.script, 1e6);
            page.task_us = tally(|s| s.task, 1e6);
            if let Some(period) = past(|s| s.clock).filter(|p| *p > 0.) {
                page.period_ms = Some((period * 1e3) as u64);
                // Less than before means another process, and then nobody knows.
                page.cpu_percent = past(|s| s.process)
                    .filter(|used| *used >= 0.)
                    .map(|used| used / period * 100.);
            }
        }
        if let Some((at, now)) = &n.counts {
            let before = n.counts_before.as_ref();
            let tally =
                |get: fn(&Counts) -> u64| Some(Tally::new(get(now), before.map(|(_, c)| get(c))));
            page.frames = tally(|c| c.frames);
            page.frame_bytes = tally(|c| c.frame_bytes);
            page.frames_per_second = before.and_then(|(from, c)| {
                let time = at.duration_since(*from).as_secs_f64();
                (time > 0.).then(|| (now.frames - c.frames) as f64 / time)
            });
            page.requests = tally(|c| c.requests);
            page.bridge_requests = tally(|c| c.bridge);
            page.blocked_requests = tally(|c| c.blocked);
            page.answer_bytes = tally(|c| c.bytes);
        }
        page
    }
}

struct Process {
    /// Its number, and its start, because a number is used again.
    id: (u32, u64),
    cpu_us: u64,
    resident: u64,
}

/// The processes of a group. The browser leads one, and `Browser::kill` ends the same one.
#[cfg(target_os = "linux")]
fn group(leader: u32) -> Option<Vec<Process>> {
    // SAFETY: `sysconf` has no conditions.
    let (ticks, page) = unsafe {
        (
            libc::sysconf(libc::_SC_CLK_TCK).max(1) as u64,
            libc::sysconf(libc::_SC_PAGESIZE).max(1) as u64,
        )
    };
    let read = |pid: u32| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name of a program can hold every character. The last `)` ends it.
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_ascii_whitespace().collect();
        let field = |i: usize| fields.get(i - 3)?.parse::<u64>().ok();
        (field(5)? == leader as u64).then_some(())?;
        Some(Process {
            id: (pid, field(22)?),
            cpu_us: (field(14)? + field(15)?) * 1_000_000 / ticks,
            resident: field(24)? * page,
        })
    };
    let all = std::fs::read_dir("/proc").ok()?.flatten();
    Some(
        all.filter_map(|e| read(e.file_name().to_str()?.parse().ok()?))
            .collect(),
    )
}

#[cfg(not(target_os = "linux"))]
fn group(_leader: u32) -> Option<Vec<Process>> {
    None
}

/// The numbers of the browser as a whole.
#[derive(Default)]
pub struct Tree {
    pid: u32,
    seen: HashMap<(u32, u64), u64>,
    /// The processor time, also of processes that ended.
    cpu_us: u64,
    at: Option<Instant>,
}

impl Tree {
    pub fn collect(&mut self, pid: u32, pages: u32) -> BrowserStats {
        if self.pid != pid {
            *self = Tree {
                pid,
                ..Tree::default()
            };
        }
        let now = Instant::now();
        let mut stats = BrowserStats {
            pid,
            pages,
            ..BrowserStats::default()
        };
        if let Some(processes) = group(pid).filter(|p| !p.is_empty()) {
            let before = self.at.map(|at| (at, self.cpu_us));
            for p in &processes {
                let had = self.seen.get(&p.id).copied().unwrap_or(0);
                self.cpu_us += p.cpu_us.saturating_sub(had);
            }
            self.seen = processes.iter().map(|p| (p.id, p.cpu_us)).collect();
            stats.processes = Some(processes.len() as u32);
            stats.memory = Some(processes.iter().map(|p| p.resident).sum());
            stats.cpu_us = Some(Tally::new(self.cpu_us, before.map(|(_, c)| c)));
            stats.cpu_percent = before.and_then(|(at, had)| {
                let time = now.duration_since(at).as_micros() as f64;
                (time > 0.).then(|| (self.cpu_us - had) as f64 / time * 100.)
            });
        }
        self.at = Some(now);
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_number_is_none() {
        let meter = Meter::new(String::new());
        assert_eq!(meter.stats(), PageStats::default());
        let one = |clock: f64, process: f64, nodes: f64| {
            Ok(json!({"metrics": [
                {"name": "Timestamp", "value": clock},
                {"name": "ProcessTime", "value": process},
                {"name": "Nodes", "value": nodes},
                {"name": "ScriptDuration", "value": 0.25},
            ]}))
        };
        meter.answer(0, one(10., 1., 50.));
        let first = meter.stats();
        let tally = |total, change| Some(Tally { total, change });
        assert_eq!(first.nodes, tally(50, None));
        assert_eq!(first.script_us, tally(250_000, None));
        assert_eq!((first.heap_used, first.cpu_percent), (None, None));
        meter.answer(0, one(12., 1.5, 20.));
        let second = meter.stats();
        assert_eq!(second.nodes, tally(20, Some(-30)));
        assert_eq!(second.cpu_percent, Some(25.));
        assert_eq!(second.period_ms, Some(2_000));
        // Another process, and an answer to a collection that is over.
        meter.answer(0, one(13., 0.1, 20.));
        assert_eq!(meter.stats().cpu_percent, None);
        meter.answer(7, one(14., 0.2, 99.));
        assert_eq!(meter.stats().nodes, tally(20, Some(0)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_group_of_processes() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        // A process that has just started can have no resident page yet.
        let end = Instant::now() + std::time::Duration::from_secs(10);
        while Tree::default().collect(child.id(), 0).memory.unwrap_or(0) == 0 {
            assert!(Instant::now() < end, "the process did not load");
            std::thread::yield_now();
        }
        let mut tree = Tree::default();
        let first = tree.collect(child.id(), 3);
        let second = tree.collect(child.id(), 3);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!((first.processes, first.pages), (Some(1), 3));
        assert!(first.memory.unwrap() > 0 && first.cpu_percent.is_none());
        assert!(second.cpu_percent.is_some());
        assert_eq!(tree.collect(child.id(), 0).memory, None);
    }
}
