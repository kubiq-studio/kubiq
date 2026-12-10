//! Share via wormhole: a project file or folder uploaded, end-to-end encrypted, to a Send server
//! (`D261`).
//!
//! [`Shares`] holds every live share. Each one runs on a thread of its own, which packs, encrypts
//! and uploads, and then waits for the expiry. That thread speaks to every window directly
//! through a [`Mailbox`], so the coordinator never waits on a share and never relays its
//! progress. The coordinator and the thread share one [`State`] behind a lock, and the lock is
//! what decides which of the two deletes the remote copy, so it is deleted exactly once.
//!
//! - **`ShareStarted` goes out before the thread starts**, through the same mailbox the thread
//!   speaks through, so no window hears of a share's progress or failure before the share.
//! - **At most [`MAX_RUNNING`] shares pack or upload at one time**, and a path of a project is
//!   shared once at a time. A share past either is refused.
//! - **A folder is always zipped.** The archive is a new file in the platform's temp folder, only
//!   its owner may read it on Unix, and it is deleted when the thread ends. A host that starts
//!   deletes the archives an earlier one left ([`Shares::new`]).
//! - **[`MAX_BYTES`] is checked three times**: on the payload before anything is packed, while
//!   packing (each file is read only up to the length the walk saw), and on the archive before
//!   anything is sent.
//! - **The owner token stays here.** It is in [`State::remote`] and nowhere else: not on the bus,
//!   not on disk. A host that restarts cannot delete what it shared, and the server's expiry does.
//! - **Delete** cancels an upload that is running (the server discards a connection that closes
//!   before the end) and deletes a complete one on the server, on a thread of its own.
//! - **The end of the host** deletes every complete share and waits at most [`SHUTDOWN_WAIT`]
//!   for the server to answer.
//! - **Past its expiry** a share is forgotten here: the thread wakes, marks it gone and says so.
//!
//! **Runtime only.** Nothing here is written to disk but the temporary archive.

pub mod pack;
pub mod send;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::ids::{ProjectId, ShareId};
use kubiq_proto::messages::Message;
use kubiq_proto::share::{MAX_BYTES, ShareInfo, SharePhase, check_options, format_size};

/// How long a delete waits for the server.
pub const DELETE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the end of the host waits for the server to confirm its deletes.
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// The shortest gap between two progress messages of one share: about ten a second.
pub const PROGRESS_GAP: Duration = Duration::from_millis(100);

/// How many shares may pack or upload at one time. A ready share does not count.
pub const MAX_RUNNING: usize = 4;

/// How old a temporary archive must be before a starting host deletes it. Younger ones may belong
/// to another host on this machine that is still uploading.
pub const STALE_ARCHIVE: Duration = Duration::from_secs(60 * 60);

/// Every live share on this host, in start order.
#[derive(Default)]
pub struct Shares {
    live: Vec<Live>,
}

/// One share and the window that started it.
struct Live {
    state: Arc<Mutex<State>>,
    /// The window that started it, or the one that adopted its project since.
    owner: ClientId,
    /// The real path shared, which a second share of the same path is refused by.
    path: PathBuf,
    /// Dropped with this, which wakes the share's thread out of its wait for the expiry.
    _wake: flume::Sender<()>,
}

