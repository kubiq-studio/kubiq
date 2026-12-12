//! A backup or a restore of one database: `pg_dump`, `pg_restore` or `psql`, run by the host as
//! a job on the connection's admin session (`Key::Admin`), like a maintenance job.
//!
//! - **The tool.** [`find`] looks in `PATH`, then in the standard install folders of each
//!   platform. It reads each candidate's `--version` and takes the first that fits: a `pg_dump`
//!   or `pg_restore` at least as new as the server, a `psql` with `\restrict`. Else the newest
//!   found, which the argument builder then refuses with the version it needs.
//! - **The connection.** The tool connects with the config the session dialled
//!   ([`Origin::dialled`]): an SSH tunnel's local host and port, if the connection has one. So the
//!   tunnel the session holds carries the tool too. The password goes in `PGPASSWORD`, on the
//!   child's environment only. The arguments are `kubiq_db::pg::dump`'s.
//! - **The run.** No shell. Standard output and standard error go to the window as
//!   [`Message::DbJobOutput`], at most every [`BATCH`]. A Stop kills the tool
//!   ([`super::session::Runs::stopped`]). So does a closed session, and the quit
//!   ([`kill_all`]). A failed or stopped backup removes the file it started, never one that was
//!   there before.
//! - **The file.** A path on the host's machine. A relative one is resolved against the
//!   project's folder ([`resolve`]). An agent's file must be inside the project's folder: the
//!   agent names it relative to the project, and [`crate::files::path`] contains it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kubiq_db::conn::{ConnectionConfig, SslMode};
use kubiq_db::driver::Connection;
use kubiq_db::pg::dump::{self, Archive, DumpOptions, Endpoint, RestoreOptions, Tool};
use kubiq_db::pg::maintenance::PgNotice;
use kubiq_db::pg::version::PgVersion;
use kubiq_db::DbError;
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::{DbFailure, DbFailureKind};
use kubiq_proto::ids::{DbConnId, DbJobId, DbQueryId, ProjectId};
use kubiq_proto::messages::Message;

use super::maintenance::{MaintenanceReport, REPORT_HEAD, server_version};
use super::session::Origin;
use super::{Ctx, Db, Key, jobs};

/// How often the output goes to the window, and how often a Stop is looked for.
const BATCH: Duration = Duration::from_millis(250);
/// How often the tool is asked whether it has ended.
const POLL: Duration = Duration::from_millis(50);
/// The last output lines an agent's report keeps, after the first [`REPORT_HEAD`].
const REPORT_TAIL: usize = 100;

/// What the tool does.
#[derive(Clone, Debug)]
pub enum Task {
    Backup(DumpOptions),
    Restore(RestoreOptions),
}

/// One backup or restore, as a session runs it.
pub struct Utility {
    pub job: DbJobId,
    /// The run it is armed with ([`super::session::Runs::begin_job`]).
    pub query: DbQueryId,
    pub database: String,
    /// The file, already resolved ([`resolve`]).
    pub file: PathBuf,
    pub task: Task,
    /// `None`: no limit; the window's Stop ends it.
    pub timeout: Option<Duration>,
    /// An agent's job answers here, once, rather than to a window.
    pub reply: Option<flume::Sender<MaintenanceReport>>,
}

impl Utility {
    /// The answer to a job that could not start.
    pub fn refuse(&self, o: &Origin, failure: DbFailure) -> Option<Message> {
        o.runs.end_job(self.job);
        if let Some(reply) = &self.reply {
            let _ = reply.send(MaintenanceReport::refused(failure));
            return None;
        }
        Some(Message::DbJobFinished {
            project_id: o.project,
            job: self.job,
            result: Err(failure),
            elapsed_ms: 0,
        })
    }
}

impl Db {
    /// `DbBackup` or `DbRestore` from a window: resolve the file and queue the job.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn utility(
        &self,
        ctx: &Ctx,
        project: ProjectId,
        conn: DbConnId,
        job: DbJobId,
        database: String,
        file: String,
        task: Task,
    ) {
        let file = match resolve(&ctx.project_path, &file) {
            Ok(file) => file,
            Err(failure) => {
                ctx.asker.send(Message::DbJobFinished {
                    project_id: project,
                    job,
                    result: Err(failure),
                    elapsed_ms: 0,
                });
                return;
            }
        };
        let query = self.inner.runs.begin_job(Some(ctx.client), job);
        self.inner.submit(
            ctx,
            Key::Admin(Some(ctx.client), conn),
            project,
            conn,
            None,
            jobs::Job::Utility(Utility {
                job,
                query,
                database,
                file,
                task,
                timeout: None,
                reply: None,
            }),
        );
    }
}

