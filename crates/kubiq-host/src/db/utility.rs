//! A backup or a restore of one database: `pg_dump`, `pg_restore` or `psql`, run by the host as
//! a job on the connection's utility session (`Key::Utility`). That session is not the admin
//! session of the maintenance jobs, so a maintenance job never waits behind a backup.
//!
//! - **The tool.** [`find`] looks first in the folders the host settings name per major version
//!   (`pg_tool_dirs`, the newest version first), then in `PATH`, then in the standard install
//!   folders of each platform. It reads each candidate's `--version` and takes the first that
//!   fits: a `pg_dump` or `pg_restore` at least as new as the server, a `psql` with `\restrict`.
//!   Else the newest found, which the argument builder then refuses with the version it needs.
//!   [`found_tools`] answers the window's dialog with the same choice ([`Message::DbUtilityTools`]).
//! - **The restore file, read for the dialog** ([`read_restore_file`]): an archive's table of
//!   contents (`pg_restore --list`) and database name, or a plain SQL file's text, so the window
//!   can open it in a SQL tab.
//! - **A selection of entries** goes to `pg_restore` as a `--use-list` file in a private temporary
//!   folder ([`Scratch`]), removed after the run.
//! - **The connection.** The tool connects with the config the session dialled
//!   ([`Origin::dialled`]): an SSH tunnel's local host and port, if the connection has one. So the
//!   tunnel the session holds carries the tool too. Every `PG*` variable of the host's environment
//!   is removed from the child's, so none overrides the dialled endpoint. Then the host sets
//!   `PGPASSWORD`, `PGAPPNAME=kubiq-job-<job>`, and for a restore `PGOPTIONS=-c
//!   lock_timeout=30s` ([`LOCK_TIMEOUT`]). The arguments are `kubiq_db::pg::dump`'s.
//! - **The restore file.** Its bytes decide the tool, and its name must say the same
//!   ([`dump::by_name`]), so the window's preview shows the tool that runs. A plain SQL file is
//!   read first ([`dump::PlainScan`]): one that acts on another database is refused. With
//!   `--create`, the archive's database name ([`dump::archive_dbname`]) must be the job's.
//! - **The run.** No shell. The tool leads a process group of its own
//!   ([`kubiq_cells::process`]), so its `--jobs` workers end with it. Standard output and standard
//!   error go to the window as [`Message::DbJobOutput`], at most every [`BATCH`]. A Stop, a closed
//!   session or the timeout sends SIGTERM to the group, then SIGKILL after [`KILL_GRACE`], and
//!   ends the job's server sessions (`pg_terminate_backend` on its `PGAPPNAME`). The quit ends
//!   every group ([`kill_all`]). The output readers get [`READ_GRACE`] after the tool ends, never
//!   more.
//! - **The backup file.** The tool writes `<file>.part` (a folder for the directory format). Only
//!   a backup that succeeds replaces `<file>`. A failed or stopped one removes the `.part`, so a
//!   file that was there before stays as it was.
//! - **The file.** A path on the host's machine. A backup's relative one is resolved against the
//!   project's folder ([`resolve`]). A window's restore file, and the file the dialog reads, must
//!   be inside the project's folder, relative or absolute, and a regular file or a directory
//!   archive ([`resolve_restore`]). An agent's file must be inside the project's folder: the
//!   agent names it relative to the project, and [`crate::files::path`] contains it. An agent's
//!   restore runs from a private copy of the archive ([`Scratch::copy_of`]), which the confirm's
//!   fingerprint is checked against, so a change to the file after the check is not restored.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use kubiq_db::DbError;
use kubiq_db::conn::ConnectionConfig;
use kubiq_db::driver::Connection;
use kubiq_db::pg::dump::{self, Archive, DumpOptions, Endpoint, RestoreOptions, Tool};
use kubiq_db::pg::maintenance::PgNotice;
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::{AdminFeature, DbFailure, DbFailureKind};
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
/// Between SIGTERM to the tool's group and SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(3);
/// How long the output readers may take to end after the tool did.
const READ_GRACE: Duration = Duration::from_secs(2);
/// A restore's `lock_timeout`: a lock held by another session fails the statement after this,
/// rather than wait for ever.
pub const LOCK_TIMEOUT: &str = "30s";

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
    /// An agent's restore: the private copy `file` is in, and the project file it was copied
    /// from. The copy lives as long as the job, so a tool still running after the agent's
    /// timeout keeps reading it. The command line names the project file.
    pub copy: Option<(Scratch, String)>,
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
        let resolved = match task {
            Task::Restore(_) => resolve_restore(&ctx.project_path, &file),
            _ => resolve(&ctx.project_path, &file),
        };
        let file = match resolved {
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
            Key::Utility(Some(ctx.client), conn),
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
                copy: None,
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
        Err(refuse(
            "a relative file needs the project's folder, and it is not known",
        ))
    } else {
        Ok(project.join(path))
    }
}

