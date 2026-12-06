//! Code navigation across a project (tier 2): go to definition, find references, list symbols.
//!
//! Two threads, two unbounded queues, so the coordinator's reader never waits on a parse. Definition
//! lookups and symbol lists share `kubiq-nav`: each is short, and a gesture answers in order. A
//! references search walks and parses many files, so it has `kubiq-nav-refs` to itself — a
//! Ctrl+click never queues behind one.
//!
//! **One answer at every index level.** At `full` the project's [`Table`] answers a lookup
//! directly. Below it, a whole-word search names the files that mention the name — narrowed by the
//! full-text index at `light`, a walk at `none` — and only those files are parsed into a table of
//! the same shape. Slower, same answer (`_docs/wip/indexing.md`).
//!
//! A request is interruptible through its [`Arc<AtomicBool>`], checked between files. The worker
//! sets the flag when it finishes, so the coordinator reaps a finished request by reading it.

pub mod files;
pub mod lookup;
pub mod references;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;

use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::{NavId, PaneId};
use kubiq_proto::messages::Message;
use kubiq_proto::nav::KindHint;

use crate::index::symbols::Table;
use crate::index::text;

/// The most definitions one lookup answers.
pub const MAX_DEFINITIONS: usize = 50;
/// The most occurrences one references search answers. Past it the reply is `truncated`.
pub const MAX_REFERENCES: usize = 5_000;
/// The most definitions one symbol list answers.
pub const MAX_SYMBOLS: usize = 200;
/// The most files a lookup below `full` parses for one name.
pub const MAX_PARSED: usize = 2_000;
/// The most occurrences held in one `ReferencesBatch` before it is sent.
pub const BATCH_HITS: usize = 256;

/// The threads that answer the nav family.
pub struct Nav {
    lookups: flume::Sender<Job>,
    references: flume::Sender<Job>,
}

impl Nav {
    /// Start both workers. They end when the coordinator that holds this drops it.
    pub fn start() -> Self {
        Self {
            lookups: spawn("kubiq-nav"),
            references: spawn("kubiq-nav-refs"),
        }
    }

    /// Queue a request on the thread that answers its kind. Never blocks.
    pub fn submit(&self, job: Job) {
        let queue = match job.request {
            Request::References { .. } => &self.references,
            Request::Definition { .. } | Request::Symbols { .. } => &self.lookups,
        };
        if queue.send(job).is_err() {
            tracing::error!("a nav thread has gone; a request was dropped");
        }
    }
}

fn spawn(name: &str) -> flume::Sender<Job> {
    let (jobs, queue) = flume::unbounded::<Job>();
    thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            while let Ok(job) = queue.recv() {
                run(&job);
            }
        })
        .expect("a nav thread");
    jobs
}

/// One request, addressed, with everything the worker needs to answer it off the coordinator.
pub struct Job {
    pub pane_id: PaneId,
    pub nav_id: NavId,
    /// The project's folder.
    pub root: PathBuf,
    /// Application-wide and per-project excludes, already merged by the coordinator.
    pub excludes: Vec<String>,
    /// The project's full-text index, when it keeps one. Narrows the whole-word search.
    pub index: Option<text::Reader>,
    /// The project's symbol table, at the `full` level once it is built.
    pub table: Option<Arc<RwLock<Table>>>,
    pub cancel: Arc<AtomicBool>,
    pub reply_to: Mailbox,
    pub request: Request,
}

/// What a [`Job`] asks.
#[derive(Clone, Debug)]
pub enum Request {
    Definition {
        /// The project-relative file the gesture is in.
        path: String,
        name: String,
        kind_hint: KindHint,
        receiver: Option<String>,
        qualifier: Option<String>,
    },
    References {
        name: String,
        text_matches: bool,
    },
    Symbols {
        query: String,
    },
}

impl Job {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// The answer to a request that cannot be served: an empty list, or a finished search. The nav
/// family has no error variant, and "nothing found" is what a request about an unknown project is.
pub fn empty_answer(pane_id: PaneId, nav_id: NavId, request: &Request) -> Message {
    match request {
        Request::Definition { .. } => Message::DefinitionsFound {
            pane_id,
            nav_id,
            candidates: Vec::new(),
        },
        Request::References { .. } => Message::ReferencesFinished {
            pane_id,
            nav_id,
            truncated: false,
        },
        Request::Symbols { .. } => Message::SymbolsListed {
            pane_id,
            nav_id,
            symbols: Vec::new(),
        },
    }
}

/// Answer one request. A cancelled lookup sends nothing; a cancelled references search still
/// sends its `ReferencesFinished`.
pub fn run(job: &Job) {
    let started = std::time::Instant::now();
    // Lengths and counts, never names: a symbol name is the user's code.
    let kind = match &job.request {
        Request::Definition {
            path,
            name,
            kind_hint,
            receiver,
            qualifier,
        } => {
            let candidates = lookup::definitions(
                job,
                path,
                name,
                *kind_hint,
                receiver.as_deref(),
                qualifier.as_deref(),
            );
            if !job.cancelled() {
                job.reply_to.send(Message::DefinitionsFound {
                    pane_id: job.pane_id,
                    nav_id: job.nav_id,
                    candidates,
                });
            }
            "definition"
        }
        Request::Symbols { query } => {
            let symbols = lookup::symbols(job, query);
            if !job.cancelled() {
                job.reply_to.send(Message::SymbolsListed {
                    pane_id: job.pane_id,
                    nav_id: job.nav_id,
                    symbols,
                });
            }
            "symbols"
        }
        Request::References { name, text_matches } => {
            references::run(job, name, *text_matches);
            "references"
        }
    };
    tracing::debug!(
        nav = %job.nav_id,
        kind,
        indexed = job.table.is_some(),
        elapsed_ms = started.elapsed().as_millis(),
        "nav request answered"
    );
    // The flag now also means "this request is over", as a search's does.
    job.cancel.store(true, Ordering::Relaxed);
}