/// A window's `file` on the host: an absolute path as it is, a relative one inside `project`. An
/// agent's file takes [`crate::files::path`] instead, which keeps it inside the project.
pub fn resolve(project: &Path, file: &str) -> Result<PathBuf, DbFailure> {
    let refuse = |why: &str| DbFailure::new(DbFailureKind::Config, why);
    let file = file.trim();
    if file.is_empty() {
        return Err(refuse("the job needs a file"));
    }
    let path = Path::new(file);
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else if project.as_os_str().is_empty() {
        Err(refuse("a relative file needs the project's folder, and it is not known"))
    } else {
        Ok(project.join(path))
    }
}

/// Run the job and answer. Answers whether the connection is still good.
pub fn run(o: &Origin, conn: &mut Box<dyn Connection>, u: Utility) -> bool {
    let job = u.job;
    let started = Instant::now();
    let out = Output::new(o.project, job, o.reply.clone(), u.reply.is_some());
    let mut command = None;
    let result = execute(o, conn, &u, &out, &mut command);
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    o.runs.end_job(job);
    let keep = result
        .as_ref()
        .map_or_else(|e| e.kind != DbFailureKind::Disconnected, |_| true);
    let (lines, omitted) = out.finish();
    match u.reply {
        Some(reply) => {
            let _ = reply.send(MaintenanceReport {
                statement: command,
                lines,
                omitted,
                result,
                elapsed_ms,
            });
        }
        None => o.say(Message::DbJobFinished {
            project_id: o.project,
            job,
            result,
            elapsed_ms,
        }),
    }
    keep
}

fn failure(kind: DbFailureKind, message: impl Into<String>) -> DbFailure {
    DbFailure::new(kind, message)
}

fn execute(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    u: &Utility,
    out: &Output,
    command: &mut Option<String>,
) -> Result<(), DbFailure> {
    jobs::require_advanced(o, &**conn)?;
    let config = o
        .dialled
        .as_ref()
        .ok_or_else(|| failure(DbFailureKind::Disconnected, "the session has no connection"))?;
    let server = server_version(conn)?;
    let endpoint = endpoint(config, &u.database)?;
    let file = u.file.to_string_lossy().to_string();
    let (tool, plain) = match &u.task {
        Task::Backup(_) => (Tool::PgDump, false),
        Task::Restore(_) => match what_file(&u.file)? {
            Archive::Archive => (Tool::PgRestore, false),
            Archive::PlainSql => (Tool::Psql, true),
        },
    };
    let (bin, client) = find(tool, server)?;
    let refused = |why: String| failure(DbFailureKind::Unsupported, why);
    let args = match &u.task {
        Task::Backup(o) => dump::dump_args(o, &endpoint, &file, client, server).map_err(refused)?,
        Task::Restore(o) if plain => {
            let key = DbQueryId::generate().to_string();
            dump::psql_args(o, &endpoint, &file, &key, client).map_err(refused)?
        }
        Task::Restore(o) => {
            dump::restore_args(o, &endpoint, &file, client, server).map_err(refused)?
        }
    };
    let line = dump::command_line(&bin.to_string_lossy(), &args, config.password.is_some());
    *command = Some(line.clone());
    // A job stopped while queued ends here, never announced as started.
    if o.runs.arm(u.query, None) {
        return Err(failure(DbFailureKind::Cancelled, DbError::Cancelled.to_string()));
    }
    if u.reply.is_none() {
        o.say(Message::DbJobStarted {
            project_id: o.project,
            conn: o.conn,
            job: u.job,
            statement: line,
        });
    }
    let existed = u.file.exists();
    if let (Task::Backup(_), Some(parent)) = (&u.task, u.file.parent()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            failure(
                DbFailureKind::Config,
                format!("the folder {} cannot be made: {e}", parent.display()),
            )
        })?;
    }
    let mut cmd = Command::new(&bin);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("PGPASSWORD");
    if let Some(password) = &config.password {
        cmd.env("PGPASSWORD", password);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up.
        cmd.creation_flags(0x0800_0000);
    }
    let began = Instant::now();
    let result = supervise(o, u, out, cmd, tool, plain);
    jobs::log(o, &format!("{} {}", tool.name(), u.database), began, None, result.as_ref().err());
    if result.is_err() && !existed && matches!(u.task, Task::Backup(_)) {
        // The partial backup goes; a file that was there before is never touched.
        let _ = if u.file.is_dir() {
            std::fs::remove_dir_all(&u.file)
        } else {
            std::fs::remove_file(&u.file)
        };
    }
    result
}

