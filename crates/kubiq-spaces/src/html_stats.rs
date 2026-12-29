//! The numbers of the pages, as the tools show them. `meter.rs` collects them.
//!
//! A number that nobody has is `None`. It is never zero, because zero is an answer.

use serde::{Deserialize, Serialize};

use crate::proto::InstanceId;

/// A total, and what the last collection added to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub total: u64,
    /// Since the collection before. `None` for the first one. Memory and nodes can go down.
    pub change: Option<i64>,
}

impl Tally {
    pub fn new(total: u64, before: Option<u64>) -> Tally {
        let change = before.map(|b| total as i64 - b as i64);
        Tally { total, change }
    }
}

/// One open page. The browser and the host count, never the script of the page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageStats {
    pub instance: InstanceId,
    pub surface: String,

    /// How old the answer of the browser is. It grows while the main thread of the page waits or
    /// does native work. A script that never ends is interrupted for the answer, so its numbers
    /// stay fresh. `None` before the first answer. It holds for the fields down to `cpu_percent`.
    pub age_ms: Option<u64>,
    /// The time between that answer and the one before. Each `change` of these fields is for it.
    pub period_ms: Option<u64>,
    /// The JavaScript heap of the page in bytes. The heap of a worker is not in it.
    pub heap_used: Option<Tally>,
    pub heap_total: Option<Tally>,
    /// DOM nodes and event listeners that exist, also those that wait for the garbage collection.
    /// Chromium counts them for each process.
    pub nodes: Option<Tally>,
    pub listeners: Option<Tally>,
    /// Time of the main thread in microseconds, since the collection of this page started.
    /// `task_us` is all of its work and holds the other three.
    pub layout_us: Option<Tally>,
    pub style_us: Option<Tally>,
    pub script_us: Option<Tally>,
    pub task_us: Option<Tally>,
    /// **An estimate.** The processor time of the process that holds the page, over `period_ms`.
    /// Chromium can put two pages into one process, and then each of them shows the time of both.
    /// Workers and drawing threads count, so it can be over 100.
    pub cpu_percent: Option<f64>,

    /// Pictures that the browser sent since it opened the page, and their PNG bytes. These fields
    /// and all below come from the host. They stay fresh when the page hangs.
    pub frames: Option<Tally>,
    pub frame_bytes: Option<Tally>,
    pub frames_per_second: Option<f64>,
    /// Requests that left the page since the collection started. No `data:` and no `blob:`
    /// address, no request of the bridge, and none of a worker.
    pub requests: Option<Tally>,
    /// The requests of the bridge between the page and its script.
    pub bridge_requests: Option<Tally>,
    /// Requests that the policy stopped, and navigations that the host refused.
    pub blocked_requests: Option<Tally>,
    /// Bytes of the bodies of all answers after they are unpacked, also those of the bridge and of
    /// `data:` addresses. Messages of a `WebSocket` are not in it.
    pub answer_bytes: Option<Tally>,
    /// The page made so many requests that the host stopped to count them. The four fields above
    /// are then too low, and stay so until the collection starts again.
    pub flooded: bool,
}

/// The browser that draws all pages of the host, with every process it started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStats {
    pub pid: u32,
    pub age_ms: u64,
    /// The pages that it holds now.
    pub pages: u32,
    /// Its processes. This field and those below are there on Linux only.
    pub processes: Option<u32>,
    /// Resident bytes, the sum over the processes. **Too high**, because memory that they share
    /// counts once for each of them.
    pub memory: Option<u64>,
    /// Processor time in microseconds, since the browser started. A process that ended keeps the
    /// time it had at the last collection.
    pub cpu_us: Option<Tally>,
    /// Over 100 when more than one processor works.
    pub cpu_percent: Option<f64>,
}

impl BrowserStats {
    /// The numbers of two browsers as one. The pages are those of both already.
    pub fn and(self, other: BrowserStats) -> BrowserStats {
        fn sum<T: std::ops::Add<Output = T>>(a: Option<T>, b: Option<T>) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            }
        }
        BrowserStats {
            processes: sum(self.processes, other.processes),
            memory: sum(self.memory, other.memory),
            cpu_us: match (self.cpu_us, other.cpu_us) {
                (Some(a), Some(b)) => Some(Tally {
                    total: a.total + b.total,
                    change: sum(a.change, b.change),
                }),
                (a, b) => a.or(b),
            },
            cpu_percent: sum(self.cpu_percent, other.cpu_percent),
            ..self
        }
    }
}

/// What `HtmlHost::stats` gives.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlStats {
    /// One for each open page, by instance and surface. A page that nobody has looked at yet does
    /// not run, and has no numbers.
    pub pages: Vec<PageStats>,
    /// `None` while no browser runs.
    pub browser: Option<BrowserStats>,
}
