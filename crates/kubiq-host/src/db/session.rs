//! One session: a worker thread holding one driver connection and a queue of jobs.
//!
//! Every driver call blocks, so none runs on the coordinator's thread. A session connects lazily on
//! its first job, answers through a [`Mailbox`] addressed to the window that asked, and ends when
//! its sender is dropped — jobs already queued still run, and find their run forgotten (see
//! [`Runs`]), which is how a closed tab's backlog comes to nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kubiq_db::conn::cosmos::{self, CosmosAuth};
use kubiq_db::conn::databricks::{self, DatabricksAuth};
use kubiq_db::conn::{ConnectionConfig, DbKind};
use kubiq_db::driver::{self, CancelHandle, Connection, DocConnection};
use kubiq_db::mssql::MsServer;
use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::db::{DbConnState, DbFailure, DbFailureKind, DbListing, DbNode};
use kubiq_proto::ids::{ConnectionId, DbConnId, DbJobId, DbQueryId, DbSessionId, ProjectId};
use kubiq_proto::messages::Message;

use super::docs::{self, DocLive};
use super::jobs::{self, Job};
use super::kept::{self, Walk};
use super::secrets::Secrets;
use super::store;
use super::tunnel::{self, SshLookup, Tunnel};

/// How a session gets a bearer token of a Kubiq connection for an Azure resource: the connector
/// family's `token_for`, read at dial time. The error is the message the user sees.
pub type TokenLookup = Arc<dyn Fn(ConnectionId, &str) -> Result<String, String> + Send + Sync>;

/// How long a job's cancel waits before it goes out the second time ([`Runs::cancel_job`]).
const REFIRE: Duration = Duration::from_secs(1);

/// What a session knows about where it came from. Everything a job needs that is not the
/// connection itself.
pub struct Origin {
    pub project: ProjectId,
    pub conn: DbConnId,
    /// `None` for the connection's meta session, which serves the tree.
    pub session: Option<DbSessionId>,
    /// The window that asked; every reply goes here.
    pub reply: Mailbox,
    /// The project's folder, against which a relative SQLite path is resolved. Empty when unknown.
    pub project_path: PathBuf,
    /// The project's `db.toml` and its local agent half.
    pub files: store::Files,
    pub secrets: Arc<Secrets>,
    pub runs: Arc<Runs>,
    /// The SSH profiles a connection may tunnel through.
    pub ssh: SshLookup,
    /// Kubiq's config root, where the askpass helper finds a profile's secret.
    pub config_root: PathBuf,
    /// The Kubiq connections' tokens, for a Databricks connection that signs in through one.
    /// `None` on a host without the connector family.
    pub tokens: Option<TokenLookup>,
    /// Set when the [`Session`] handle is dropped — a disconnect, a closed tab, a gone window. A
    /// dial still in flight (a tunnel takes up to 20 s) then ends silently rather than announcing
    /// a `Connected` nobody asked for any more.
    pub closed: Arc<AtomicBool>,
    /// Whether a dial says where the connection stands (`DbConnectionState`). An admin session
    /// says nothing: its dial is not the explorer's connection, and a failed one fails the job,
    /// not the connection.
    pub announce: bool,
    /// The config the last dial used: the password filled in, and an SSH tunnel's local host and
    /// port in place of the server's. A backup or restore tool connects with it
    /// ([`super::utility`]). `None` until the first dial.
    pub dialled: Option<ConnectionConfig>,
    /// The definition this session dialled ([`kept::identity`]), which its listings are kept
    /// under. `None` until the first dial.
    pub identity: Option<String>,
    /// The backend pid of this session as its last Activity round read it (`0`: not read yet).
    /// A window's signal session refuses it ([`Job::Signal`]).
    pub activity_pid: Arc<AtomicI32>,
    /// The SQL Server facts of this session's connection (version, edition), read by the first
    /// advanced-mode job and kept until the next dial. `None` until then, and on other engines.
    pub ms_server: Mutex<Option<MsServer>>,
    /// The linked workspace the window shows, for the bindings (§11). `None`: the main workspace,
    /// whose folder is `project_path`.
    pub workspace: Option<Workspace>,
    /// Set by a dial that put a workspace into the connection's parameters. Such a session serves
    /// that workspace only ([`Session::serves`]).
    pub bound: Arc<AtomicBool>,
    /// The connection as the user selected it for a space. A dial of another one fails, and its error
    /// names no address and no account.
    pub pin: Option<Box<store::StoredConnection>>,
}