/// Start the tool, stream its output, and wait for it: a Stop, a closed session or the timeout
/// kills it.
fn supervise(
    o: &Origin,
    u: &Utility,
    out: &Output,
    mut cmd: Command,
    tool: Tool,
    plain: bool,
) -> Result<(), DbFailure> {
    let mut child = cmd.spawn().map_err(|e| {
        failure(DbFailureKind::Config, format!("{} could not start: {e}", tool.name()))
    })?;
    let readers: Vec<_> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|stream| {
        let out = out.clone();
        std::thread::Builder::new()
            .name("kubiq-db-utility-log".into())
            .spawn(move || read_lines(stream, &out))
    })
    .collect();
    let live = Live::register(child);
    let begun = Instant::now();
    let mut flushed = Instant::now();
    let mut ended_by = None;
    let status = loop {
        match live.child().try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!("a database tool could not be waited for: {error}");
                break None;
            }
        }
        if ended_by.is_none() {
            if o.runs.stopped(u.query) || o.closed.load(Ordering::Acquire) {
                ended_by = Some(failure(DbFailureKind::Cancelled, DbError::Cancelled.to_string()));
            } else if u.timeout.is_some_and(|t| begun.elapsed() > t) {
                ended_by = Some(failure(DbFailureKind::Timeout, DbError::Timeout.to_string()));
            }
            if ended_by.is_some() {
                let _ = live.child().kill();
            }
        }
        if flushed.elapsed() >= BATCH {
            out.flush();
            flushed = Instant::now();
        }
        std::thread::sleep(POLL);
    };
    drop(live);
    for reader in readers.into_iter().flatten() {
        let _ = reader.join();
    }
    if let Some(ended) = ended_by {
        return Err(ended);
    }
    let Some(status) = status else {
        return Err(failure(DbFailureKind::Query, format!("{} was lost", tool.name())));
    };
    if !status.success() {
        let why = out.last_error().unwrap_or_else(|| "the log says why".to_string());
        let code = status.code().map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
        return Err(failure(
            DbFailureKind::Query,
            format!("{} ended with {code}: {why}", tool.name()),
        ));
    }
    // `psql` goes on after a failed statement and ends with 0: count them.
    let errors = out.server_errors();
    if plain && errors > 0 {
        return Err(failure(
            DbFailureKind::Query,
            format!("{errors} statements of the script failed; the log has them"),
        ));
    }
    Ok(())
}

/// Each line of a stream, as it comes. Bytes that are not UTF-8 are replaced.
fn read_lines(stream: Box<dyn Read + Send>, out: &Output) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\n', '\r']);
                if !line.is_empty() {
                    out.push(line.to_string());
                }
            }
        }
    }
}

/// Where the tool connects: the dialled host and port, the user, the database, and `sslmode`.
pub(crate) fn endpoint(config: &ConnectionConfig, database: &str) -> Result<Endpoint, DbFailure> {
    if database.trim().is_empty() {
        return Err(failure(DbFailureKind::Config, "the job needs a database"));
    }
    Ok(Endpoint {
        host: config.effective_host().to_string(),
        port: config.effective_port().unwrap_or(5432),
        user: config.user.clone(),
        database: database.to_string(),
        sslmode: match config.ssl {
            SslMode::Disable => Some("disable"),
            SslMode::Prefer => None,
            SslMode::Require => Some("require"),
            SslMode::VerifyFull => Some("verify-full"),
        },
    })
}

/// What a restore file holds, from its first bytes.
pub(crate) fn what_file(file: &Path) -> Result<Archive, DbFailure> {
    let missing = |e: std::io::Error| {
        failure(DbFailureKind::NotFound, format!("{} cannot be read: {e}", file.display()))
    };
    let meta = std::fs::metadata(file).map_err(missing)?;
    if meta.is_dir() {
        return Ok(dump::sniff(&[], true));
    }
    let mut head = Vec::with_capacity(dump::SNIFF_LEN);
    std::fs::File::open(file)
        .and_then(|f| f.take(dump::SNIFF_LEN as u64).read_to_end(&mut head))
        .map_err(missing)?;
    Ok(dump::sniff(&head, false))
}

