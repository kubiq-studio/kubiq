//! One session per (project, connection): a worker thread holding one open [`ObjectStore`] and a
//! queue of jobs.
//!
//! Every driver call blocks, so none runs on the coordinator's thread. A session connects lazily
//! on its first job, reconnects once when a job fails with a lost connection, and ends on its own
//! once idle for [`IDLE`]. Every job answers through the mailbox that came with it.
//!
//! **The read-only gate** is here, before the driver: on a read-only connection `put`, `delete`,
//! `copy` and `mkdir` fail with [`StoreError::ReadOnly`]. A driver without `Caps::write` gets
//! `Unsupported` for them, and one without `Caps::presign` for a presign. The trait only presigns
//! a GET.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::{ProjectId, StoreConnId, StoreTransferId};
use kubiq_proto::messages::Message;
use kubiq_proto::store::{
    ObjRef, READ_MAX, StoreConnection, StoreDest, StoreErrorKind, StoreFailure, StoreHead, StoreOp,
    StoreOutcome, TEMP_DIR,
};
use kubiq_store::{ObjectStore, PutMeta, StoreError};

use super::cred::{self, ConsentSlot, Sources, SshDiag, TokenReach};
use super::registry::Registry;
use super::secrets::StoreSecrets;
use super::store;
use crate::db::SshLookup;
use crate::store::project_dir::ProjectDirs;

/// How long a session stays open with no job.
pub const IDLE: Duration = Duration::from_secs(300);

/// The shortest gap between two progress messages of one transfer.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// What every session shares: where the files are, the drivers, the secrets.
pub struct Shared {
    pub root: PathBuf,
    pub dirs: ProjectDirs,
    pub registry: Arc<Registry>,
    pub secrets: StoreSecrets,
    pub ssh: SshLookup,
    pub tokens: Option<TokenReach>,
    /// The cancel flag of each transfer in flight.
    pub cancels: Mutex<HashMap<StoreTransferId, Arc<AtomicBool>>>,
    pub sessions: Mutex<HashMap<(ProjectId, StoreConnId), Handle>>,
}

/// A session's sending end. Dropping it ends the worker once its queue is done.
pub struct Handle {
    tx: flume::Sender<Work>,
    /// Which worker this is, so an idle worker removes its own entry and not a newer one.
    generation: u64,
}

/// One job, with where to answer.
pub struct Work {
    pub job: Job,
    pub reply: Mailbox,
    /// The folder of the project (or linked workspace) the window shows: where a transfer's file is.
    pub project_path: PathBuf,
    /// The connection as the user selected it for a space. The job runs on no other definition.
    pub pin: Option<Box<StoreConnection>>,
}

pub enum Job {
    Roots,
    List {
        root: String,
        prefix: String,
        cursor: Option<String>,
        request: u64,
    },
    Stat {
        at: ObjRef,
    },
    Get {
        at: ObjRef,
        dest: StoreDest,
        transfer: StoreTransferId,
    },
    Put {
        at: ObjRef,
        src: String,
        transfer: StoreTransferId,
    },
    Delete {
        at: Vec<ObjRef>,
    },
    Copy {
        from: ObjRef,
        to: ObjRef,
    },
    Mkdir {
        at: ObjRef,
    },
    Presign {
        at: ObjRef,
        ttl_secs: u64,
    },
    /// The first `len` bytes of an object, or all of it, into memory for a preview.
    Read {
        at: ObjRef,
        len: Option<u64>,
    },
}

/// A memory sink that refuses to grow past [`READ_MAX`] bytes.
struct Capped(Vec<u8>);

impl Write for Capped {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.len() as u64 + buf.len() as u64 > READ_MAX {
            return Err(io::Error::other(format!(
                "Read too large: more than {READ_MAX} bytes"
            )));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// Queue `work` on the session of `(project, conn)`, starting one when there is none or the
    /// last one went idle.
    pub fn submit(self: &Arc<Self>, project: ProjectId, conn: StoreConnId, work: Work) {
        if let Job::Get { transfer, .. } | Job::Put { transfer, .. } = &work.job {
            lock(&self.cancels).insert(*transfer, Arc::new(AtomicBool::new(false)));
        }
        let mut sessions = lock(&self.sessions);
        let work = match sessions.get(&(project, conn)) {
            Some(handle) => match handle.tx.send(work) {
                Ok(()) => return,
                Err(flume::SendError(work)) => work,
            },
            None => work,
        };
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = flume::unbounded();
        let _ = tx.send(work);
        let shared = self.clone();
        let started = std::thread::Builder::new()
            .name("kubiq-data-session".into())
            .spawn(move || Worker::new(shared, project, conn, generation).run(rx));
        match started {
            Ok(_) => {
                sessions.insert((project, conn), Handle { tx, generation });
            }
            Err(error) => tracing::warn!("an object-store session has no thread: {error}"),
        }
    }