/// A linked workspace, as a dial binds it (§11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    /// The workspace's name: what `{workspace}` becomes.
    pub name: String,
    /// The workspace's folder, where git says which branch is checked out.
    pub folder: PathBuf,
    /// The branch the catalogue recorded, when git does not answer.
    pub branch: Option<String>,
}

/// The placeholder a connection parameter holds for the workspace's name.
pub const WORKSPACE_PLACEHOLDER: &str = "{workspace}";
/// The placeholder a connection parameter holds for the branch checked out in the workspace.
pub const BRANCH_PLACEHOLDER: &str = "{branch}";

/// A name made safe for a database parameter: every character that is not an ASCII letter, a
/// digit or `_` becomes `_`. A name that changed also gets `_` and six hex digits of a hash of
/// the original name, so two names do not share a database. `feat_storage` stays as it is, and
/// `feat/storage` becomes `feat_storage_943e49`.
pub fn safe_name(name: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if name.chars().all(safe) {
        return name.to_string();
    }
    let readable: String = name
        .chars()
        .map(|c| if safe(c) { c } else { '_' })
        .collect();
    // FNV-1a, 32 bits: stable across builds and platforms, unlike the std hasher.
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("{readable}_{:06x}", hash >> 8)
}

/// Put the workspace into the parameters that hold a placeholder: the host, the instance, the
/// database, the user and a SQLite file. Both values are made safe first ([`safe_name`]). Answers
/// whether any parameter held one: the opt-in is writing the placeholder.
pub fn bind(config: &mut ConnectionConfig, workspace: &str, branch: &str) -> bool {
    let (workspace, branch) = (safe_name(workspace), safe_name(branch));
    let mut bound = false;
    let mut put = |value: &mut String| {
        if value.contains(WORKSPACE_PLACEHOLDER) || value.contains(BRANCH_PLACEHOLDER) {
            *value = value
                .replace(WORKSPACE_PLACEHOLDER, &workspace)
                .replace(BRANCH_PLACEHOLDER, &branch);
            bound = true;
        }
    };
    for field in [
        &mut config.host,
        &mut config.instance,
        &mut config.database,
        &mut config.user,
    ] {
        if let Some(value) = field.as_mut() {
            put(value);
        }
    }
    if let Some(path) = config.path.as_mut()
        && let Some(text) = path.to_str()
    {
        let mut text = text.to_string();
        put(&mut text);
        *path = PathBuf::from(text);
    }
    bound
}

/// Bind a connection to a workspace: the linked one named, else the main workspace in
/// `project_path`, named `main`. The branch is what git reads in the folder, else the recorded
/// branch, else the workspace's name. On a detached `HEAD` git reads the short commit id, so the
/// binding never takes a recorded branch that is no longer checked out. Answers whether a
/// parameter held a placeholder.
pub fn bind_workspace(
    config: &mut ConnectionConfig,
    workspace: Option<&Workspace>,
    project_path: &Path,
) -> bool {
    let probe = &mut config.clone();
    if !bind(probe, "", "") {
        return false;
    }
    let (name, folder, recorded) = match workspace {
        Some(ws) => (ws.name.as_str(), ws.folder.as_path(), ws.branch.clone()),
        None => ("main", project_path, None),
    };
    let branch = head_branch(folder)
        .or(recorded)
        .unwrap_or_else(|| name.to_string());
    bind(config, name, &branch)
}

