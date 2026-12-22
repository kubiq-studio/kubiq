//! Changes that run one after the other, off the coordinator's thread, for each project.
//!
//! A change of a `tasksrc.toml` waits for the gate of its project, and a pass can hold the gate
//! while a provider answers. The coordinator carries keystrokes, so it must not wait there. The
//! user's changes keep their order on the [`Line`], and a question that comes after a change waits
//! for its [`Turn`].
//!
//! Each file has its own gate and its own line, so a provider that does not answer stops the
//! changes of one project only.

use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

type Job = Box<dyn FnOnce() + Send>;

/// The gate and the line of every project. The poll and both message families share one.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<HashMap<PathBuf, Own>>>);

/// What one project has for itself.
#[derive(Clone, Default)]
pub struct Own {
    /// Held across every read-modify-write of the project's `tasksrc.toml`. A pass holds it while
    /// it pushes, so nothing on the coordinator's thread takes it.
    pub gate: Arc<Mutex<()>>,
    pub line: Line,
}

impl Lines {
    /// The gate and the line of a `tasksrc.toml`. They belong to the file, because that is what two
    /// writers would break.
    pub fn of(&self, file: &Path) -> Own {
        let mut held = held(&self.0);
        if let Some(own) = held.get(file) {
            return own.clone();
        }
        held.entry(file.to_path_buf()).or_default().clone()
    }
}

/// The changes that wait. A thread runs them, and it ends when there is none.
#[derive(Clone, Default)]
pub struct Line(Arc<Mutex<Queue>>);

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    running: bool,
}

/// The end of every change that was on the line before it.
#[derive(Clone)]
pub struct Turn(flume::Receiver<()>);

impl Line {
    pub fn push(&self, job: impl FnOnce() + Send + 'static) {
        let mut queue = held(&self.0);
        queue.jobs.push_back(Box::new(job));
        if std::mem::replace(&mut queue.running, true) {
            return;
        }
        drop(queue);
        let line = self.clone();
        let started = std::thread::Builder::new()
            .name("providers-changes".to_string())
            .spawn(move || line.run());
        if let Err(error) = started {
            // With no thread the change is made here. It must not be lost.
            tracing::error!("the line of the project providers did not start: {error}");
            self.run();
        }
    }

    fn run(&self) {
        loop {
            let mut queue = held(&self.0);
            let Some(job) = queue.jobs.pop_front() else {
                queue.running = false;
                return;
            };
            drop(queue);
            // One change that fails must not lose the ones after it.
            if catch_unwind(AssertUnwindSafe(job)).is_err() {
                tracing::error!("a change of the project providers failed");
            }
        }
    }

    pub fn turn(&self) -> Turn {
        let (done, wait) = flume::bounded::<()>(1);
        if held(&self.0).running {
            self.push(move || drop(done));
        }
        Turn(wait)
    }
}

impl Turn {
    /// Wait for the changes that came before. Never on the coordinator's thread.
    pub fn wait(&self) {
        let _ = self.0.recv();
    }
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|held| held.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_keep_their_order_and_one_that_fails_loses_no_other() {
        let line = Line::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (open, wait) = flume::bounded::<()>(1);
        line.push(move || {
            let _ = wait.recv();
        });
        line.push(|| panic!("one change"));
        for at in 0..3 {
            let seen = seen.clone();
            line.push(move || seen.lock().unwrap().push(at));
        }
        let turn = line.turn();
        assert!(seen.lock().unwrap().is_empty());
        open.send(()).unwrap();
        turn.wait();
        assert_eq!(*seen.lock().unwrap(), [0, 1, 2]);
    }

    #[test]
    fn a_project_does_not_wait_for_another_one() {
        let lines = Lines::default();
        let (stuck, free) = (lines.of(Path::new("a")), lines.of(Path::new("b")));
        let (open, wait) = flume::bounded::<()>(1);
        stuck.line.push(move || {
            let _ = wait.recv();
        });
        let _held = stuck.gate.lock().unwrap();
        assert!(lines.of(Path::new("a")).gate.try_lock().is_err());
        assert!(free.gate.try_lock().is_ok());
        let (done, seen) = flume::bounded::<()>(1);
        free.line.push(move || done.send(()).unwrap());
        seen.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        open.send(()).unwrap();
    }
}