/// A window's restore `file` ([`Message::DbRestore`], [`Message::DbRestoreFile`]): a path inside
/// the project's folder, relative or absolute, that is a regular file or a directory archive. A
/// file outside the folder, a link that leads out of it, a device and a pipe are refused. A window
/// that needs another file copies it into the project first.
pub fn resolve_restore(project: &Path, file: &str) -> Result<PathBuf, DbFailure> {
    let refuse = |why: String| DbFailure::new(DbFailureKind::Config, why);
    let file = file.trim();
    if file.is_empty() {
        return Err(refuse("the job needs a file".into()));
    }
    if project.as_os_str().is_empty() {
        return Err(refuse(
            "the project is not known, so its folder is not known".into(),
        ));
    }
    let outside = || {
        refuse(format!(
            "{file} is not inside the project's folder. Copy the file into the project, then restore it from there"
        ))
    };
    let path = Path::new(file);
    let rel = if path.is_absolute() {
        let root = std::fs::canonicalize(project).map_err(|e| refuse(e.to_string()))?;
        let real = std::fs::canonicalize(path).map_err(|e| {
            failure(
                DbFailureKind::NotFound,
                format!("{file} cannot be read: {e}"),
            )
        })?;
        real.strip_prefix(&root)
            .map_err(|_| outside())?
            .to_path_buf()
    } else {
        path.to_path_buf()
    };
    let resolved =
        crate::files::path::resolve(project, &rel.to_string_lossy()).map_err(|e| match e {
            kubiq_proto::files::FileError::Missing => {
                failure(DbFailureKind::NotFound, format!("{file} does not exist"))
            }
            kubiq_proto::files::FileError::Refused(_) => outside(),
            other => refuse(format!("{file}: {other}")),
        })?;
    let meta = std::fs::metadata(&resolved).map_err(|e| {
        failure(
            DbFailureKind::NotFound,
            format!("{file} cannot be read: {e}"),
        )
    })?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(refuse(format!(
            "{file} is not a regular file or a directory archive"
        )));
    }
    Ok(resolved)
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
    jobs::require_advanced(o, &**conn, AdminFeature::Backup)?;
    let config = o
        .dialled
        .as_ref()
        .ok_or_else(|| failure(DbFailureKind::Disconnected, "the session has no connection"))?;
    let server = server_version(conn)?;
    let endpoint = endpoint(config, &u.database)?;
    let file = u.file.to_string_lossy().to_string();
    let refused = |why: String| failure(DbFailureKind::Unsupported, why);
    let (tool, plain) = match &u.task {
        Task::Backup(_) => (Tool::PgDump, false),
        Task::Restore(_) => {
            let kind = what_file(&u.file)?;
            if kind != dump::by_name(&file) {
                return Err(refused(match kind {
                    Archive::PlainSql => "the file holds a SQL script, but its name does not end \
                                          in .sql; rename it"
                        .to_string(),
                    Archive::Archive => "the file is a backup archive, but its name ends in .sql; \
                                         rename it"
                        .to_string(),
                }));
            }
            match kind {
                Archive::Archive => (Tool::PgRestore, false),
                Archive::PlainSql => (Tool::Psql, true),
            }
        }
    };
    if plain {
        let scan = scan_plain(&u.file)?;
        if let Some(why) = scan.refusal() {
            return Err(refused(why));
        }
        out.excuse(scan.restrict_lines);
    }
    let (bin, client) = find(tool, server)?;
    // A backup writes `<file>.part`, renamed to `<file>` once the tool succeeds.
    let part = PathBuf::from(format!("{file}.part"));
    // A selection of entries: the `--use-list` file, removed with the scratch folder.
    let mut _scratch = None;
    let args = match &u.task {
        Task::Backup(o) => {
            let part = part.to_string_lossy();
            dump::dump_args(o, &endpoint, &part, client, server).map_err(refused)?
        }
        Task::Restore(o) if plain => {
            let key = DbQueryId::generate().to_string();
            dump::psql_args(o, &endpoint, &file, &key, client).map_err(refused)?
        }
        Task::Restore(o) => {
            let list = if o.toc.is_empty() {
                None
            } else {
                let scratch = Scratch::new()?;
                let list = scratch.write("entries.list", &dump::toc_list(&o.toc))?;
                _scratch = Some(scratch);
                Some(list.to_string_lossy().to_string())
            };
            let args =
                dump::restore_args_listed(o, &endpoint, &file, list.as_deref(), client, server)
                    .map_err(refused)?;
            if o.create {
                let name = archive_name(&bin, &u.file)?;
                if name != u.database {
                    return Err(refused(format!(
                        "with Create database, the archive makes database '{name}', not \
                         '{}'; restore it into '{name}', or turn Create database off",
                        u.database
                    )));
                }
            }
            args
        }
    };
    // An agent's restore: the line names the agent's file, and says the tool reads a copy.
    let line = match &u.copy {
        Some((_, shown)) => {
            let named: Vec<String> = args
                .iter()
                .map(|a| if *a == file { shown.clone() } else { a.clone() })
                .collect();
            let line =
                dump::command_line(&bin.to_string_lossy(), &named, config.password.is_some());
            format!("{line}  (the tool reads a private copy of {shown})")
        }
        None => dump::command_line(&bin.to_string_lossy(), &args, config.password.is_some()),
    };
    *command = Some(line.clone());
    // A job stopped while queued ends here, never announced as started.
    if o.runs.arm(u.query, None) {
        return Err(failure(
            DbFailureKind::Cancelled,
            DbError::Cancelled.to_string(),
        ));
    }
    if u.reply.is_none() {
        o.say(Message::DbJobStarted {
            project_id: o.project,
            conn: o.conn,
            job: u.job,
            statement: line,
        });
    }
    let backup = matches!(u.task, Task::Backup(_));
    if backup {
        if let Some(parent) = u.file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                failure(
                    DbFailureKind::Config,
                    format!("the folder {} cannot be made: {e}", parent.display()),
                )
            })?;
        }
        // A `.part` left by an earlier run: `pg_dump` refuses a directory that is not empty.
        remove(&part);
    }
    let mut cmd = tool_command_with(&bin, config.password.as_deref());
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PGAPPNAME", app_name(u.job));
    if !backup {
        cmd.env("PGOPTIONS", format!("-c lock_timeout={LOCK_TIMEOUT}"));
    }
    let began = Instant::now();
    let mut result = supervise(o, conn, u, out, cmd, tool, plain);
    if backup {
        if result.is_ok() {
            // The new backup takes the place of the file, never before it is whole.
            if u.file.exists() {
                remove(&u.file);
            }
            result = std::fs::rename(&part, &u.file).map_err(|e| {
                failure(
                    DbFailureKind::Config,
                    format!(
                        "{} could not be renamed to {}: {e}",
                        part.display(),
                        u.file.display()
                    ),
                )
            });
        }
        if result.is_err() {
            remove(&part);
        }
    }
    jobs::log(
        o,
        &format!("{} {}", tool.name(), u.database),
        began,
        None,
        result.as_ref().err(),
    );
    result
}

