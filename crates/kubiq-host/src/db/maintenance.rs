//! A maintenance job: one `VACUUM`, `ANALYZE`, `REINDEX` or `CLUSTER`, on the admin session of a
//! connection.
//!
//! The admin session is a session of its own (`Key::Admin`), never a tab's and never the tree's,
//! so a long `VACUUM FULL` does not stop the Activity poll. It never opens a transaction, so the
//! statement runs in autocommit, which `VACUUM` and `REINDEX … CONCURRENTLY` need.
//!
//! The host renders the statement for the server's own version (`server_version_num`). The
//! server's notices arrive through [`Connection::execute_noticed`] while the statement runs; a
//! ticker thread sends them to the window in batches ([`Message::DbJobOutput`]). A Stop is the
//! run's cancel handle: `pg_cancel_backend` on this session's backend, from a side session.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kubiq_db::driver::{Connection, NoticeSink};
use kubiq_db::pg::maintenance::{MaintenanceAction, MaintenanceTarget, PgNotice};
use kubiq_db::pg::version::PgVersion;
use kubiq_db::{DbError, ExecOptions};
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::{DbFailure, DbFailureKind};
use kubiq_proto::ids::{DbJobId, DbQueryId, ProjectId};
use kubiq_proto::messages::Message;

use super::jobs;
use super::session::Origin;

/// How often a running job's notices go to the window.
const BATCH: Duration = Duration::from_millis(250);
/// The most notice lines an agent's report carries.
const AGENT_LINES: usize = 200;

/// One maintenance job, as a session runs it.
pub struct Maintenance {
    pub job: DbJobId,
    /// The run its statement is armed with ([`super::session::Runs::begin_job`]).
    pub query: DbQueryId,
    pub database: Option<String>,
    pub target: MaintenanceTarget,
    pub action: MaintenanceAction,
    /// `None`: no limit; the window's Stop ends it.
    pub timeout: Option<Duration>,
    /// An agent's job answers here, once, rather than to a window.
    pub reply: Option<flume::Sender<MaintenanceReport>>,
}

/// How an agent's job went.
#[derive(Clone, Debug)]
pub struct MaintenanceReport {
    /// The statement run, when it got that far.
    pub statement: Option<String>,
    pub lines: Vec<PgNotice>,
    /// More lines arrived than the report carries.
    pub truncated: bool,
    pub result: Result<(), DbFailure>,
    pub elapsed_ms: u64,
}