    /// End the session of a connection: an edit, a delete. Jobs already queued still run.
    pub fn close(&self, project: ProjectId, conn: StoreConnId) {
        lock(&self.sessions).remove(&(project, conn));
    }

    /// Stop a transfer; its job answers `Cancelled`.
    pub fn cancel(&self, transfer: StoreTransferId) {
        if let Some(flag) = lock(&self.cancels).get(&transfer) {
            flag.store(true, Ordering::Release);
        }
    }

    /// The resolve inputs for one open.
    fn sources<'a>(&'a self, project: ProjectId, consent: &'a ConsentSlot) -> Sources<'a> {
        Sources {
            project,
            secrets: &self.secrets,
            ssh: &self.ssh,
            config_root: &self.root,
            tokens: self.tokens.as_ref(),
            consent,
        }
    }

    /// Open `conn` with `parts` in place of the sealed ones when given: resolve the credential,
    /// run the driver's factory, and explain a failed SFTP login.
    pub fn open(
        &self,
        project: ProjectId,
        conn: &StoreConnection,
        parts: Option<kubiq_store::SecretParts>,
        consent: &ConsentSlot,
    ) -> Result<Box<dyn ObjectStore>, StoreFailure> {
        let driver = self.registry.get(&conn.driver).ok_or_else(|| {
            StoreFailure::new(
                StoreErrorKind::Unavailable,
                format!("this host has no driver `{}`", conn.driver),
            )
        })?;
        let missing = driver.spec.missing(&conn.params);
        if !missing.is_empty() {
            return Err(StoreFailure::new(
                StoreErrorKind::Config,
                format!("missing: {}", missing.join(", ")),
            ));
        }
        let (credential, diag) =
            cred::resolve(&self.sources(project, consent), &driver.spec, conn, parts)?;
        (driver.factory)(&conn.params, credential)
            .map_err(|error| failure(explain(diag.as_ref(), error), consent))
    }
}

fn explain(diag: Option<&SshDiag>, error: StoreError) -> StoreError {
    match diag {
        Some(diag) if matches!(error, StoreError::Connect(_) | StoreError::Other(_)) => {
            diag.explain(error)
        }
        _ => error,
    }
}

/// A driver error as the interface is told it, with the consent URL a token source met.
pub fn failure(error: StoreError, consent: &ConsentSlot) -> StoreFailure {
    let mut failure = StoreFailure::from(error);
    if let Some(url) = lock(consent).take() {
        failure.kind = StoreErrorKind::NeedsConsent;
        failure.consent_url = Some(url);
    }
    failure
}

/// Whether an error means the connection is gone and a new one may succeed.
fn lost(error: &StoreError) -> bool {
    match error {
        StoreError::Connect(_) => true,
        StoreError::Other(text) => {
            let text = text.to_ascii_lowercase();
            text.contains("broken pipe")
                || text.contains("connection reset")
                || text.contains("unexpected eof")
        }
        _ => false,
    }
}

/// Is this the same connection to the same place, with the same credential? The access of the agents is
/// checked at each call.
pub(super) fn same(a: &StoreConnection, b: &StoreConnection) -> bool {
    let plain = |conn: &StoreConnection| StoreConnection {
        agent: Default::default(),
        ..conn.clone()
    };
    plain(a) == plain(b)
}

struct Worker {
    shared: Arc<Shared>,
    project: ProjectId,
    id: StoreConnId,
    generation: u64,
    conn: Option<StoreConnection>,
    store: Option<Box<dyn ObjectStore>>,
    consent: ConsentSlot,
    /// [`Work::pin`] of the job that runs.
    pin: Option<Box<StoreConnection>>,
}

impl Worker {
    fn new(shared: Arc<Shared>, project: ProjectId, id: StoreConnId, generation: u64) -> Self {
        Self {
            shared,
            project,
            id,
            generation,
            conn: None,
            store: None,
            consent: ConsentSlot::default(),
            pin: None,
        }
    }