/// Remove a file or a folder, if it is there.
fn remove(path: &Path) {
    let _ = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}

/// The `application_name` of the job's server sessions.
fn app_name(job: DbJobId) -> String {
    let id: String = job
        .to_string()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    format!("kubiq-job-{id}")
}

/// A command for a tool, with no `PG*` variable of the host's environment and no console window.
pub(crate) fn tool_command(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("PG") {
            cmd.env_remove(&key);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// [`tool_command`] with the connection's password in `PGPASSWORD` on the child's environment
/// only. The password never goes on the command line.
pub(crate) fn tool_command_with(bin: &Path, password: Option<&str>) -> Command {
    let mut cmd = tool_command(bin);
    if let Some(password) = password {
        cmd.env("PGPASSWORD", password);
    }
    cmd
}

/// A plain SQL file, read through [`dump::PlainScan`].
fn scan_plain(file: &Path) -> Result<dump::PlainScan, DbFailure> {
    let unreadable = |e: std::io::Error| {
        failure(
            DbFailureKind::NotFound,
            format!("{} cannot be read: {e}", file.display()),
        )
    };
    let mut reader = BufReader::new(std::fs::File::open(file).map_err(unreadable)?);
    let mut scan = dump::PlainScan::default();
    let mut buf = Vec::new();
    let mut n = 0;
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).map_err(unreadable)? == 0 {
            return Ok(scan);
        }
        n += 1;
        scan.line(n, &String::from_utf8_lossy(&buf));
    }
}