/// The branch checked out in a folder, or the short commit id on a detached `HEAD`, when version
/// control is in the build.
#[cfg(feature = "git")]
fn head_branch(folder: &Path) -> Option<String> {
    crate::git::worktree::head_name(folder)
}

#[cfg(not(feature = "git"))]
fn head_branch(_folder: &Path) -> Option<String> {
    None
}

impl Origin {
    pub(super) fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Keep a listing for the tree to open with no connection. A closed session keeps nothing:
    /// its connection was edited or removed.
    pub(super) fn keep(&self, node: &DbNode, listing: &DbListing) {
        if let Some(identity) = self.identity.as_ref().filter(|_| !self.closed()) {
            let listings = [(node.clone(), listing.clone())];
            kept::write(&self.files.structure, self.conn, identity, &listings);
        }
    }

    pub fn say(&self, message: Message) {
        self.reply.send(message);
    }

    fn state(&self, state: DbConnState) {
        if !self.announce {
            return;
        }
        self.say(Message::DbConnectionState {
            project_id: self.project,
            conn: self.conn,
            state,
        });
    }
}

/// The runs in flight, for `DbCancel`. A run is registered when its message arrives — before it
/// has reached the front of its session's queue — so a Stop that beats the run to the connection
/// still stops it; the session arms it with the driver's cancel handle when the statement starts.
///
/// A run that is not in the table is a run that was cancelled or whose session was dropped, and a
/// session finding its run missing treats it as cancelled.
#[derive(Default)]
pub struct Runs {
    table: Mutex<HashMap<DbQueryId, Run>>,
    /// Each maintenance job's run: a job is cancelled by its `DbJobId`, and runs as one statement
    /// under a run id of its own.
    jobs: Mutex<HashMap<DbJobId, (DbSessionId, DbQueryId)>>,
}

struct Run {
    /// The window that started it; `None` for an agent's run, which any window may stop — the
    /// user watching an agent's editor is not the one who started what runs in it.
    client: Option<ClientId>,
    session: DbSessionId,
    handle: Option<Arc<dyn CancelHandle>>,
    cancelled: bool,
}

