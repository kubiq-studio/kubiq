//! Work with a time limit, on a thread of its own.

use std::panic::AssertUnwindSafe;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// The stack of a worker. The engines recurse over the graph.
const STACK: usize = 16 * 1024 * 1024;

/// Why there is no answer.
#[derive(Debug, PartialEq)]
pub enum Stopped {
    Late,
    Panicked,
    NotStarted(String),
}

/// Run `work` and wait for at most `limit`. A panic becomes an error. Work that does not stop keeps
/// its thread, but the caller goes on. **It does not limit the memory**, so the caller refuses each
/// number that sets an allocation first.
pub fn within<T: Send + 'static>(
    name: &str,
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Stopped> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name(format!("figure-{name}"))
        .stack_size(STACK)
        .spawn(move || {
            let _ = tx.send(std::panic::catch_unwind(AssertUnwindSafe(work)));
        })
        .map_err(|error| Stopped::NotStarted(error.to_string()))?;
    match rx.recv_timeout(limit) {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => Err(Stopped::Panicked),
        Err(RecvTimeoutError::Timeout) => Err(Stopped::Late),
    }
}