/// The database an archive makes with `--create`, read with the first `pg_restore` found: for
/// an agent's confirm.
pub(crate) fn archive_database(file: &Path) -> Result<String, DbFailure> {
    let (bin, _) = find(Tool::PgRestore, PgVersion::MIN)?;
    archive_name(&bin, file)
}

/// The database an archive makes with `--create`: `pg_restore --list`, read.
fn archive_name(bin: &Path, file: &Path) -> Result<String, DbFailure> {
    let listing = list_archive(bin, file)?;
    dump::archive_dbname(&listing).ok_or_else(|| {
        failure(
            DbFailureKind::Query,
            "the archive's database name could not be read",
        )
    })
}

/// `pg_restore --list`, its output.
fn list_archive(bin: &Path, file: &Path) -> Result<String, DbFailure> {
    let output = tool_command(bin)
        .arg("--list")
        .arg(file)
        .output()
        .map_err(|e| {
            failure(
                DbFailureKind::Config,
                format!("pg_restore could not start: {e}"),
            )
        })?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(failure(
            DbFailureKind::Query,
            format!("the archive's contents could not be read: {why}"),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// A restore file, read for the window's dialog ([`Message::DbRestoreFile`]): an archive's
/// database name and entries, or a SQL file's text up to [`dump::SCRIPT_MAX`]. `file` as the
/// window typed it, resolved like a restore job's ([`resolve_restore`]).
pub fn read_restore_file(project: &Path, file: &str) -> Result<dump::RestoreFile, DbFailure> {
    let path = resolve_restore(project, file)?;
    match what_file(&path)? {
        Archive::Archive => {
            // The newest `pg_restore` found: it reads every archive an older one reads.
            let (bin, _) = find(Tool::PgRestore, PgVersion(u32::MAX))?;
            let listing = list_archive(&bin, &path)?;
            Ok(dump::RestoreFile::Archive {
                database: dump::archive_dbname(&listing),
                toc: dump::parse_toc(&listing),
            })
        }
        Archive::PlainSql => {
            let unreadable = |e: std::io::Error| {
                failure(
                    DbFailureKind::NotFound,
                    format!("{} cannot be read: {e}", path.display()),
                )
            };
            let too_big = || {
                failure(
                    DbFailureKind::Unsupported,
                    format!(
                        "the file has more than a SQL tab opens ({} bytes)",
                        dump::SCRIPT_MAX
                    ),
                )
            };
            let meta = std::fs::metadata(&path).map_err(unreadable)?;
            if !meta.is_file() {
                return Err(failure(
                    DbFailureKind::Config,
                    "a SQL script must be a regular file",
                ));
            }
            if meta.len() > dump::SCRIPT_MAX {
                return Err(too_big());
            }
            // The length can change after the check: the read stops one byte past the bound.
            let mut bytes = Vec::new();
            std::fs::File::open(&path)
                .and_then(|f| f.take(dump::SCRIPT_MAX + 1).read_to_end(&mut bytes))
                .map_err(unreadable)?;
            if bytes.len() as u64 > dump::SCRIPT_MAX {
                return Err(too_big());
            }
            Ok(dump::RestoreFile::Script(
                String::from_utf8_lossy(&bytes).to_string(),
            ))
        }
    }
}

/// Free space a [`Scratch::copy_of`] leaves on the disk, past the copy.
const SCRATCH_SPARE: u64 = 256 * 1024 * 1024;
/// A `kubiq-db-*` folder older than this is left from a host that ended without removing it.
/// Longer than any job runs.
const SCRATCH_STALE: Duration = Duration::from_secs(12 * 60 * 60);

/// A private temporary folder (mode `0700` on Unix), removed with everything in it when dropped:
/// a selection's list file, or an agent's copy of an archive.
pub struct Scratch(PathBuf);

impl Scratch {
    /// Remove the `kubiq-db-*` folders older than [`SCRATCH_STALE`]: those of a host that ended
    /// without dropping them. Called once, at host start.
    pub fn sweep() {
        let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else {
            return;
        };
        for entry in dir.flatten() {
            let stale = entry.file_name().to_string_lossy().starts_with("kubiq-db-")
                && entry.metadata().is_ok_and(|m| {
                    m.is_dir()
                        && m.modified()
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age > SCRATCH_STALE)
                });
            if stale {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    pub fn new() -> Result<Self, DbFailure> {
        let dir = std::env::temp_dir().join(format!("kubiq-db-{}", DbQueryId::generate()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| {
            failure(
                DbFailureKind::Config,
                format!("the temporary folder {} cannot be made: {e}", dir.display()),
            )
        })?;
        Ok(Self(dir))
    }

    /// Write `name` in the folder; answers its path.
    pub fn write(&self, name: &str, text: &str) -> Result<PathBuf, DbFailure> {
        let path = self.0.join(name);
        std::fs::write(&path, text).map_err(|e| {
            failure(
                DbFailureKind::Config,
                format!("{} cannot be written: {e}", path.display()),
            )
        })?;
        Ok(path)
    }

    /// Copy the archive `from` into the folder, under its own name: a file, or a directory
    /// archive's files (one level, as `pg_dump` writes them). Answers the copy's path.
    pub fn copy_of(&self, from: &Path) -> Result<PathBuf, DbFailure> {
        let fail = |e: std::io::Error| {
            failure(
                DbFailureKind::Config,
                format!("{} cannot be copied: {e}", from.display()),
            )
        };
        let name = from
            .file_name()
            .ok_or_else(|| fail(std::io::ErrorKind::InvalidInput.into()))?;
        let to = self.0.join(name);
        // The copy must fit, with room to spare, or it fills the temporary folder's disk.
        let size = if from.is_dir() {
            std::fs::read_dir(from)
                .map_err(fail)?
                .flatten()
                .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()))
                .map(|m| m.len())
                .sum()
        } else {
            std::fs::metadata(from).map_err(fail)?.len()
        };
        if let Some(free) = crate::host_meta::disk_free(&self.0)
            && free < size.saturating_add(SCRATCH_SPARE)
        {
            return Err(failure(
                DbFailureKind::Config,
                format!(
                    "the copy of {} needs {size} bytes, and the temporary folder's disk has {free} \
                     bytes free",
                    from.display()
                ),
            ));
        }
        if from.is_dir() {
            std::fs::create_dir(&to).map_err(fail)?;
            for entry in std::fs::read_dir(from).map_err(fail)? {
                let entry = entry.map_err(fail)?;
                if entry.file_type().map_err(fail)?.is_file() {
                    std::fs::copy(entry.path(), to.join(entry.file_name())).map_err(fail)?;
                }
            }
        } else {
            std::fs::copy(from, &to).map_err(fail)?;
        }
        Ok(to)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Start the tool, stream its output, and wait for it: a Stop, a closed session or the timeout
/// ends its group and the job's server sessions.
fn supervise(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    u: &Utility,
    out: &Output,
    mut cmd: Command,
    tool: Tool,
    plain: bool,
) -> Result<(), DbFailure> {
    let (mut child, group) = kubiq_cells::process::spawn_hidden(&mut cmd).map_err(|e| {
        failure(
            DbFailureKind::Config,
            format!("{} could not start: {e}", tool.name()),
        )
    })?;
    let (done, readers_done) = flume::unbounded::<()>();
    let readers = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .filter_map(|stream| {
        let (out, done) = (out.clone(), done.clone());
        std::thread::Builder::new()
            .name("kubiq-db-utility-log".into())
            .spawn(move || {
                read_lines(stream, &out);
                let _ = done.send(());
            })
            .ok()
    })
    .count();
    let live = Live::register(child, group);
    let begun = Instant::now();
    let mut flushed = Instant::now();
    let mut ended_by = None;
    let mut terminated: Option<Instant> = None;
    let status = loop {
        match live.running().child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!("a database tool could not be waited for: {error}");
                let mut running = live.running();
                let _ = running.group.kill_tree();
                let _ = running.child.wait();
                break None;
            }
        }
        if ended_by.is_none() {
            if o.runs.stopped(u.query) || o.closed.load(Ordering::Acquire) {
                ended_by = Some(failure(
                    DbFailureKind::Cancelled,
                    DbError::Cancelled.to_string(),
                ));
            } else if u.timeout.is_some_and(|t| begun.elapsed() > t) {
                ended_by = Some(failure(
                    DbFailureKind::Timeout,
                    DbError::Timeout.to_string(),
                ));
            }
            if ended_by.is_some() {
                let _ = live.running().group.terminate();
                terminated = Some(Instant::now());
                end_server_sessions(conn, u.job);
            }
        }
        if terminated.is_some_and(|t| t.elapsed() > KILL_GRACE) {
            let _ = live.running().group.kill_tree();
            terminated = None;
        }
        if flushed.elapsed() >= BATCH {
            out.flush();
            flushed = Instant::now();
        }
        std::thread::sleep(POLL);
    };
    if ended_by.is_some() {
        // The leader is gone; a worker it left goes too.
        let _ = live.running().group.kill_tree();
    }
    drop(live);
    // A worker that outlives the tool can hold a pipe open: the readers get a limit.
    let deadline = Instant::now() + READ_GRACE;
    for _ in 0..readers {
        if readers_done.recv_deadline(deadline).is_err() {
            tracing::warn!("a database tool's output did not end; it is left behind");
            break;
        }
    }
    if let Some(ended) = ended_by {
        return Err(ended);
    }
    let Some(status) = status else {
        return Err(failure(
            DbFailureKind::Query,
            format!("{} was lost", tool.name()),
        ));
    };
    if !status.success() {
        let why = out
            .last_error()
            .unwrap_or_else(|| "the log says why".to_string());
        let code = status
            .code()
            .map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
        return Err(failure(
            DbFailureKind::Query,
            format!("{} ended with {code}: {why}", tool.name()),
        ));
    }
    // `psql` goes on after a failed statement or a refused backslash command, and ends with 0:
    // count them.
    let errors = out.script_errors();
    if plain && errors > 0 {
        return Err(failure(
            DbFailureKind::Query,
            format!("{errors} lines of the script failed; the log has them"),
        ));
    }
    Ok(())
}

/// End the server sessions of a stopped job: the ones with its `application_name`, of the same
/// user, never the admin session itself. A failure is logged and left.
fn end_server_sessions(conn: &mut Box<dyn Connection>, job: DbJobId) {
    let sql = format!(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = '{}' \
         AND usename = current_user AND pid <> pg_backend_pid()",
        app_name(job)
    );
    if let Err(error) = conn.query(&sql, None) {
        tracing::warn!("the stopped job's server sessions could not be ended: {error}");
    }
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
    Ok(Endpoint::of(config, database))
}

/// What a restore file holds, from its first bytes.
pub(crate) fn what_file(file: &Path) -> Result<Archive, DbFailure> {
    let missing = |e: std::io::Error| {
        failure(
            DbFailureKind::NotFound,
            format!("{} cannot be read: {e}", file.display()),
        )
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

/// The tool folders the host settings name, by major version (`"16"` → a `bin` folder). Read at
/// each search, so a change in the settings counts at the next job.
pub type ToolDirs = Arc<dyn Fn() -> BTreeMap<String, String> + Send + Sync>;

static TOOL_DIRS: OnceLock<ToolDirs> = OnceLock::new();

/// Where [`find`] reads the configured tool folders from. Set once, by the coordinator.
pub fn set_tool_dirs(dirs: ToolDirs) {
    let _ = TOOL_DIRS.set(dirs);
}

/// The configured folders, the newest major version first. A key that is not a number goes last.
/// A folder that is not an absolute path is ignored: it would resolve against the host's working
/// folder.
fn configured_dirs() -> Vec<PathBuf> {
    let Some(dirs) = TOOL_DIRS.get() else {
        return Vec::new();
    };
    ordered_dirs(&dirs())
}

fn ordered_dirs(dirs: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut list: Vec<(u32, PathBuf)> = dirs
        .iter()
        .filter(|(_, dir)| Path::new(dir.trim()).is_absolute())
        .map(|(major, dir)| (major.trim().parse().unwrap_or(0), PathBuf::from(dir.trim())))
        .collect();
    list.sort_by_key(|b| std::cmp::Reverse(b.0));
    list.into_iter().map(|(_, dir)| dir).collect()
}

/// The three tools as [`find`] picks them for a server of `server`: for the window's dialog, which
/// gates and previews with them. A tool that is not found is not in the list.
pub fn found_tools(server: PgVersion) -> Vec<dump::FoundTool> {
    [Tool::PgDump, Tool::PgRestore, Tool::Psql]
        .into_iter()
        .filter_map(|tool| {
            let (path, version) = find(tool, server).ok()?;
            Some(dump::FoundTool {
                tool,
                path: path.to_string_lossy().to_string(),
                version,
            })
        })
        .collect()
}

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

/// `<bin> --version`, read. Each answer is kept for the binary's path and modification time, so
/// opening a dialog again runs no binary that did not change.
fn probe(bin: &Path) -> Option<PgVersion> {
    type Probes = HashMap<PathBuf, (Option<std::time::SystemTime>, Option<PgVersion>)>;
    static PROBES: LazyLock<Mutex<Probes>> = LazyLock::new(Default::default);
    let modified = std::fs::metadata(bin).and_then(|m| m.modified()).ok();
    let cached = |p: &Probes| {
        p.get(bin)
            .filter(|(at, _)| modified.is_some() && *at == modified)
            .map(|(_, v)| *v)
    };
    if let Some(version) = cached(
        &PROBES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    ) {
        return version;
    }
    let version = tool_command(bin)
        .arg("--version")
        .output()
        .ok()
        .and_then(|output| dump::tool_version(&String::from_utf8_lossy(&output.stdout)));
    PROBES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(bin.to_path_buf(), (modified, version));
    version
}

/// Every place `name` may be, in order: the configured folders ([`set_tool_dirs`]), `PATH`, then
/// the standard install folders, the newest version first. Each file once.
fn candidates(name: &str) -> Vec<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let mut dirs = configured_dirs();
    dirs.extend(
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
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
        found.sort_by_key(|b| std::cmp::Reverse(b.0));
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
        for base in [
            "C:\\Program Files\\PostgreSQL",
            "C:\\Program Files (x86)\\PostgreSQL",
        ] {
            dirs.extend(versions(base, ""));
        }
    } else {
        dirs.extend(versions("/usr/lib/postgresql", ""));
        dirs.extend(versions("/usr", "pgsql-"));
    }
    dirs
}

// ── the running tools ─────────────────────────────────────────────────────────────────────────

/// A running tool and the process group it leads.
struct Running {
    child: Child,
    group: kubiq_cells::process::Group,
}

/// Every running tool, so a quit can end them all.
static LIVE: LazyLock<Mutex<HashMap<u64, Arc<Mutex<Running>>>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(0);

fn live() -> MutexGuard<'static, HashMap<u64, Arc<Mutex<Running>>>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A running tool, in [`LIVE`] while it is held.
struct Live {
    key: u64,
    running: Arc<Mutex<Running>>,
}

impl Live {
    fn register(child: Child, group: kubiq_cells::process::Group) -> Self {
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let running = Arc::new(Mutex::new(Running { child, group }));
        live().insert(key, running.clone());
        Self { key, running }
    }

    fn running(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        live().remove(&self.key);
    }
}

/// End every backup or restore tool this process started, with its workers: SIGTERM to each
/// group, then SIGKILL to what is left after one second. For the quit and crash paths, next to
/// [`super::tunnel::kill_all_tunnels`].
pub fn kill_all() {
    let all: Vec<_> = live().drain().map(|(_, running)| running).collect();
    if all.is_empty() {
        return;
    }
    // A supervisor holds the lock only for one `try_wait` or one signal.
    fn lock(r: &Mutex<Running>) -> MutexGuard<'_, Running> {
        r.lock().unwrap_or_else(|e| e.into_inner())
    }
    for running in &all {
        let _ = lock(running).group.terminate();
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline
        && all
            .iter()
            .any(|r| matches!(lock(r).child.try_wait(), Ok(None)))
    {
        std::thread::sleep(POLL);
    }
    for running in &all {
        let mut running = lock(running);
        let _ = running.group.kill_tree();
        let _ = running.child.try_wait();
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
    /// Lines that say `error:` ([`dump::script_error`]): a line of a `psql` script failed.
    script_errors: usize,
    /// The script's own `\restrict` lines, whose errors do not count.
    excused: Vec<u64>,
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
        if dump::script_error(&line, &state.excused) {
            state.script_errors += 1;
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

    fn script_errors(&self) -> usize {
        self.state().script_errors
    }

    /// The script's own `\restrict` and `\unrestrict` line numbers.
    fn excuse(&self, lines: Vec<u64>) {
        self.state().excused = lines;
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
    fn the_tool_folders_go_newest_major_first() {
        let dirs = BTreeMap::from([
            ("9".to_string(), "/pg/9".to_string()),
            ("17".to_string(), " /pg/17 ".to_string()),
            ("16".to_string(), "".to_string()),
            ("15".to_string(), "pg/15".to_string()),
            ("x".to_string(), "/pg/x".to_string()),
        ]);
        let order: Vec<PathBuf> = ["/pg/17", "/pg/9", "/pg/x"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(ordered_dirs(&dirs), order);
    }

    #[test]
    fn a_scratch_folder_holds_a_copy_and_goes_away() {
        let source = Scratch::new().unwrap();
        let file = source.write("a.dump", "1\n2\n").unwrap();
        let scratch = Scratch::new().unwrap();
        let copy = scratch.copy_of(&file).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "1\n2\n");
        let dir = copy.parent().unwrap().to_path_buf();
        assert_ne!(dir, file.parent().unwrap());
        drop(scratch);
        assert!(!dir.exists() && file.exists());
    }

    #[test]
    fn a_restore_file_stays_in_the_project() {
        let project = Scratch::new().unwrap();
        let inside = project.write("a.sql", "select 1;").unwrap();
        let outside = Scratch::new().unwrap().write("b.sql", "x").unwrap();
        let root = project.0.as_path();
        assert!(resolve_restore(root, "a.sql").is_ok());
        assert!(resolve_restore(root, &inside.to_string_lossy()).is_ok());
        assert!(resolve_restore(root, &outside.to_string_lossy()).is_err());
        assert!(resolve_restore(root, "../x.sql").is_err());
        assert!(resolve_restore(Path::new(""), &inside.to_string_lossy()).is_err());
        assert!(resolve_restore(root, "/dev/zero").is_err());
        let text = read_restore_file(root, "a.sql").unwrap();
        assert!(matches!(text, dump::RestoreFile::Script(s) if s == "select 1;"));
    }

    #[test]
    fn a_relative_file_lands_in_the_project() {
        let project = Path::new("/work/shop");
        assert_eq!(
            resolve(project, " backups/a.dump ").unwrap(),
            PathBuf::from("/work/shop/backups/a.dump")
        );
        assert_eq!(
            resolve(project, "/tmp/a.dump").unwrap(),
            PathBuf::from("/tmp/a.dump")
        );
        assert!(resolve(project, " ").is_err());
        assert!(resolve(Path::new(""), "a.dump").is_err());
    }

    #[test]
    fn the_endpoint_is_the_dialled_one() {
        let mut config = ConnectionConfig::new(kubiq_db::conn::DbKind::Postgres);
        config.host = Some("127.0.0.1".into());
        config.port = Some(40123);
        config.user = Some("app".into());
        config.ssl = kubiq_db::conn::SslMode::Require;
        config.password = Some("secret".into());
        let e = endpoint(&config, "shop").unwrap();
        assert_eq!(
            (e.host.as_str(), e.port, e.sslmode),
            ("127.0.0.1", 40123, Some("require"))
        );
        assert!(endpoint(&config, " ").is_err());
    }

    #[test]
    fn the_output_counts_script_errors() {
        let out = Output::new(
            ProjectId::generate(),
            DbJobId::generate(),
            Mailbox::nowhere(),
            true,
        );
        out.excuse(vec![1]);
        out.push("SET".into());
        out.push("psql:f.sql:1: error: backslash commands are restricted".into());
        out.push("psql:f.sql:5: error: backslash commands are restricted".into());
        out.push("psql:f.sql:9: ERROR:  relation \"t\" already exists".into());
        assert_eq!(out.script_errors(), 2);
        assert!(out.last_error().unwrap().contains("already exists"));
        let (lines, omitted) = out.finish();
        assert_eq!((lines.len(), omitted), (4, 0));
        assert_eq!(lines[0].line(), "SET");
    }
}