impl Runs {
    fn table(&self) -> MutexGuard<'_, HashMap<DbQueryId, Run>> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn begin(&self, client: ClientId, session: DbSessionId, query: DbQueryId) {
        self.insert(Some(client), session, query);
    }

    /// An agent's run: `session` is the shared editor's it shows in, or one nobody knows.
    pub fn begin_agent(&self, session: DbSessionId, query: DbQueryId) {
        self.insert(None, session, query);
    }

    fn insert(&self, client: Option<ClientId>, session: DbSessionId, query: DbQueryId) {
        self.table().insert(
            query,
            Run {
                client,
                session,
                handle: None,
                cancelled: false,
            },
        );
    }

    /// Stop an agent's run whatever its session: its caller gave up waiting.
    pub fn cancel_agent(&self, query: DbQueryId) {
        let handle = match self.table().get_mut(&query) {
            Some(run) if run.client.is_none() => {
                run.cancelled = true;
                run.handle.take()
            }
            _ => None,
        };
        fire(handle);
    }

    /// The statement is about to run on a connection whose cancel handle is `handle`. Answers
    /// whether the run has been cancelled already, in which case the statement must not start.
    pub fn arm(&self, query: DbQueryId, handle: Option<Arc<dyn CancelHandle>>) -> bool {
        match self.table().get_mut(&query) {
            Some(run) if !run.cancelled => {
                run.handle = handle;
                false
            }
            _ => true,
        }
    }

    pub fn end(&self, query: DbQueryId) {
        self.table().remove(&query);
    }

    /// Stop one run. Takes the handle out and calls it on a one-off thread: a PostgreSQL cancel
    /// opens a connection of its own.
    pub fn cancel(&self, client: ClientId, session: DbSessionId, query: DbQueryId) {
        let handle = match self.table().get_mut(&query) {
            Some(run)
                if run.session == session && run.client.is_none_or(|owner| owner == client) =>
            {
                run.cancelled = true;
                run.handle.take()
            }
            _ => None,
        };
        fire(handle);
    }

    /// Stop and forget every run of a session: it is being closed.
    pub fn forget_session(&self, client: ClientId, session: DbSessionId) {
        let mut handles = Vec::new();
        self.table().retain(|_, run| {
            if run.client == Some(client) && run.session == session {
                handles.extend(run.handle.take());
                false
            } else {
                true
            }
        });
        for handle in handles {
            fire(Some(handle));
        }
    }

    /// Register a maintenance job, by the window that started it (`None`: an agent's). Answers
    /// the run id the job arms its statement with.
    pub fn begin_job(&self, client: Option<ClientId>, job: DbJobId) -> DbQueryId {
        let (session, query) = (DbSessionId::generate(), DbQueryId::generate());
        self.insert(client, session, query);
        self.jobs().insert(job, (session, query));
        query
    }

    /// Stop a maintenance job. `client` is the window that asks: it may stop its own job and an
    /// agent's. `None` is an agent, which may stop only an agent's job.
    ///
    /// A job that is not armed yet is only marked, and [`Self::arm`] then refuses to start it. An
    /// armed job's cancel goes out on a one-off thread, and only while the job is still in the
    /// table ([`CancelHandle::cancel_if`]): the admin session runs its jobs one after the other on
    /// one backend, and a Stop that lands late must not hit the next job. The cancel goes out a
    /// second time after [`REFIRE`] if the job still runs, because a cancel that arrives between
    /// the arm and the statement reaching the server finds the backend idle and does nothing.
    /// A job that starts between the last check and the server acting on the request can still
    /// be hit. That window is one round trip.
    pub fn cancel_job(self: &Arc<Self>, client: Option<ClientId>, job: DbJobId) {
        let Some((_, query)) = self.jobs().get(&job).copied() else {
            return;
        };
        let handle = match self.table().get_mut(&query) {
            Some(run) if run.client.is_none() || run.client == client => {
                run.cancelled = true;
                run.handle.take()
            }
            _ => None,
        };
        let Some(handle) = handle else {
            return;
        };
        let runs = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("kubiq-db-cancel".into())
            .spawn(move || {
                let still = || {
                    runs.upgrade()
                        .is_some_and(|runs| runs.table().contains_key(&query))
                };
                for round in 0..2 {
                    if round > 0 {
                        std::thread::sleep(REFIRE);
                    }
                    if !still() {
                        return;
                    }
                    if let Err(error) = handle.cancel_if(&still) {
                        tracing::warn!("a database cancel failed: {error}");
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::warn!("a database cancel could not start a thread: {error}");
        }
    }

    /// Whether a run was stopped: cancelled, or no longer in the table. A job that streams data
    /// (an import or an export) asks between chunks.
    pub fn stopped(&self, query: DbQueryId) -> bool {
        self.table().get(&query).is_none_or(|run| run.cancelled)
    }

    /// The job is over, however it ended.
    pub fn end_job(&self, job: DbJobId) {
        if let Some((_, query)) = self.jobs().remove(&job) {
            self.end(query);
        }
    }

    fn jobs(&self) -> MutexGuard<'_, HashMap<DbJobId, (DbSessionId, DbQueryId)>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub fn in_flight(&self) -> usize {
        self.table().len()
    }
}

fn fire(handle: Option<Arc<dyn CancelHandle>>) {
    if let Some(handle) = handle {
        let spawned = std::thread::Builder::new()
            .name("kubiq-db-cancel".into())
            .spawn(move || {
                if let Err(error) = handle.cancel() {
                    tracing::warn!("a database cancel failed: {error}");
                }
            });
        if let Err(error) = spawned {
            tracing::warn!("a database cancel could not start a thread: {error}");
        }
    }
}

/// The handle a [`Db`](super::Db) keeps for a session's worker.
pub struct Session {
    pub conn: DbConnId,
    /// When a job was last queued on it: an agent's session is dropped once idle long enough.
    pub used: Instant,
    jobs: flume::Sender<Job>,
    closed: Arc<AtomicBool>,
    activity_pid: Arc<AtomicI32>,
    /// The jobs queued and not yet ended. A reaper never closes a session with one in flight.
    busy: Arc<AtomicUsize>,
    /// The linked workspace's folder the session was started for. `None`: the main workspace.
    workspace: Option<PathBuf>,
    /// Set once a dial put that workspace into the connection's parameters.
    bound: Arc<AtomicBool>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

impl Session {
    pub fn spawn(origin: Origin) -> Self {
        let (tx, rx) = flume::unbounded();
        let conn = origin.conn;
        let closed = origin.closed.clone();
        let activity_pid = origin.activity_pid.clone();
        let workspace = origin.workspace.as_ref().map(|ws| ws.folder.clone());
        // Bound-ness is known before the first dial: a job queued before then must not reach a
        // session made for another workspace.
        if stored(&origin).is_ok_and(|mut s| bind(&mut s.config, "", "")) {
            origin.bound.store(true, Ordering::Release);
        }
        let bound = origin.bound.clone();
        let busy = Arc::new(AtomicUsize::new(0));
        let worker = Worker {
            origin,
            conn: None,
            tunnel: None,
            server: String::new(),
            busy: busy.clone(),
            walk: Walk::default(),
        };
        let started = std::thread::Builder::new()
            .name("kubiq-db-session".into())
            .spawn(move || worker.run(rx));
        if let Err(error) = started {
            // The receiver went with the closure; the first `send` fails and says so.
            tracing::warn!("a database session could not start a thread: {error}");
        }
        Self {
            conn,
            used: Instant::now(),
            jobs: tx,
            closed,
            activity_pid,
            busy,
            workspace,
            bound,
        }
    }

    /// Whether the session may serve a job from this workspace (`None`: the main one). A session
    /// whose stored config holds no placeholder serves every workspace. A bound one serves the
    /// workspace it was made for only.
    pub fn serves(&self, workspace: Option<&Path>) -> bool {
        !self.bound.load(Ordering::Acquire) || self.workspace.as_deref() == workspace
    }

    /// Whether no job is queued or running: the session may be closed for idleness.
    pub fn idle(&self) -> bool {
        self.busy.load(Ordering::Acquire) == 0
    }

    /// The backend pid of this session as its last Activity round read it, if one did.
    pub fn activity_pid(&self) -> Option<i32> {
        Some(self.activity_pid.load(Ordering::Acquire)).filter(|pid| *pid > 0)
    }

    /// Queue a job. A session whose thread has gone gives the job back.
    pub fn send(&self, job: Job) -> Result<(), Box<Job>> {
        self.busy.fetch_add(1, Ordering::AcqRel);
        self.jobs.send(job).map_err(|e| {
            self.busy.fetch_sub(1, Ordering::AcqRel);
            Box::new(e.into_inner())
        })
    }
}

/// Counts a job as ended when it is dropped, however the worker left it.
struct Ended<'a>(&'a AtomicUsize);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A session's live connection: relational, or a document store's.
enum Live {
    Sql(Box<dyn Connection>),
    Doc(DocLive),
}

struct Worker {
    origin: Origin,
    conn: Option<Live>,
    /// The SSH forward `conn` was dialled through, if its connection names a profile. Replaced on
    /// every dial and dropped — killing the `ssh` — when the worker ends.
    tunnel: Option<Tunnel>,
    /// The server's version string, as of the last connect.
    server: String,
    /// [`Session::busy`].
    busy: Arc<AtomicUsize>,
    /// What of the structure is still to be read while no job waits.
    walk: Walk,
}

impl Worker {
    fn run(mut self, jobs: flume::Receiver<Job>) {
        let busy = self.busy.clone();
        while let Some(job) = self.next(&jobs) {
            let _ended = Ended(&busy);
            let (mut conn, fresh) = match self.conn.take() {
                Some(conn) => (conn, false),
                None => match self.connect() {
                    Ok(conn) => (conn, true),
                    // Closed while dialling, too: each job still queued is answered with the
                    // failure, so no asker waits for good. A closed session dials no more.
                    Err(failure) => {
                        if let Some(message) = job.refuse(&self.origin, failure) {
                            self.origin.say(message);
                        }
                        continue;
                    }
                },
            };
            if matches!(job, Job::Connect) {
                if !fresh {
                    self.origin.state(DbConnState::Connected {
                        server: self.server.clone(),
                    });
                }
                self.conn = Some(conn);
                continue;
            }
            // A connection that reports itself lost is dropped; the next job dials again.
            let keep = match &mut conn {
                Live::Sql(sql) => jobs::run(&self.origin, sql, &mut self.walk, job),
                Live::Doc(doc) => docs::run(&self.origin, doc, job),
            };
            if keep {
                self.conn = Some(conn);
            }
        }
    }

    /// The next job. While none waits, the rest of the structure is read, one step at a time.
    /// `None`: the session is closed.
    fn next(&mut self, jobs: &flume::Receiver<Job>) -> Option<Job> {
        let mut quiet = kept::QUIET;
        while !self.walk.is_empty() {
            match jobs.recv_timeout(quiet) {
                Ok(job) => return Some(job),
                Err(flume::RecvTimeoutError::Disconnected) => return None,
                Err(flume::RecvTimeoutError::Timeout) => {}
            }
            quiet = Duration::from_millis(1);
            match self.conn.as_mut() {
                Some(Live::Sql(conn)) => {
                    if !self.walk.step(&self.origin, conn) {
                        self.conn = None;
                    }
                }
                // A lost connection is not dialled for this.
                _ => self.walk.clear(),
            }
        }
        jobs.recv().ok()
    }

    /// Dial the connection, saying where it stands. A password the host does not hold is a prompt,
    /// not an error: `NeedsPassword`.
    fn connect(&mut self) -> Result<Live, DbFailure> {
        let o = &self.origin;
        if o.closed() {
            return Err(closed());
        }
        o.state(DbConnState::Connecting);
        // A redial after a lost connection gets a fresh forward; the old one goes first.
        self.tunnel = None;
        // A redial may reach another server: its facts are read again.
        self.origin.ms_server = Mutex::new(None);
        self.origin.identity = kept::identity_of(&self.origin);
        let o = &self.origin;
        let mut dialled = None;
        let result = dial_live(o).map(|(conn, tunnel, server, config)| {
            self.tunnel = tunnel;
            dialled = Some(config);
            (conn, server)
        });
        self.origin.dialled = dialled;
        let o = &self.origin;
        if o.closed() {
            // Dropping the connection and the tunnel is the whole of it; nobody is told.
            self.tunnel = None;
            return Err(closed());
        }
        match &result {
            Ok((_, server)) => {
                self.server = server.clone();
                o.state(DbConnState::Connected {
                    server: server.clone(),
                });
            }
            Err(failure) if failure.kind == DbFailureKind::NeedsPassword => {
                o.state(DbConnState::NeedsPassword)
            }
            Err(failure) => o.state(DbConnState::Failed(failure.clone())),
        }
        result.map(|(conn, _)| conn).map_err(|failure| match o.pin {
            Some(_) => DbFailure::new(failure.kind, "the connection did not open"),
            None => failure,
        })
    }
}

/// The connection, its tunnel, the server's version, and the config as dialled.
pub(super) type Dialled = (
    Box<dyn Connection>,
    Option<Tunnel>,
    String,
    ConnectionConfig,
);

fn closed() -> DbFailure {
    DbFailure::new(DbFailureKind::Disconnected, "the session was closed")
}

/// A live connection, its tunnel, the server's version, and the config as dialled.
type DialledLive = (Live, Option<Tunnel>, String, ConnectionConfig);

/// Dial the connection the origin names, relational or document.
fn dial_live(o: &Origin) -> Result<DialledLive, DbFailure> {
    let prepared = prepare(o)?;
    if prepared.config.kind.is_document() {
        let (conn, tunnel, config) = open_doc(prepared)?;
        let read_only = config.read_only;
        return Ok((
            Live::Doc(DocLive { conn, read_only }),
            tunnel,
            String::new(),
            config,
        ));
    }
    let (conn, tunnel, server, config) = open_sql(prepared)?;
    Ok((Live::Sql(conn), tunnel, server, config))
}

/// The stored connection the origin names.
pub(super) fn stored(o: &Origin) -> Result<store::StoredConnection, DbFailure> {
    let root = Some(o.project_path.as_path()).filter(|p| !p.as_os_str().is_empty());
    store::load(&o.files, root)
        .map_err(|e| DbFailure::new(DbFailureKind::Config, e.to_string()))?
        .into_iter()
        .find(|c| c.id == o.conn)
        .filter(|c| (o.pin.as_ref()).is_none_or(|pin| pin.config == c.config && pin.ssh == c.ssh))
        .ok_or_else(|| DbFailure::new(DbFailureKind::NotFound, "the connection no longer exists"))
}

/// A config ready to open: the workspace bound, the password filled in, the tunnel up, and the
/// Entra token source of a connection that signs in through a Kubiq connection.
struct Prepared {
    config: ConnectionConfig,
    tunnel: Option<Tunnel>,
    /// The host holds no password, and the engine may want one: a server's refusal that names a
    /// password is a prompt.
    asked_none: bool,
    token: Option<driver::TokenSource>,
}

fn prepare(o: &Origin) -> Result<Prepared, DbFailure> {
    let stored = stored(o)?;
    let mut config = stored.config;
    let project_path = o.project_path.as_path();
    if bind_workspace(&mut config, o.workspace.as_ref(), project_path) {
        o.bound.store(true, Ordering::Release);
    }
    match o.secrets.password(o.project, o.conn) {
        Some(password) => config.password = Some(password),
        None if o.secrets.state(o.project, o.conn) == kubiq_proto::db::PasswordState::Missing => {
            return Err(DbFailure::new(
                DbFailureKind::NeedsPassword,
                "the saved password cannot be opened; it needs to be typed again",
            ));
        }
        None => {}
    }
    if needs_secret(&config) {
        return Err(DbFailure::new(
            DbFailureKind::NeedsPassword,
            "this connection needs its secret; type it to connect",
        ));
    }
    let asked_none = config.password.is_none()
        && config.kind != DbKind::Sqlite
        && !config.integrated_auth
        && (config.kind != DbKind::Databricks || DatabricksAuth::of(&config).uses_password());
    let tunnel = tunnel::route(&mut config, stored.ssh, &o.ssh, &o.config_root)?;
    if o.closed() {
        return Err(closed());
    }
    let token = entra_token(o.tokens.as_ref(), &config)?;
    Ok(Prepared {
        config,
        tunnel,
        asked_none,
        token,
    })
}

/// Whether a document store's config lacks the secret it cannot sign in without: Cosmos DB with
/// an account key (bar the emulator, whose public key the driver fills), a connection string or
/// a service principal, and MongoDB with a user and no
/// password (bar the mechanisms that take none). A relational engine answers `false`: its
/// server says whether it wants a password.
pub fn needs_secret(config: &ConnectionConfig) -> bool {
    if config.password.as_deref().is_some_and(|p| !p.is_empty()) {
        return false;
    }
    match config.kind {
        // The emulator preset fills a blank account key with the emulator's public one.
        DbKind::Cosmos => match CosmosAuth::of(config) {
            CosmosAuth::Key => !cosmos::is_emulator(config),
            auth => auth.uses_password(),
        },
        DbKind::MongoDb => {
            let passwordless = config.params.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("authMechanism")
                    && ["MONGODB-X509", "GSSAPI", "MONGODB-AWS", "MONGODB-OIDC"]
                        .iter()
                        .any(|m| v.eq_ignore_ascii_case(m))
            });
            config.user.as_deref().is_some_and(|u| !u.is_empty()) && !passwordless
        }
        _ => false,
    }
}