// ── finding the tool ──────────────────────────────────────────────────────────────────────────

/// The tool to run and its version: the first candidate that fits, else the newest found.
pub fn find(tool: Tool, server: PgVersion) -> Result<(PathBuf, PgVersion), DbFailure> {
    let fits = |v: PgVersion| match tool {
        Tool::PgDump | Tool::PgRestore => dump::check_dump_client(v, server).is_ok(),
        Tool::Psql => dump::psql_restricts(v),
    };
    let mut best: Option<(PathBuf, PgVersion)> = None;
    for bin in candidates(tool.name()) {
        let Some(version) = probe(&bin) else {
            continue;
        };
        if fits(version) {
            return Ok((bin, version));
        }
        if best.as_ref().is_none_or(|(_, v)| version > *v) {
            best = Some((bin, version));
        }
    }
    best.ok_or_else(|| {
        failure(
            DbFailureKind::NotFound,
            format!(
                "{} was not found; install the PostgreSQL client tools, or put their folder in PATH",
                tool.name()
            ),
        )
    })
}

/// `<bin> --version`, read.
fn probe(bin: &Path) -> Option<PgVersion> {
    let mut cmd = Command::new(bin);
    cmd.arg("--version").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.output().ok()?;
    dump::tool_version(&String::from_utf8_lossy(&output.stdout))
}

/// Every place `name` may be, in order: `PATH`, then the standard install folders, the newest
/// version first. Each file once.
fn candidates(name: &str) -> Vec<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(standard_dirs());
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for dir in dirs {
        let bin = dir.join(&exe);
        if !bin.is_file() {
            continue;
        }
        let key = std::fs::canonicalize(&bin).unwrap_or_else(|_| bin.clone());
        if !seen.contains(&key) {
            seen.push(key);
            out.push(bin);
        }
    }
    out
}

/// The folders the PostgreSQL installers use, per platform.
fn standard_dirs() -> Vec<PathBuf> {
    // `<root>/<version>/bin`, every version, the newest first.
    let versions = |root: &str, prefix: &str| -> Vec<PathBuf> {
        let mut found: Vec<(u32, PathBuf)> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                let rest = name.strip_prefix(prefix)?;
                let n = rest.split('.').next()?.parse().unwrap_or(0);
                Some((n, entry.path().join("bin")))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().map(|(_, path)| path).collect()
    };
    let mut dirs = Vec::new();
    if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/opt/homebrew/opt/libpq/bin"));
        dirs.push(PathBuf::from("/usr/local/opt/libpq/bin"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.extend(versions("/Applications/Postgres.app/Contents/Versions", ""));
        dirs.extend(versions("/Library/PostgreSQL", ""));
    } else if cfg!(windows) {
        for base in ["C:\\Program Files\\PostgreSQL", "C:\\Program Files (x86)\\PostgreSQL"] {
            dirs.extend(versions(base, ""));
        }
    } else {
        dirs.extend(versions("/usr/lib/postgresql", ""));
        dirs.extend(versions("/usr", "pgsql-"));
    }
    dirs
}

// ── the running tools ─────────────────────────────────────────────────────────────────────────

/// Every running tool, so a quit can end them all.
static LIVE: LazyLock<Mutex<HashMap<u64, Arc<Mutex<Child>>>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(0);

fn live() -> MutexGuard<'static, HashMap<u64, Arc<Mutex<Child>>>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A running tool, in [`LIVE`] while it is held.
struct Live {
    key: u64,
    child: Arc<Mutex<Child>>,
}

impl Live {
    fn register(child: Child) -> Self {
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let child = Arc::new(Mutex::new(child));
        live().insert(key, child.clone());
        Self { key, child }
    }

    fn child(&self) -> MutexGuard<'_, Child> {
        self.child.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        live().remove(&self.key);
    }
}

/// Kill every backup or restore tool this process started. For the quit and crash paths, next to
/// [`super::tunnel::kill_all_tunnels`].
pub fn kill_all() {
    let all: Vec<_> = live().drain().map(|(_, child)| child).collect();
    for child in all {
        let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = child.kill();
        let _ = child.wait();
    }
}