/// What the coordinator and a share's thread both read and write.
struct State {
    info: ShareInfo,
    server: send::Server,
    /// The share on the server, once the upload is complete. Whoever takes it deletes it.
    remote: Option<send::Remote>,
    /// Set by a delete. The thread stops at its next step and says nothing more.
    cancelled: bool,
    /// Set by the thread when the share failed or expired, and it has said so.
    gone: bool,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shares {
    /// No shares, and a thread that deletes the temporary archives an earlier host left behind.
    pub fn new() -> Self {
        let swept = std::thread::Builder::new()
            .name("kubiq-share-sweep".into())
            .spawn(|| {
                let swept = pack::sweep_stale(&std::env::temp_dir(), STALE_ARCHIVE);
                if swept > 0 {
                    tracing::info!("{swept} stale share archive(s) deleted");
                }
            });
        if let Err(error) = swept {
            tracing::warn!("the stale share archives were not swept: {error}");
        }
        Self::default()
    }

    /// Every live share.
    pub fn list(&mut self) -> Vec<ShareInfo> {
        self.prune();
        self.live
            .iter()
            .map(|live| lock(&live.state).info.clone())
            .collect()
    }

    /// Start a share of `rel_path` under `root`, and its thread. `everyone` hears
    /// [`Message::ShareStarted`] before the thread starts, and then whatever the thread says. The
    /// error is the reason for a refusal: nothing was said and nothing started.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        owner: ClientId,
        project_id: ProjectId,
        root: &Path,
        rel_path: &str,
        downloads: u32,
        expiry_secs: u32,
        zip: bool,
        server: &str,
        everyone: Mailbox,
    ) -> Result<ShareId, String> {
        check_options(downloads, expiry_secs)?;
        let server = send::Server::parse(server)?;
        self.prune();
        let running = self
            .live
            .iter()
            .filter(|live| lock(&live.state).info.phase != SharePhase::Ready)
            .count();
        if running >= MAX_RUNNING {
            return Err(format!(
                "{MAX_RUNNING} shares are uploading; wait for one to finish"
            ));
        }
        let path = pack::resolve(root, rel_path)?;
        let is_dir = pack::is_dir(&path, rel_path)?;
        if !is_dir {
            let len = std::fs::symlink_metadata(&path)
                .map_err(|e| format!("{rel_path} {}", pack::plain(&e)))?
                .len();
            check_size(len)?;
        }
        let duplicate = self
            .live
            .iter()
            .any(|live| live.path == path && lock(&live.state).info.project_id == project_id);
        if duplicate {
            return Err(format!(
                "{rel_path} is shared already; delete that share first"
            ));
        }
        let info = ShareInfo {
            id: ShareId::generate(),
            project_id,
            rel_path: rel_path.to_string(),
            url: None,
            phase: if zip || is_dir {
                SharePhase::Compressing
            } else {
                SharePhase::Sending
            },
            downloads,
            expiry_secs,
            zip: zip || is_dir,
            expires_at: None,
        };
        let state = Arc::new(Mutex::new(State {
            info: info.clone(),
            server,
            remote: None,
            cancelled: false,
            gone: false,
        }));
        let (wake, woken) = flume::bounded(1);
        let job = Job {
            state: state.clone(),
            woken,
            path: path.clone(),
            everyone: everyone.clone(),
        };
        // Said before the thread exists, so it is first on every window's queue.
        everyone.send(Message::ShareStarted {
            share: info.clone(),
        });
        if let Err(error) = std::thread::Builder::new()
            .name(format!("kubiq-share-{}", info.id))
            .spawn(move || job.run())
        {
            tracing::warn!("share {} could not start: {error}", info.id);
            everyone.send(Message::ShareFailed {
                project_id,
                rel_path: rel_path.to_string(),
                share_id: Some(info.id),
                reason: "the share could not start".to_string(),
            });
            return Ok(info.id);
        }
        tracing::info!("share {} started", info.id);
        self.live.push(Live {
            state,
            owner,
            path,
            _wake: wake,
        });
        Ok(info.id)
    }

    /// Delete every share `which` names. A running upload is cancelled, and a complete one is
    /// deleted on the server by a thread of its own. Answers the shares deleted, for the
    /// coordinator to announce.
    pub fn delete_where(
        &mut self,
        which: impl Fn(&ShareInfo, ClientId) -> bool,
    ) -> Vec<(ProjectId, ShareId)> {
        self.remove(which).0
    }

