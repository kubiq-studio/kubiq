//! An import or an export job: one `COPY … FROM STDIN` or `COPY … TO STDOUT`, on the admin
//! session of a connection (`Key::Admin`), like a maintenance job.
//!
//! The host reads or writes the file itself and streams it through the driver's COPY protocol
//! ([`Connection::copy_in`], [`Connection::copy_out`]). No server-side path and no external
//! program is involved, so a remote host and a tunnel work the same way. The path is a path on
//! the host's machine. A relative one is resolved against the project's folder.
//!
//! An import is one `COPY` statement in autocommit: every row goes in, or none does. With
//! `ON_ERROR ignore`, a row that does not convert is skipped and the others go in. An export is
//! written to a new file beside the target, `.<file>.<job>.part`, made with `create_new` so it
//! follows no link and meets no other export. It is renamed over the file only when the server has
//! sent every row, so a failed or stopped export leaves the old file as it was. An agent's export
//! (a job with a `reply`) never replaces a file: a target that is there is refused. An export of
//! a view, a materialized view, a foreign table or a partitioned table runs
//! `COPY (SELECT …) TO STDOUT`: the host asks the catalog for the relation's kind. Every export
//! runs inside a read-only transaction (the driver's `copy_out`), so a view's code cannot write.
//!
//! The server's notices during an import (the skipped-row lines of `ON_ERROR ignore`) are
//! captured as a maintenance job captures them: the window gets them as job output, and an
//! agent's report holds the first and the last of them.
//!
//! Progress goes to the window as [`Message::DbJobProgress`], at most every [`BATCH`]: the bytes
//! sent of the file's size on import, the bytes written on export. A Stop is seen between two
//! chunks ([`super::session::Runs::stopped`]). The Stop also cancels the server's statement. The end is one `INFO` line in the log, then `DbJobFinished`.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kubiq_db::DbError;
use kubiq_db::driver::Connection;
use kubiq_db::pg::copy::{CopyDirection, CopyOutcome, CopySource, CopySpec};
use kubiq_db::pg::maintenance::PgNotice;
use kubiq_db::pg::{qualified, quote_literal};
use kubiq_proto::db::{AdminFeature, DbFailure, DbFailureKind};
use kubiq_proto::ids::{DbJobId, DbQueryId};
use kubiq_proto::messages::Message;

use super::jobs;
use super::maintenance::{Lines, server_version};
use super::session::Origin;

/// How often a running copy says how far it is, and looks for a Stop.
const BATCH: Duration = Duration::from_millis(250);

/// One import or export, as a session runs it.
pub struct Copy {
    pub job: DbJobId,
    /// The run its statement is armed with ([`super::session::Runs::begin_job`]).
    pub query: DbQueryId,
    /// `None`: the database the connection opened on.
    pub database: Option<String>,
    pub spec: CopySpec,
    /// The file, already resolved ([`resolve_path`]).
    pub path: PathBuf,
    /// `None`: no limit; the window's Stop ends it.
    pub timeout: Option<Duration>,
    /// An agent's job answers here, once, rather than to a window.
    pub reply: Option<flume::Sender<CopyReport>>,
    /// An agent's import: the fingerprint its confirm showed (SHA-256 of the file's name, then
    /// its bytes). The bytes are hashed as they are sent, and a file whose hash differs at the
    /// end fails the `COPY` (`CopyFail`), so nothing it sent goes in.
    pub digest: Option<Vec<u8>>,
}

/// The import's file, hashed as it is read ([`Copy::digest`]). At the end of the file, a hash
/// that is not the confirmed one is a read error.
struct Checked<R> {
    inner: R,
    hasher: sha2::Sha256,
    digest: Vec<u8>,
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        } else if self.hasher.clone().finalize().as_slice() != self.digest.as_slice() {
            return Err(std::io::Error::other("the file changed after the confirm"));
        }
        Ok(n)
    }
}

/// How an agent's copy went.
#[derive(Clone, Debug)]
pub struct CopyReport {
    /// The statement run, when it got that far.
    pub statement: Option<String>,
    pub result: Result<CopyOutcome, DbFailure>,
    pub elapsed_ms: u64,
    /// The server's notices, as [`super::maintenance::MaintenanceReport::lines`] keeps them.
    pub lines: Vec<PgNotice>,
    /// How many notices were dropped between the first and the last ones.
    pub omitted: usize,
}

impl CopyReport {
    pub fn refused(failure: DbFailure) -> Self {
        Self {
            statement: None,
            result: Err(failure),
            elapsed_ms: 0,
            lines: Vec::new(),
            omitted: 0,
        }
    }
}

