//! Who may touch the files that the agents keep beside their conversations: the figures
//! (`crate::figures`) and the canvases (`crate::canvas`), both under `sessions/<agent id>/`.
//!
//! - **One thread at a time has the files of an agent** ([`Files`]), so two calls that read, change
//!   and write cannot lose a change.
//! - **The coordinator never waits.** It hands its disk work to one worker, which does it in order
//!   ([`Shelf::later`]). It calls neither [`Shelf::take`] nor anything that does.
//! - **A deleted conversation stays deleted.** A call in flight must ask [`Shelf::is_gone`] after a
//!   write, and take the directory away again.
//!
//! The lock in here is never held over disk work, and nobody takes another lock while holding it.

use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::Duration;

type Work = Box<dyn FnOnce() + Send>;

pub struct Shelf {
    held: Mutex<Held>,
    /// Somebody gave the files of an agent back.
    free: Condvar,
    work: mpsc::Sender<Work>,
}

#[derive(Default)]
struct Held {
    /// The agents whose files somebody has.
    busy: HashSet<String>,
    /// The keys that are worth nothing now: a conversation that the user deleted, and a background
    /// agent that ended.
    gone: HashSet<String>,
    /// The conversations that a fork's copy reads from.
    copied: Vec<String>,
}

/// The right to read and write the files of one agent, until it is dropped.
pub struct Files {
    shelf: Arc<Shelf>,
    pub agent: String,
}

impl Drop for Files {
    fn drop(&mut self) {
        self.shelf.lock().busy.remove(&self.agent);
        self.shelf.free.notify_all();
    }
}

impl Shelf {
    pub fn new() -> Arc<Self> {
        let (work, jobs) = mpsc::channel::<Work>();
        std::thread::Builder::new()
            .name("kubiq-agent-files".to_string())
            .spawn(move || jobs.into_iter().for_each(|job| job()))
            .expect("the thread that writes the files of agents");
        Arc::new(Self {
            held: Mutex::default(),
            free: Condvar::new(),
            work,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Do disk work on the worker. This is the only way for the coordinator to do any.
    pub fn later(&self, work: impl FnOnce() + Send + 'static) {
        if self.work.send(Box::new(work)).is_err() {
            tracing::error!("the thread that writes the files of agents is gone: a change is lost");
        }
    }

    /// Wait until the worker did what it has, for `bound` at most. For the end of the host.
    pub fn flush(&self, bound: Duration) {
        let (done, wait) = mpsc::channel();
        self.later(move || {
            let _ = done.send(());
        });
        if wait.recv_timeout(bound).is_err() {
            tracing::warn!("not all files of the agents were written before the host stopped");
        }
    }

    /// Take the files of an agent. It waits for whoever has them, so the coordinator must not call
    /// it.
    pub fn take(self: &Arc<Self>, agent: &str) -> Files {
        let mut held = self.lock();
        while held.busy.contains(agent) {
            held = self.free.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        self.reserve(&mut held, agent)
    }

    fn reserve(self: &Arc<Self>, held: &mut Held, agent: &str) -> Files {
        held.busy.insert(agent.to_string());
        Files {
            shelf: self.clone(),
            agent: agent.to_string(),
        }
    }

    pub fn is_gone(&self, key: &str) -> bool {
        self.lock().gone.contains(key)
    }

    /// From now on `key` is worth nothing.
    pub fn retire(&self, key: &str) {
        self.lock().gone.insert(key.to_string());
    }

    /// The user deleted this conversation. `remove` takes its directory away: at once, or after a
    /// fork's copy has read it.
    pub fn forget(&self, agent: &str, remove: impl FnOnce() + Send + 'static) {
        let mut held = self.lock();
        held.gone.insert(agent.to_string());
        let copied = held.copied.iter().any(|it| it == agent);
        drop(held);
        if copied {
            self.later(remove);
        } else {
            remove();
        }
    }

    /// Copy files of `from` for its fork `to`, on the worker. The files of the fork are taken here,
    /// so whoever reads or adds one waits until the copy is complete.
    pub fn copy(
        self: &Arc<Self>,
        from: &str,
        to: &str,
        copy: impl FnOnce(&Files) + Send + 'static,
    ) {
        let files = {
            let mut held = self.lock();
            held.copied.push(from.to_string());
            self.reserve(&mut held, to)
        };
        let shelf = self.clone();
        let from = from.to_string();
        self.later(move || {
            copy(&files);
            let mut held = shelf.lock();
            if let Some(at) = held.copied.iter().position(|it| *it == from) {
                held.copied.remove(at);
            }
            // `files` gives itself back, which takes the lock.
            drop(held);
        });
    }
}