    /// Delete every share, as the host ends: wait at most [`SHUTDOWN_WAIT`] for the server.
    pub fn shutdown(&mut self) {
        let (_, deletes) = self.remove(|_, _| true);
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while Instant::now() < deadline && !deletes.iter().all(JoinHandle::is_finished) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Give every share `which` names to `owner`: a project moved between windows.
    pub fn adopt(&mut self, owner: ClientId, which: impl Fn(&ShareInfo) -> bool) {
        for live in &mut self.live {
            if which(&lock(&live.state).info) {
                live.owner = owner;
            }
        }
    }

    fn remove(
        &mut self,
        which: impl Fn(&ShareInfo, ClientId) -> bool,
    ) -> (Vec<(ProjectId, ShareId)>, Vec<JoinHandle<()>>) {
        self.prune();
        let mut deleted = Vec::new();
        let mut deletes = Vec::new();
        self.live.retain(|live| {
            let mut state = lock(&live.state);
            if !which(&state.info, live.owner) {
                return true;
            }
            state.cancelled = true;
            deleted.push((state.info.project_id, state.info.id));
            if let Some(remote) = state.remote.take() {
                let server = state.server.clone();
                let id = state.info.id;
                let spawned = std::thread::Builder::new()
                    .name(format!("kubiq-share-delete-{id}"))
                    .spawn(move || delete_remote(&server, &remote, id));
                match spawned {
                    Ok(handle) => deletes.push(handle),
                    Err(error) => tracing::warn!("share {id} was not deleted remotely: {error}"),
                }
            }
            false
        });
        (deleted, deletes)
    }

    /// Forget the shares whose thread already said they are gone.
    fn prune(&mut self) {
        self.live.retain(|live| !lock(&live.state).gone);
    }
}

/// Delete a share on the server, and log how it went. The server's expiry is the fallback.
fn delete_remote(server: &send::Server, remote: &send::Remote, id: ShareId) {
    match send::delete(server, remote, DELETE_TIMEOUT) {
        Ok(()) => tracing::info!("share {id} deleted on the server"),
        Err(error) => tracing::warn!("share {id} was not deleted on the server: {error}"),
    }
}

/// Whether a payload of `bytes` may be shared. The error is the reason, for the user, with sizes
/// written the way the share dialog writes them.
pub fn check_size(bytes: u64) -> Result<(), String> {
    if bytes <= MAX_BYTES {
        return Ok(());
    }
    Err(format!(
        "the payload is {}, and the limit is {}M",
        format_size(bytes),
        MAX_BYTES / (1024 * 1024)
    ))
}

/// Count what sharing `rel_path` would send, and answer the asker. On a thread of its own, since
/// a large folder is slow to walk.
pub fn summarize_job(root: PathBuf, project_id: ProjectId, rel_path: String, asker: Mailbox) {
    let spawned = std::thread::Builder::new()
        .name("kubiq-share-summary".into())
        .spawn(move || {
            let answer = pack::resolve(&root, &rel_path)
                .and_then(|path| pack::summarize(&path, &rel_path, MAX_BYTES));
            asker.send(match answer {
                Ok(summary) => Message::ShareSummarized {
                    project_id,
                    rel_path,
                    files: summary.files,
                    folders: summary.folders,
                    bytes: summary.bytes,
                    is_dir: summary.is_dir,
                },
                Err(reason) => Message::ShareFailed {
                    project_id,
                    rel_path,
                    share_id: None,
                    reason,
                },
            });
        });
    if let Err(error) = spawned {
        tracing::warn!("a share summary could not start: {error}");
    }
}

/// Lets a progress message through at most once a [`PROGRESS_GAP`], and always at the end.
#[derive(Default)]
pub struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    pub fn due(&mut self, done: u64, total: u64) -> bool {
        let now = Instant::now();
        let due = done >= total
            || self
                .last
                .is_none_or(|last| now.duration_since(last) >= PROGRESS_GAP);
        if due {
            self.last = Some(now);
        }
        due
    }
}

/// One share's thread.
struct Job {
    state: Arc<Mutex<State>>,
    /// Disconnected when the coordinator drops the share.
    woken: flume::Receiver<()>,
    /// The real path, as [`pack::resolve`] answered it.
    path: PathBuf,
    everyone: Mailbox,
}

impl Job {
    fn run(self) {
        let keys = match send::Keys::generate() {
            Ok(keys) => keys,
            Err(reason) => return self.failed(reason),
        };
        let (server, info) = {
            let state = lock(&self.state);
            (state.server.clone(), state.info.clone())
        };
        let outcome = self.transfer(&server, &keys, &info);
        let remote = match outcome {
            Ok(remote) => remote,
            Err(error) => {
                // The server may hold a copy of an upload that broke near its end.
                if let Some(remote) = &error.remote {
                    delete_remote(&server, remote, info.id);
                }
                if !error.cancelled {
                    self.failed(error.reason);
                }
                return;
            }
        };
        let ready = {
            let mut state = lock(&self.state);
            if state.cancelled {
                // Deleted while the server stored the end: the coordinator has said so already,
                // and the copy is this thread's to delete.
                drop(state);
                return delete_remote(&server, &remote, info.id);
            }
            state.info.phase = SharePhase::Ready;
            state.info.url = Some(format!("{}#{}", remote.url, keys.secret_b64()));
            state.info.expires_at =
                Some(chrono::Utc::now() + chrono::Duration::seconds(info.expiry_secs.into()));
            state.remote = Some(remote);
            state.info.clone()
        };
        tracing::info!("share {} is ready", info.id);
        self.everyone.send(Message::ShareReady { share: ready });
        // Wait for the expiry. A disconnect is the coordinator dropping the share, which has
        // deleted it already.
        let expiry = Duration::from_secs(info.expiry_secs.into());
        if let Err(flume::RecvTimeoutError::Timeout) = self.woken.recv_timeout(expiry) {
            let mut state = lock(&self.state);
            if state.cancelled {
                return;
            }
            state.gone = true;
            state.remote = None;
            drop(state);
            tracing::info!("share {} expired", info.id);
            self.everyone.send(Message::ShareDeleted {
                project_id: info.project_id,
                share_id: info.id,
            });
        }
    }