impl Maintenance {
    /// The answer to a job that could not start.
    pub fn refuse(&self, o: &Origin, failure: DbFailure) -> Option<Message> {
        o.runs.end_job(self.job);
        if let Some(reply) = &self.reply {
            let _ = reply.send(MaintenanceReport {
                statement: None,
                lines: Vec::new(),
                truncated: false,
                result: Err(failure),
                elapsed_ms: 0,
            });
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
pub fn run(o: &Origin, conn: &mut Box<dyn Connection>, m: Maintenance) -> bool {
    let job = m.job;
    let started = Instant::now();
    let mut statement = None;
    let sink = Lines::new(o.project, job, o.reply.clone(), m.reply.is_some());
    let result = execute(o, conn, &m, &sink, &mut statement);
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    o.runs.end_job(job);
    let keep = result
        .as_ref()
        .map_or_else(|e| e.kind != DbFailureKind::Disconnected, |_| true);
    let (lines, truncated) = sink.finish();
    match m.reply {
        Some(reply) => {
            let _ = reply.send(MaintenanceReport {
                statement,
                lines,
                truncated,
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

fn execute(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    m: &Maintenance,
    sink: &Lines,
    statement: &mut Option<String>,
) -> Result<(), DbFailure> {
    jobs::require_advanced(o, &**conn)?;
    if conn.is_read_only() {
        return Err(DbFailure::new(
            DbFailureKind::ReadOnly,
            "read-only: this connection is read-only",
        ));
    }
    if let Some(db) = m.database.as_deref().filter(|d| !d.is_empty())
        && conn.current_database().as_deref() != Some(db)
    {
        conn.use_database(db).map_err(|e| jobs::failure(&e))?;
    }
    let version = server_version(conn)?;
    let sql = m
        .action
        .render(&m.target, version)
        .map_err(|e| DbFailure::new(DbFailureKind::Query, e))?;
    *statement = Some(sql.clone());
    if m.reply.is_none() {
        o.say(Message::DbJobStarted {
            project_id: o.project,
            conn: o.conn,
            job: m.job,
            statement: sql.clone(),
        });
    }
    if o.runs.arm(m.query, conn.cancel_handle()) {
        return Err(DbFailure::new(
            DbFailureKind::Cancelled,
            DbError::Cancelled.to_string(),
        ));
    }
    let opts = ExecOptions {
        read_only: false,
        timeout: m.timeout,
        row_limit: None,
        secret: false,
    };
    let ticker = sink.tick();
    let begun = Instant::now();
    let outcome = conn
        .execute_noticed(&sql, &opts, sink.handle())
        .map(|_| ())
        .map_err(|e| jobs::failure(&e));
    ticker.stop();
    jobs::log(o, &sql, begun, None, outcome.as_ref().err());
    outcome
}

/// `server_version_num` of the session.
fn server_version(conn: &mut Box<dyn Connection>) -> Result<PgVersion, DbFailure> {
    let rows = conn
        .query("SHOW server_version_num", Some(1))
        .map_err(|e| jobs::failure(&e))?;
    rows.rows
        .first()
        .and_then(|row| row.first())
        .and_then(|cell| PgVersion::from_num(&cell.to_string()))
        .ok_or_else(|| DbFailure::new(DbFailureKind::Query, "the server did not say its version"))
}

/// The notices of one job: batched for a window, kept (capped) for an agent.
#[derive(Clone)]
struct Lines(Arc<LinesInner>);

struct LinesInner {
    project: ProjectId,
    job: DbJobId,
    reply: Mailbox,
    /// An agent's job keeps its lines rather than sending them.
    keep: bool,
    state: Mutex<LinesState>,
}

#[derive(Default)]
struct LinesState {
    pending: Vec<PgNotice>,
    kept: Vec<PgNotice>,
    truncated: bool,
}

impl Lines {
    fn new(project: ProjectId, job: DbJobId, reply: Mailbox, keep: bool) -> Self {
        Self(Arc::new(LinesInner {
            project,
            job,
            reply,
            keep,
            state: Mutex::new(LinesState::default()),
        }))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, LinesState> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn handle(&self) -> NoticeSink {
        let lines = self.clone();
        Arc::new(move |notice| lines.push(notice))
    }

    fn push(&self, notice: PgNotice) {
        let mut state = self.state();
        if !self.0.keep {
            state.pending.push(notice);
        } else if state.kept.len() < AGENT_LINES {
            state.kept.push(notice);
        } else {
            state.truncated = true;
        }
    }

    /// Send what arrived since the last batch.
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

    /// A thread that flushes every [`BATCH`] while the statement runs. An agent's job has none.
    fn tick(&self) -> Ticker {
        let stop = Arc::new(AtomicBool::new(false));
        if !self.0.keep {
            let (lines, stopped) = (self.clone(), stop.clone());
            let spawned = std::thread::Builder::new()
                .name("kubiq-db-job-log".into())
                .spawn(move || {
                    while !stopped.load(Ordering::Acquire) {
                        std::thread::sleep(BATCH);
                        lines.flush();
                    }
                });
            if let Err(error) = spawned {
                tracing::warn!("a database job's log could not start a thread: {error}");
            }
        }
        Ticker(stop)
    }

    /// The last batch, sent; an agent's lines, taken.
    fn finish(&self) -> (Vec<PgNotice>, bool) {
        self.flush();
        let mut state = self.state();
        (std::mem::take(&mut state.kept), state.truncated)
    }
}

struct Ticker(Arc<AtomicBool>);

impl Ticker {
    fn stop(self) {
        self.0.store(true, Ordering::Release);
    }
}