    fn run(mut self, rx: flume::Receiver<Work>) {
        loop {
            match rx.recv_timeout(IDLE) {
                Ok(work) => self.serve(work),
                Err(flume::RecvTimeoutError::Disconnected) => return,
                Err(flume::RecvTimeoutError::Timeout) => {
                    // Under the map's lock, so no job lands between the check and the removal.
                    let mut sessions = lock(&self.shared.sessions);
                    if !rx.is_empty() {
                        continue;
                    }
                    let key = (self.project, self.id);
                    if sessions
                        .get(&key)
                        .is_some_and(|h| h.generation == self.generation)
                    {
                        sessions.remove(&key);
                    }
                    return;
                }
            }
        }
    }

    /// The connection as saved, read on the first job: a save ends the session, so it is fresh.
    fn conn(&mut self) -> Result<StoreConnection, StoreFailure> {
        let pinned = |conn: &StoreConnection, pin: &Option<Box<StoreConnection>>| {
            pin.as_ref().is_none_or(|pin| same(pin, conn))
        };
        if let Some(conn) = self.conn.as_ref().filter(|conn| pinned(conn, &self.pin)) {
            return Ok(conn.clone());
        }
        self.conn = None;
        self.store = None;
        let files = store::Files::of(&self.shared.root, &self.shared.dirs, self.project);
        let list = store::load(&files)
            .map_err(|error| StoreFailure::new(StoreErrorKind::Config, error.to_string()))?;
        let conn = list
            .into_iter()
            .find(|s| s.conn.id == self.id)
            .map(|s| s.conn)
            .filter(|conn| pinned(conn, &self.pin))
            .ok_or_else(|| {
                StoreFailure::new(StoreErrorKind::NotFound, "the connection no longer exists")
            })?;
        self.conn = Some(conn.clone());
        Ok(conn)
    }

    /// Run `act` on the open store, connecting first, and once more on a new connection when the
    /// first attempt lost it.
    fn with_store<T>(
        &mut self,
        mut act: impl FnMut(&mut dyn ObjectStore) -> kubiq_store::Result<T>,
    ) -> Result<T, StoreFailure> {
        let conn = self.conn()?;
        for attempt in 0..2 {
            if self.store.is_none() {
                let opened = self.shared.open(self.project, &conn, None, &self.consent)?;
                self.store = Some(opened);
            }
            let Some(store) = self.store.as_deref_mut() else {
                continue;
            };
            match act(store) {
                Ok(value) => return Ok(value),
                Err(error) if attempt == 0 && lost(&error) => {
                    tracing::info!(conn = %self.id, "the object store connection was lost: {error}");
                    self.store = None;
                }
                Err(error) => return Err(failure(error, &self.consent)),
            }
        }
        Err(StoreFailure::new(
            StoreErrorKind::Connect,
            "the connection was lost",
        ))
    }

    /// The read-only gate and the capability gate, before the driver hears of a change.
    fn gate(&mut self, write: bool, presign: bool) -> Result<(), StoreFailure> {
        let conn = self.conn()?;
        if write && conn.read_only {
            return Err(StoreError::ReadOnly.into());
        }
        let caps = self
            .shared
            .registry
            .get(&conn.driver)
            .map(|d| d.spec.caps)
            .unwrap_or_default();
        if write && !caps.write {
            return Err(StoreError::Unsupported("this driver cannot write".into()).into());
        }
        if presign && !caps.presign {
            return Err(StoreError::Unsupported("this driver cannot sign a URL".into()).into());
        }
        Ok(())
    }

