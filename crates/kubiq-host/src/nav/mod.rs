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
//! the same shape. Slower, same answer (`_docs/tech/indexing.md`).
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
/// The most occurrences one file adds to a references search, as content search's own per-file
/// ceiling. Past it the reply is `truncated`.
pub const MAX_FILE_HITS: usize = 1_000;
/// The most definitions one symbol list answers.
pub const MAX_SYMBOLS: usize = 200;
/// The most files a lookup below `full` parses for one name. Counted after the whole-word check,
/// in path order. Past it the reply is `partial`.
pub const MAX_PARSED: usize = 2_000;
/// The most occurrences held in one `ReferencesBatch` before it is sent.
pub const BATCH_HITS: usize = 256;
/// The most text, in bytes of paths and lines, held in one `ReferencesBatch` before it is sent.
pub const BATCH_BYTES: usize = 256 * 1024;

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
                if job.cancelled() {
                    // Cancelled or superseded while it queued: nothing is owed but the close a
                    // references search always gets.
                    if matches!(job.request, Request::References { .. }) {
                        job.reply_to
                            .send(empty_answer(job.pane_id, job.nav_id, &job.request));
                    }
                    continue;
                }
                // A parser that panics on one file must not take the thread, and every request
                // already queued behind it, with it. The window still gets its answer: empty.
                let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job)));
                if answered.is_err() {
                    tracing::error!(nav = %job.nav_id, "a nav request panicked; answering empty");
                    job.reply_to
                        .send(empty_answer(job.pane_id, job.nav_id, &job.request));
                    job.cancel.store(true, Ordering::Relaxed);
                }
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

/// What a request needs to know about its project, resolved on the coordinator: the folder, the
/// merged excludes, and the index and symbol table where the project keeps them. The window's
/// requests and an agent's `kubiq-nav` calls resolve it the same way.
pub struct Scope {
    pub root: PathBuf,
    pub excludes: Vec<String>,
    pub index: Option<text::Reader>,
    pub table: Option<Arc<RwLock<Table>>>,
}

impl Scope {
    /// The job for `request`, addressed to the window that asked.
    pub fn job(
        self,
        pane_id: PaneId,
        nav_id: NavId,
        cancel: Arc<AtomicBool>,
        reply_to: Mailbox,
        request: Request,
    ) -> Job {
        Job {
            pane_id,
            nav_id,
            root: self.root,
            excludes: self.excludes,
            index: self.index,
            table: self.table,
            cancel,
            reply_to,
            request,
        }
    }

    /// The job for a caller that reads the answer itself on its own thread rather than from the
    /// bus: an agent's MCP call. It names no pane and mails nowhere.
    pub fn detached(self, request: Request) -> Job {
        self.job(
            PaneId::generate(),
            NavId::generate(),
            Arc::new(AtomicBool::new(false)),
            Mailbox::nowhere(),
            request,
        )
    }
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
            partial: false,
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
            partial: false,
        },
    }
}

/// A name as the search looks for it. The interface sends a PHP variable without its `$`; one that
/// carries it anyway is the same name, and a whole-word search for `$x` would find nothing.
pub fn bare(name: &str) -> &str {
    name.strip_prefix('$').unwrap_or(name)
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
            let (candidates, partial) = lookup::definitions(
                job,
                path,
                bare(name),
                *kind_hint,
                receiver.as_deref(),
                qualifier.as_deref(),
            );
            if !job.cancelled() {
                job.reply_to.send(Message::DefinitionsFound {
                    pane_id: job.pane_id,
                    nav_id: job.nav_id,
                    candidates,
                    partial,
                });
            }
            "definition"
        }
        Request::Symbols { query } => {
            let (symbols, partial) = lookup::symbols(job, query);
            if !job.cancelled() {
                job.reply_to.send(Message::SymbolsListed {
                    pane_id: job.pane_id,
                    nav_id: job.nav_id,
                    symbols,
                    partial,
                });
            }
            "symbols"
        }
        Request::References { name, text_matches } => {
            references::run(job, bare(name), *text_matches);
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