// ── the output ────────────────────────────────────────────────────────────────────────────────

/// The output lines of one job: batched for a window, kept (head and tail) for an agent. A line
/// goes as a [`PgNotice`] with no severity: the tool's own text.
#[derive(Clone)]
struct Output(Arc<OutputInner>);

struct OutputInner {
    project: ProjectId,
    job: DbJobId,
    reply: Mailbox,
    keep: bool,
    state: Mutex<OutputState>,
}

#[derive(Default)]
struct OutputState {
    pending: Vec<PgNotice>,
    head: Vec<PgNotice>,
    tail: std::collections::VecDeque<PgNotice>,
    omitted: usize,
    /// The last line that says `error`, for the failure sentence.
    last_error: Option<String>,
    /// Lines with a server `ERROR:`: a statement of a `psql` script failed.
    server_errors: usize,
}

impl Output {
    fn new(project: ProjectId, job: DbJobId, reply: Mailbox, keep: bool) -> Self {
        Self(Arc::new(OutputInner {
            project,
            job,
            reply,
            keep,
            state: Mutex::new(OutputState::default()),
        }))
    }

    fn state(&self) -> MutexGuard<'_, OutputState> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, line: String) {
        let mut state = self.state();
        if line.contains("ERROR:") {
            state.server_errors += 1;
        }
        if line.to_lowercase().contains("error") {
            state.last_error = Some(line.clone());
        }
        let notice = PgNotice {
            severity: String::new(),
            message: line,
        };
        if !self.0.keep {
            state.pending.push(notice);
        } else if state.head.len() < REPORT_HEAD {
            state.head.push(notice);
        } else {
            state.tail.push_back(notice);
            if state.tail.len() > REPORT_TAIL {
                state.tail.pop_front();
                state.omitted += 1;
            }
        }
    }

    fn flush(&self) {
        let lines = std::mem::take(&mut self.state().pending);
        if !lines.is_empty() {
            self.0.reply.send(Message::DbJobOutput {
                project_id: self.0.project,
                job: self.0.job,
                lines,
            });
        }
    }

    fn last_error(&self) -> Option<String> {
        self.state().last_error.clone()
    }

    fn server_errors(&self) -> usize {
        self.state().server_errors
    }

    /// The last batch, sent; an agent's lines, taken, with how many were dropped.
    fn finish(&self) -> (Vec<PgNotice>, usize) {
        self.flush();
        let mut state = self.state();
        let mut lines = std::mem::take(&mut state.head);
        lines.extend(std::mem::take(&mut state.tail));
        (lines, state.omitted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_file_lands_in_the_project() {
        let project = Path::new("/work/shop");
        assert_eq!(
            resolve(project, " backups/a.dump ").unwrap(),
            PathBuf::from("/work/shop/backups/a.dump")
        );
        assert_eq!(resolve(project, "/tmp/a.dump").unwrap(), PathBuf::from("/tmp/a.dump"));
        assert!(resolve(project, " ").is_err());
        assert!(resolve(Path::new(""), "a.dump").is_err());
    }

    #[test]
    fn the_endpoint_is_the_dialled_one() {
        let mut config = ConnectionConfig::new(kubiq_db::conn::DbKind::Postgres);
        config.host = Some("127.0.0.1".into());
        config.port = Some(40123);
        config.user = Some("app".into());
        config.ssl = SslMode::Require;
        config.password = Some("secret".into());
        let e = endpoint(&config, "shop").unwrap();
        assert_eq!((e.host.as_str(), e.port, e.sslmode), ("127.0.0.1", 40123, Some("require")));
        assert!(endpoint(&config, " ").is_err());
    }

    #[test]
    fn the_output_counts_script_errors() {
        let out = Output::new(ProjectId::generate(), DbJobId::generate(), Mailbox::nowhere(), true);
        out.push("SET".into());
        out.push("psql:f.sql:5: error: backslash commands are restricted".into());
        out.push("psql:f.sql:9: ERROR:  relation \"t\" already exists".into());
        assert_eq!(out.server_errors(), 1);
        assert!(out.last_error().unwrap().contains("already exists"));
        let (lines, omitted) = out.finish();
        assert_eq!((lines.len(), omitted), (3, 0));
        assert_eq!(lines[0].line(), "SET");
    }
}
