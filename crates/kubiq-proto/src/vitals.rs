//! Counters that say how much work each part of the process does.
//!
//! They are process-wide, as the log sink is, and they carry numbers only. Any thread adds to one
//! with one relaxed atomic operation. The host's sampler (`kubiq_host::vitals`) reads them and logs
//! them beside the processor time of each component.

use std::sync::atomic::{AtomicU64, Ordering};

/// A number that only grows.
pub struct Counter(AtomicU64);

impl Counter {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Messages that a window sent to the host.
pub static BUS_TO_HOST: Counter = Counter::new();
/// Messages that the host sent to windows. A broadcast counts once.
pub static BUS_TO_UI: Counter = Counter::new();
/// Events that the platform gave to the filesystem watches, before any filter.
pub static WATCH_EVENTS: Counter = Counter::new();
/// Batches that the filesystem watches sent.
pub static WATCH_BATCHES: Counter = Counter::new();
/// Changed paths that the index read again.
pub static INDEX_PATHS: Counter = Counter::new();
/// Times that the index read a whole project, the first build included.
pub static INDEX_BUILDS: Counter = Counter::new();

/// Every counter with the name that a log line gives it.
pub const ALL: [(&str, &Counter); 6] = [
    ("bus_to_host", &BUS_TO_HOST),
    ("bus_to_ui", &BUS_TO_UI),
    ("watch_events", &WATCH_EVENTS),
    ("watch_batches", &WATCH_BATCHES),
    ("index_paths", &INDEX_PATHS),
    ("index_builds", &INDEX_BUILDS),
];

/// Jobs that wait for the index thread. A level and not a total, so it is set and not added to.
pub static INDEX_QUEUE: AtomicU64 = AtomicU64::new(0);