    fn cancelled(&self) -> bool {
        lock(&self.state).cancelled
    }

    /// Pack if needed, then encrypt and upload.
    fn transfer(
        &self,
        server: &send::Server,
        keys: &send::Keys,
        info: &ShareInfo,
    ) -> Result<send::Remote, send::UploadError> {
        let fail = |reason: String| send::UploadError {
            reason,
            cancelled: false,
            remote: None,
        };
        let summary = pack::summarize(&self.path, &info.rel_path, MAX_BYTES).map_err(fail)?;
        check_size(summary.bytes).map_err(fail)?;
        let name = pack::display_name(&self.path, "share");
        // Held to the end of this function, so the file is deleted after every handle on it is
        // closed: Windows refuses to delete an open file.
        let mut archive = None;
        let (source, name, mime) = if info.zip {
            let (temp, file) = pack::TempFile::create(&info.id.to_string()).map_err(fail)?;
            let source = temp.path().to_path_buf();
            archive = Some(temp);
            let mut throttle = Throttle::default();
            let packed = pack::zip_to(&self.path, file, MAX_BYTES, |done| {
                if throttle.due(done, summary.bytes) {
                    self.progress(info, SharePhase::Compressing, done, summary.bytes);
                }
                !self.cancelled()
            });
            match packed {
                Ok(()) => {}
                Err(pack::Stop::Cancelled) => {
                    return Err(send::UploadError {
                        cancelled: true,
                        ..fail("the share was deleted".into())
                    });
                }
                Err(pack::Stop::TooLarge(bytes)) => {
                    return Err(fail(check_size(bytes).unwrap_err()));
                }
                Err(pack::Stop::Failed(reason)) => return Err(fail(reason)),
            }
            (source, format!("{name}.zip"), "application/zip")
        } else {
            (self.path.clone(), name, "application/octet-stream")
        };
        let file = File::open(&source).map_err(|e| fail(format!("{name} {}", pack::plain(&e))))?;
        let len = file
            .metadata()
            .map_err(|e| fail(format!("{name} {}", pack::plain(&e))))?
            .len();
        // The archive of a payload under the limit can still pass it.
        check_size(len).map_err(fail)?;
        lock(&self.state).info.phase = SharePhase::Sending;
        self.progress(info, SharePhase::Sending, 0, len);
        let metadata = serde_json::json!({
            "name": name,
            "size": len,
            "type": mime,
            "manifest": { "files": [{ "name": name, "size": len, "type": mime }] },
        });
        let mut throttle = Throttle::default();
        let sent = send::upload(
            server,
            keys,
            metadata.to_string().as_bytes(),
            info.expiry_secs,
            info.downloads,
            file,
            len,
            &|| self.cancelled(),
            |done| {
                if throttle.due(done, len) {
                    self.progress(info, SharePhase::Sending, done, len);
                }
            },
        );
        drop(archive);
        sent
    }

    fn progress(&self, info: &ShareInfo, phase: SharePhase, done_bytes: u64, total_bytes: u64) {
        self.everyone.send(Message::ShareProgress {
            project_id: info.project_id,
            share_id: info.id,
            phase,
            done_bytes,
            total_bytes,
        });
    }

    /// The share failed: mark it gone and say why. A deleted share says nothing more: the
    /// coordinator has announced it already.
    fn failed(&self, reason: String) {
        let info = {
            let mut state = lock(&self.state);
            if state.cancelled {
                return;
            }
            state.gone = true;
            state.info.clone()
        };
        tracing::warn!("share {} failed: {reason}", info.id);
        self.everyone.send(Message::ShareFailed {
            project_id: info.project_id,
            rel_path: info.rel_path,
            share_id: Some(info.id),
            reason,
        });
    }
}