    fn serve(&mut self, work: Work) {
        let Work {
            job,
            reply,
            project_path,
            pin,
        } = work;
        self.pin = pin;
        let project_id = self.project;
        let conn = self.id;
        let done = |op: StoreOp, result| {
            reply.send(Message::StoreDone {
                project_id,
                conn,
                op: Box::new(op),
                result,
            })
        };
        match job {
            Job::Roots => {
                let result = self.with_store(|s| s.roots());
                reply.send(Message::StoreRootsListed {
                    project_id,
                    conn,
                    result,
                });
            }
            Job::List {
                root,
                prefix,
                cursor,
                request,
            } => {
                let result = self.with_store(|s| s.list(&root, &prefix, cursor.as_deref()));
                reply.send(Message::StoreListed {
                    project_id,
                    conn,
                    root,
                    prefix,
                    request,
                    result,
                });
            }
            Job::Stat { at } => {
                let result = self.with_store(|s| s.stat(&at));
                reply.send(Message::StoreStated {
                    project_id,
                    conn,
                    at,
                    result,
                });
            }
            Job::Get { at, dest, transfer } => {
                let result = self.get(&at, &dest, transfer, &project_path, &reply);
                lock(&self.shared.cancels).remove(&transfer);
                done(StoreOp::Get { at, transfer }, result);
            }
            Job::Put { at, src, transfer } => {
                let result = self
                    .gate(true, false)
                    .and_then(|()| self.put(&at, &src, transfer, &project_path, &reply));
                lock(&self.shared.cancels).remove(&transfer);
                done(StoreOp::Put { at, transfer }, result);
            }
            Job::Delete { at } => {
                let result = self.gate(true, false).and_then(|()| {
                    for one in &at {
                        self.with_store(|s| s.delete(one))?;
                    }
                    Ok(StoreOutcome::Done)
                });
                done(StoreOp::Delete { at }, result);
            }
            Job::Copy { from, to } => {
                let result = self
                    .gate(true, false)
                    .and_then(|()| self.with_store(|s| s.copy(&from, &to)))
                    .map(|()| StoreOutcome::Done);
                done(StoreOp::Copy { from, to }, result);
            }
            Job::Mkdir { at } => {
                let result = self
                    .gate(true, false)
                    .and_then(|()| self.with_store(|s| s.mkdir(&at)))
                    .map(|()| StoreOutcome::Done);
                done(StoreOp::Mkdir { at }, result);
            }
            Job::Presign { at, ttl_secs } => {
                let result = self
                    .gate(false, true)
                    .and_then(|()| {
                        self.with_store(|s| s.presign(&at, Duration::from_secs(ttl_secs)))
                    })
                    .and_then(|url| {
                        url.map(StoreOutcome::Url).ok_or_else(|| {
                            StoreError::Unsupported(
                                "this connection's credential cannot sign a URL".into(),
                            )
                            .into()
                        })
                    });
                done(StoreOp::Presign { at }, result);
            }
            Job::Read { at, len } => {
                let result = self.read_head(&at, len);
                reply.send(Message::StoreReadDone {
                    project_id,
                    conn,
                    at,
                    result,
                });
            }
        }
    }

    /// The first `len` bytes of `at`, or all of it, held in memory. More than
    /// [`READ_MAX`] bytes fail.
    fn read_head(&mut self, at: &ObjRef, len: Option<u64>) -> Result<StoreHead, StoreFailure> {
        if len.is_some_and(|len| len > READ_MAX) {
            return Err(StoreFailure::new(
                StoreErrorKind::Unsupported,
                format!("Read too large: more than {READ_MAX} bytes"),
            ));
        }
        let range = len.map(|len| 0..len);
        let bytes = self.with_store(|s| {
            let mut sink = Capped(Vec::new());
            s.read(at, range.clone(), &mut sink)?;
            Ok(sink.0)
        })?;
        Ok(StoreHead {
            truncated: len.is_some_and(|len| bytes.len() as u64 >= len),
            bytes,
        })
    }

    fn flag(&self, transfer: StoreTransferId) -> Arc<AtomicBool> {
        lock(&self.shared.cancels)
            .get(&transfer)
            .cloned()
            .unwrap_or_default()
    }

    /// Download `at` into the project: into a `.part` sibling, renamed over the target at the end,
    /// removed on a failure or a cancel.
    fn get(
        &mut self,
        at: &ObjRef,
        dest: &StoreDest,
        transfer: StoreTransferId,
        project_path: &Path,
        reply: &Mailbox,
    ) -> Result<StoreOutcome, StoreFailure> {
        let rel_path = match dest {
            StoreDest::Project(rel) => rel.clone(),
            StoreDest::Temp => temp_path(project_path, transfer, at)?,
        };
        let target = crate::files::path::resolve_for_create(project_path, &rel_path)
            .map_err(|error| refused(&error))?;
        let part = part_path(&target);
        let total = self.with_store(|s| s.stat(at)).ok().map(|m| m.size);
        let cancel = self.flag(transfer);
        let progress = Progress::new(reply.clone(), self.project, transfer, total);
        let result = self.with_store(|s| {
            let file = File::create(&part)
                .map_err(|e| StoreError::Other(format!("{}: {e}", part.display())))?;
            let mut sink = Counting {
                inner: file,
                cancel: cancel.clone(),
                progress: &progress,
            };
            let read = s.read(at, None, &mut sink);
            if cancel.load(Ordering::Acquire) {
                return Err(StoreError::Cancelled);
            }
            let bytes = read?;
            sink.inner
                .flush()
                .map_err(|e| StoreError::Other(e.to_string()))?;
            Ok(bytes)
        });
        match result {
            Ok(bytes) => {
                std::fs::rename(&part, &target).map_err(|e| {
                    let _ = std::fs::remove_file(&part);
                    StoreFailure::new(StoreErrorKind::Other, format!("{}: {e}", target.display()))
                })?;
                progress.finish(bytes);
                Ok(StoreOutcome::Downloaded { rel_path, bytes })
            }
            Err(error) => {
                let _ = std::fs::remove_file(&part);
                Err(error)
            }
        }
    }