/// A server that wants a password the host never held is a prompt, not a dead end.
fn prompt(error: &kubiq_db::DbError, asked_none: bool) -> DbFailure {
    let mut failure = jobs::failure(error);
    if asked_none
        && failure.kind == DbFailureKind::Connect
        && failure.message.to_lowercase().contains("password")
    {
        failure.kind = DbFailureKind::NeedsPassword;
    }
    failure
}

fn open_sql(p: Prepared) -> Result<Dialled, DbFailure> {
    let opened = match p.token {
        Some(token) => driver::connect_with_token(&p.config, token),
        None => driver::connect(&p.config),
    };
    let mut conn = opened.map_err(|e| prompt(&e, p.asked_none))?;
    let server = version(&mut *conn);
    Ok((conn, p.tunnel, server, p.config))
}

/// A document store, its tunnel, and the config as dialled.
type DialledDoc = (Box<dyn DocConnection>, Option<Tunnel>, ConnectionConfig);

/// Open a document store and make one round trip, so `Connected` is true when it is said.
fn open_doc(p: Prepared) -> Result<DialledDoc, DbFailure> {
    let conn = driver::connect_doc(&p.config, p.token)
        .and_then(|mut conn| conn.ping().map(|()| conn))
        .map_err(|e| prompt(&e, p.asked_none))?;
    Ok((conn, p.tunnel, p.config))
}