/// `path` on the host: an absolute path as it is, a relative one inside `project`.
pub fn resolve_path(project: &Path, path: &str) -> Result<PathBuf, DbFailure> {
    let path = path.trim();
    if path.is_empty() {
        return Err(DbFailure::new(
            DbFailureKind::Query,
            "the copy needs a file",
        ));
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    if project.as_os_str().is_empty() {
        return Err(DbFailure::new(
            DbFailureKind::Query,
            "a relative file path needs the project's folder, and the host does not know it",
        ));
    }
    Ok(project.join(path))
}

impl Copy {
    /// The answer to a job that could not start.
    pub fn refuse(&self, o: &Origin, failure: DbFailure) -> Option<Message> {
        o.runs.end_job(self.job);
        if let Some(reply) = &self.reply {
            let _ = reply.send(CopyReport::refused(failure));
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

/// Run the job and answer. Answers whether the connection is still good.
pub fn run(o: &Origin, conn: &mut Box<dyn Connection>, c: Copy) -> bool {
    let started = Instant::now();
    let mut statement = None;
    let lines = Lines::new(o.project, c.job, o.reply.clone(), c.reply.is_some());
    let result = execute(o, conn, &c, &lines, &mut statement);
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    o.runs.end_job(c.job);
    let keep = result
        .as_ref()
        .map_or_else(|e| e.kind != DbFailureKind::Disconnected, |_| true);
    // A window's notices go out here, before the summary line.
    let (kept, omitted) = lines.finish();
    match c.reply {
        Some(reply) => {
            let _ = reply.send(CopyReport {
                statement,
                result,
                elapsed_ms,
                lines: kept,
                omitted,
            });
        }
        None => {
            if let Ok(outcome) = &result {
                o.say(Message::DbJobOutput {
                    project_id: o.project,
                    job: c.job,
                    lines: vec![PgNotice {
                        severity: "INFO".into(),
                        message: summary(c.spec.direction, outcome),
                    }],
                });
            }
            o.say(Message::DbJobFinished {
                project_id: o.project,
                job: c.job,
                result: result.map(|_| ()),
                elapsed_ms,
            });
        }
    }
    keep
}

/// `120 rows imported, 4.1 MB read`, `4.1 MB written`.
pub fn summary(direction: CopyDirection, outcome: &CopyOutcome) -> String {
    let size = size(outcome.bytes);
    match (direction, outcome.rows) {
        (CopyDirection::Import, Some(rows)) => format!("{rows} rows imported, {size} read"),
        (CopyDirection::Import, None) => format!("{size} read"),
        (CopyDirection::Export, _) => format!("{size} written"),
    }
}

/// A byte count as a person reads it.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn file_failure(what: &str, path: &Path, error: std::io::Error) -> DbFailure {
    DbFailure::new(
        DbFailureKind::Query,
        format!("cannot {what} {}: {error}", path.display()),
    )
}

/// An agent's export writes a new file only.
fn refuse_existing(path: &Path) -> Result<(), DbFailure> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(DbFailure::new(
            DbFailureKind::Query,
            format!(
                "{} is there already: an agent's export does not replace a file",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// An export of a relation that `COPY … TO` cannot read by name (a view, a materialized view, a
/// foreign table, a partitioned table) becomes a [`CopySource::View`]: the builder writes its `SELECT`. An agent names
/// a view as a table, so the host asks the catalog. Any other spec is as it was.
fn readable_source(conn: &mut Box<dyn Connection>, spec: &CopySpec) -> Result<CopySpec, DbFailure> {
    let CopySource::Table {
        schema,
        name,
        columns,
    } = &spec.source
    else {
        return Ok(spec.clone());
    };
    if spec.direction != CopyDirection::Export {
        return Ok(spec.clone());
    }
    let rows = conn
        .query(
            &format!(
                "SELECT c.relkind::text FROM pg_catalog.pg_class c WHERE c.oid = to_regclass({})",
                quote_literal(&qualified(schema, name))
            ),
            Some(1),
        )
        .map_err(|e| jobs::failure(&e))?;
    let kind = rows
        .rows
        .first()
        .and_then(|row| row.first())
        .map(|cell| cell.to_string());
    let mut out = spec.clone();
    if matches!(kind.as_deref(), Some("v" | "m" | "f" | "p")) {
        out.source = CopySource::View {
            schema: schema.clone(),
            name: name.clone(),
            columns: columns.clone(),
        };
    }
    Ok(out)
}

fn execute(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    c: &Copy,
    lines: &Lines,
    statement: &mut Option<String>,
) -> Result<CopyOutcome, DbFailure> {
    jobs::require_advanced(o, &**conn, AdminFeature::Copy)?;
    let import = c.spec.direction == CopyDirection::Import;
    if import && conn.is_read_only() {
        return Err(DbFailure::new(
            DbFailureKind::ReadOnly,
            "read-only: this connection is read-only",
        ));
    }
    let database = c
        .database
        .clone()
        .filter(|d| !d.is_empty())
        .or_else(|| conn.home_database());
    if let Some(db) = database {
        conn.use_database(&db).map_err(|e| jobs::failure(&e))?;
    }
    let ms = c.timeout.map_or(0, |t| t.as_millis().max(1));
    conn.execute(&format!("SET statement_timeout = {ms}"))
        .map_err(|e| jobs::failure(&e))?;
    let version = server_version(conn)?;
    let spec = readable_source(conn, &c.spec)?;
    let sql = spec
        .render(version)
        .map_err(|e| DbFailure::new(DbFailureKind::Query, e))?;
    *statement = Some(sql.clone());

    // The file first: a file that cannot be opened is a refusal, not a started job.
    let keep_target = c.reply.is_some();
    let part = c.path.with_file_name(format!(
        ".{}.{}.part",
        c.path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        c.job
    ));
    let (mut source, mut sink, total) = if import {
        let file = File::open(&c.path).map_err(|e| file_failure("open", &c.path, e))?;
        let total = file.metadata().ok().map(|m| m.len());
        let source: Box<dyn Read> = match &c.digest {
            Some(digest) => {
                use sha2::Digest;
                let mut hasher = sha2::Sha256::new();
                hasher.update(c.path.file_name().unwrap_or_default().as_encoded_bytes());
                Box::new(Checked {
                    inner: file,
                    hasher,
                    digest: digest.clone(),
                })
            }
            None => Box::new(file),
        };
        (Some(source), None, total)
    } else {
        if keep_target {
            refuse_existing(&c.path)?;
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .map_err(|e| file_failure("create", &part, e))?;
        (None, Some(BufWriter::new(file)), None)
    };

    // A job stopped while queued ends here, never announced as started.
    if o.runs.arm(c.query, conn.cancel_handle()) {
        if sink.is_some() {
            drop(sink);
            let _ = std::fs::remove_file(&part);
        }
        return Err(DbFailure::new(
            DbFailureKind::Cancelled,
            DbError::Cancelled.to_string(),
        ));
    }
    if c.reply.is_none() {
        o.say(Message::DbJobStarted {
            project_id: o.project,
            conn: o.conn,
            job: c.job,
            statement: sql.clone(),
        });
    }

    let begun = Instant::now();
    let mut last = begun;
    let mut timed_out = false;
    let window = c.reply.is_none();
    let mut progress = |done: u64| -> bool {
        if last.elapsed() < BATCH {
            return true;
        }
        last = Instant::now();
        if window {
            lines.flush();
            o.say(Message::DbJobProgress {
                project_id: o.project,
                job: c.job,
                done,
                total,
            });
        }
        if c.timeout.is_some_and(|t| begun.elapsed() > t) {
            timed_out = true;
            return false;
        }
        !o.runs.stopped(c.query)
    };
    let outcome = match (&mut source, &mut sink) {
        (Some(file), _) => conn.copy_in(&sql, file, &mut progress, lines.handle()),
        (_, Some(file)) => conn.copy_out(&sql, file, &mut progress),
        _ => unreachable!("an import has a source, an export a sink"),
    };
    drop(sink);
    let outcome = match outcome {
        Ok(Some(outcome)) => Ok(outcome),
        Ok(None) => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "This engine has no COPY.",
        )),
        Err(DbError::Cancelled) if timed_out => Err(jobs::failure(&DbError::Timeout)),
        Err(e) => Err(jobs::failure(&e)),
    };
    let outcome = match outcome {
        Ok(done) if !import => (if keep_target {
            refuse_existing(&c.path)
        } else {
            Ok(())
        })
        .and_then(|()| {
            std::fs::rename(&part, &c.path)
                .map(|_| done)
                .map_err(|e| file_failure("write", &c.path, e))
        }),
        other => other,
    };
    if !import && outcome.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    if window && let Ok(done) = &outcome {
        o.say(Message::DbJobProgress {
            project_id: o.project,
            job: c.job,
            done: done.bytes,
            total: total.or(Some(done.bytes)),
        });
    }
    jobs::log(
        o,
        &sql,
        begun,
        outcome.as_ref().ok().and_then(|d| d.rows),
        outcome.as_ref().err(),
    );
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_path_lands_in_the_project() {
        let project = Path::new("/work/shop");
        assert_eq!(
            resolve_path(project, " data/orders.csv ").unwrap(),
            PathBuf::from("/work/shop/data/orders.csv")
        );
        assert_eq!(
            resolve_path(project, "/tmp/o.csv").unwrap(),
            PathBuf::from("/tmp/o.csv")
        );
        assert!(resolve_path(project, "  ").is_err());
        assert!(resolve_path(Path::new(""), "o.csv").is_err());
    }

    #[test]
    fn the_summary_says_rows_and_size() {
        let outcome = CopyOutcome {
            bytes: 3 * 1024 * 1024 / 2,
            rows: Some(120),
        };
        assert_eq!(
            summary(CopyDirection::Import, &outcome),
            "120 rows imported, 1.5 MB read"
        );
        assert_eq!(
            summary(
                CopyDirection::Export,
                &CopyOutcome {
                    bytes: 12,
                    rows: None
                }
            ),
            "12 B written"
        );
    }
}
