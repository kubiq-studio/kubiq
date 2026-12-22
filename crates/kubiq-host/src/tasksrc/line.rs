//! Changes that run one after the other, off the coordinator's thread.
//!
//! A change of a `tasksrc.toml` waits for the gate, and a pass can hold the gate while a provider
//! answers. The coordinator carries keystrokes, so it must not wait there. The user's changes keep
//! their order on this line, and a question that comes after a change waits for its [`Turn`].

use std::panic::{AssertUnwindSafe, catch_unwind};

type Job = Box<dyn FnOnce() + Send>;

/// One thread, and the changes that wait for it. The thread ends with the last clone.
#[derive(Clone)]
pub struct Line(flume::Sender<Job>);

/// The end of every change that was on the line before it.
#[derive(Clone)]
pub struct Turn(flume::Receiver<()>);

impl Line {
    pub fn start() -> Self {
        let (line, jobs) = flume::unbounded::<Job>();
        let started = std::thread::Builder::new()
            .name("providers-changes".to_string())
            .spawn(move || {
                for job in jobs {
                    // One change that fails must not lose the ones after it.
                    if catch_unwind(AssertUnwindSafe(job)).is_err() {
                        tracing::error!("a change of the project providers failed");
                    }
                }
            });
        if let Err(error) = started {
            tracing::error!("the line of the project providers did not start: {error}");
        }
        Self(line)
    }

    pub fn push(&self, job: impl FnOnce() + Send + 'static) {
        // With no thread the change is made here. It must not be lost.
        if let Err(flume::SendError(job)) = self.0.send(Box::new(job)) {
            job();
        }
    }

    pub fn turn(&self) -> Turn {
        let (done, wait) = flume::bounded::<()>(1);
        self.push(move || drop(done));
        Turn(wait)
    }
}

impl Turn {
    /// Wait for the changes that came before. Never on the coordinator's thread.
    pub fn wait(&self) {
        let _ = self.0.recv();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn changes_keep_their_order_and_one_that_fails_loses_no_other() {
        let line = Line::start();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (open, held) = flume::bounded::<()>(1);
        line.push(move || {
            let _ = held.recv();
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
}