/// Dial a relational connection. A document kind is `Unsupported`.
pub(super) fn dial(o: &Origin) -> Result<Dialled, DbFailure> {
    let prepared = prepare(o)?;
    if prepared.config.kind.is_document() {
        return Err(docs::not_relational(prepared.config.kind));
    }
    open_sql(prepared)
}

/// The token source of a connection that signs in through a Kubiq Entra connection: Databricks
/// and Cosmos DB. `None` for every other connection.
pub fn entra_token(
    tokens: Option<&TokenLookup>,
    config: &ConnectionConfig,
) -> Result<Option<driver::TokenSource>, DbFailure> {
    let (id, resource) = match config.kind {
        DbKind::Databricks if DatabricksAuth::of(config) == DatabricksAuth::Entra => (
            databricks::connection_id(config),
            databricks::AZURE_RESOURCE,
        ),
        DbKind::Cosmos if CosmosAuth::of(config) == CosmosAuth::Entra => (
            cosmos::param(config, cosmos::CONNECTION),
            cosmos::AZURE_RESOURCE,
        ),
        _ => return Ok(None),
    };
    let tokens = tokens.cloned().ok_or_else(|| {
        DbFailure::new(
            DbFailureKind::Config,
            "this host cannot redeem a Kubiq connection",
        )
    })?;
    let id: ConnectionId = id.and_then(|id| id.parse().ok()).ok_or_else(|| {
        DbFailure::new(
            DbFailureKind::Config,
            "choose a Kubiq connection for this connection",
        )
    })?;
    Ok(Some(Arc::new(move || tokens(id, resource))))
}

/// The server's version string, first line of it; empty when it will not say.
pub fn version(conn: &mut dyn Connection) -> String {
    let sql = match conn.kind() {
        DbKind::Sqlite => "SELECT sqlite_version()",
        DbKind::Postgres => "SHOW server_version",
        DbKind::MySql => "SELECT VERSION()",
        DbKind::MsSql => "SELECT @@VERSION",
        DbKind::Databricks => "SELECT current_version().dbsql_version",
        // Not supported for a document store yet: `connect` refuses it.
        DbKind::MongoDb | DbKind::Cosmos => return String::new(),
    };
    conn.query(sql, Some(1))
        .ok()
        .and_then(|rows| rows.rows.into_iter().next())
        .and_then(|row| row.into_iter().next())
        .map(|cell| cell.to_string())
        .and_then(|text| text.lines().next().map(|line| line.trim().to_string()))
        .unwrap_or_default()
}