    /// Upload a project file to `at`.
    fn put(
        &mut self,
        at: &ObjRef,
        src: &str,
        transfer: StoreTransferId,
        project_path: &Path,
        reply: &Mailbox,
    ) -> Result<StoreOutcome, StoreFailure> {
        let source = crate::files::path::resolve_for_open(project_path, src)
            .map_err(|error| refused(&error))?;
        let total = std::fs::metadata(&source).ok().map(|m| m.len());
        let cancel = self.flag(transfer);
        let progress = Progress::new(reply.clone(), self.project, transfer, total);
        self.with_store(|s| {
            let file = File::open(&source).map_err(|e| StoreError::Other(format!("{src}: {e}")))?;
            let mut reader = Counting {
                inner: file,
                cancel: cancel.clone(),
                progress: &progress,
            };
            let wrote = s.write(at, &mut reader, total, &PutMeta::default());
            if cancel.load(Ordering::Acquire) {
                return Err(StoreError::Cancelled);
            }
            wrote
        })?;
        progress.finish(total.unwrap_or(0));
        Ok(StoreOutcome::Done)
    }
}

fn refused(error: &kubiq_proto::files::FileError) -> StoreFailure {
    StoreFailure::new(StoreErrorKind::Config, format!("{error:?}"))
}

fn part_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".kubiq-part");
    target.with_file_name(name)
}

/// The project-relative path of a temporary copy: `.kubiq-tmp/<transfer>/<name>`, the folder
/// made to ignore itself first.
fn temp_path(
    project_path: &Path,
    transfer: StoreTransferId,
    at: &ObjRef,
) -> Result<String, StoreFailure> {
    let name = at.name();
    let name = if name.is_empty() || name == "." || name == ".." {
        "object"
    } else {
        name
    };
    let dir = project_path.join(TEMP_DIR);
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(".gitignore"), "*\n"))
        .map_err(|e| StoreFailure::new(StoreErrorKind::Other, format!("{TEMP_DIR}: {e}")))?;
    Ok(format!("{TEMP_DIR}/{transfer}/{name}"))
}

/// A transfer's progress messages, at most one each [`PROGRESS_EVERY`].
struct Progress {
    reply: Mailbox,
    project: ProjectId,
    transfer: StoreTransferId,
    total: Option<u64>,
    state: Mutex<(u64, Option<Instant>)>,
}

impl Progress {
    fn new(
        reply: Mailbox,
        project: ProjectId,
        transfer: StoreTransferId,
        total: Option<u64>,
    ) -> Self {
        Self {
            reply,
            project,
            transfer,
            total,
            state: Mutex::new((0, None)),
        }
    }

    fn add(&self, bytes: u64) {
        let mut state = lock(&self.state);
        state.0 += bytes;
        if state.1.is_some_and(|at| at.elapsed() < PROGRESS_EVERY) {
            return;
        }
        state.1 = Some(Instant::now());
        self.say(state.0);
    }

    fn finish(&self, done: u64) {
        self.say(done);
    }

    fn say(&self, done: u64) {
        self.reply.send(Message::StoreTransfer {
            project_id: self.project,
            transfer: self.transfer,
            done,
            total: self.total,
        });
    }
}

/// A file that counts what passes, says it as progress, and fails once cancelled.
struct Counting<'a, T> {
    inner: T,
    cancel: Arc<AtomicBool>,
    progress: &'a Progress,
}

impl<T> Counting<'_, T> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            // Not `Interrupted`: `write_all` and `read_exact` retry that one.
            return Err(io::Error::other("cancelled"));
        }
        Ok(())
    }
}

impl<T: Write> Write for Counting<'_, T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        let n = self.inner.write(buf)?;
        self.progress.add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<T: Read> Read for Counting<'_, T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        let n = self.inner.read(buf)?;
        self.progress.add(n as u64);
        Ok(n)
    }
}
