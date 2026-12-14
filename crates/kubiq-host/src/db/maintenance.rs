//! A maintenance job: one `VACUUM`, `ANALYZE`, `REINDEX` or `CLUSTER`, on the admin session of a
//! connection.
//!
//! The admin session is a session of its own (`Key::Admin`), never a tab's and never the tree's,
//! so a long `VACUUM FULL` does not stop the Activity poll. It never opens a transaction, so the
//! statement runs in autocommit, which `VACUUM` and `REINDEX … CONCURRENTLY` need.
//!
//! Every job selects its database first: the one it names, else the database the connection
//! opened on. The admin session is shared by the jobs of one window (or of all agents), so a job
//! never inherits the database of the job before it.
//!
//! A window's job has no time limit. It runs under `SET statement_timeout = 0`, so a role or a
//! database default cannot end it. An agent's job runs under its own timeout.
//!
//! The host renders the statement for the server's own version (`server_version_num`). The
//! server's notices arrive through [`Connection::execute_noticed`] while the statement runs; a
//! ticker thread sends them to the window in batches ([`Message::DbJobOutput`]). The ticker is
//! stopped and joined, and the last batch sent, before `DbJobFinished`. A Stop is the run's cancel
//! handle: `pg_cancel_backend` on this session's backend, from a side session
//! ([`super::session::Runs::cancel_job`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kubiq_db::driver::{Connection, NoticeSink};
use kubiq_db::pg::maintenance::{MaintenanceAction, MaintenanceTarget, PgNotice};
use kubiq_db::pg::version::PgVersion;
use kubiq_db::{DbError, ExecOptions};
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::{AdminFeature, DbFailure, DbFailureKind};
use kubiq_proto::ids::{DbJobId, DbQueryId, ProjectId};
use kubiq_proto::messages::Message;

use super::jobs;
use super::session::Origin;

/// How often a running job's notices go to the window.
const BATCH: Duration = Duration::from_millis(250);
/// The first notice lines an agent's report keeps.
pub const REPORT_HEAD: usize = 100;
/// The last notice lines an agent's report keeps.
const REPORT_TAIL: usize = 100;

/// One maintenance job, as a session runs it.
pub struct Maintenance {
    pub job: DbJobId,
    /// The run its statement is armed with ([`super::session::Runs::begin_job`]).
    pub query: DbQueryId,
    /// `None`: the database the connection opened on.
    pub database: Option<String>,
    pub target: MaintenanceTarget,
    pub action: MaintenanceAction,
    /// `None`: no limit (`statement_timeout = 0`); the window's Stop ends it.
    pub timeout: Option<Duration>,
    /// An agent's job answers here, once, rather than to a window.
    pub reply: Option<flume::Sender<MaintenanceReport>>,
}

/// How an agent's job went.
#[derive(Clone, Debug)]
pub struct MaintenanceReport {
    /// The statement run, when it got that far.
    pub statement: Option<String>,
    /// The first [`REPORT_HEAD`] notices, then the last ones.
    pub lines: Vec<PgNotice>,
    /// How many notices were dropped between the first and the last ones.
    pub omitted: usize,
    pub result: Result<(), DbFailure>,
    pub elapsed_ms: u64,
}

impl MaintenanceReport {
    pub fn refused(failure: DbFailure) -> Self {
        Self {
            statement: None,
            lines: Vec::new(),
            omitted: 0,
            result: Err(failure),
            elapsed_ms: 0,
        }
    }

    /// The notices as text, with `… N lines omitted` where lines were dropped.
    pub fn notice_lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.lines.iter().map(PgNotice::line).collect();
        if self.omitted > 0 {
            let at = REPORT_HEAD.min(out.len());
            out.insert(at, format!("… {} lines omitted", self.omitted));
        }
        out
    }
}

impl Maintenance {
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
    let (lines, omitted) = sink.finish();
    match m.reply {
        Some(reply) => {
            let _ = reply.send(MaintenanceReport {
                statement,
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

fn execute(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    m: &Maintenance,
    sink: &Lines,
    statement: &mut Option<String>,
) -> Result<(), DbFailure> {
    jobs::require_advanced(o, &**conn, AdminFeature::Maintenance)?;
    if conn.is_read_only() {
        return Err(DbFailure::new(
            DbFailureKind::ReadOnly,
            "read-only: this connection is read-only",
        ));
    }
    let database = m
        .database
        .clone()
        .filter(|d| !d.is_empty())
        .or_else(|| conn.home_database());
    if let Some(db) = database {
        conn.use_database(&db).map_err(|e| jobs::failure(&e))?;
    }
    if m.timeout.is_none() {
        conn.execute("SET statement_timeout = 0")
            .map_err(|e| jobs::failure(&e))?;
    }
    let version = server_version(conn)?;
    let sql = m
        .action
        .render(&m.target, version)
        .map_err(|e| DbFailure::new(DbFailureKind::Query, e))?;
    *statement = Some(sql.clone());
    // A job stopped while queued ends here, never announced as started.
    if o.runs.arm(m.query, conn.cancel_handle()) {
        return Err(DbFailure::new(
            DbFailureKind::Cancelled,
            DbError::Cancelled.to_string(),
        ));
    }
    if m.reply.is_none() {
        o.say(Message::DbJobStarted {
            project_id: o.project,
            conn: o.conn,
            job: m.job,
            statement: sql.clone(),
        });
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
pub(super) fn server_version(conn: &mut Box<dyn Connection>) -> Result<PgVersion, DbFailure> {
    let rows = conn
        .query("SHOW server_version_num", Some(1))
        .map_err(|e| jobs::failure(&e))?;
    rows.rows
        .first()
        .and_then(|row| row.first())
        .and_then(|cell| PgVersion::from_num(&cell.to_string()))
        .ok_or_else(|| DbFailure::new(DbFailureKind::Query, "the server did not say its version"))
}

/// The notices of one job: batched for a window, kept (head and tail) for an agent.
#[derive(Clone)]
pub(super) struct Lines(Arc<LinesInner>);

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
    head: Vec<PgNotice>,
    tail: VecDeque<PgNotice>,
    omitted: usize,
}

impl Lines {
    pub(super) fn new(project: ProjectId, job: DbJobId, reply: Mailbox, keep: bool) -> Self {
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

    pub(super) fn handle(&self) -> NoticeSink {
        let lines = self.clone();
        Arc::new(move |notice| lines.push(notice))
    }

    fn push(&self, notice: PgNotice) {
        let mut state = self.state();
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

    /// Send what arrived since the last batch.
    pub(super) fn flush(&self) {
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
        let mut thread = None;
        if !self.0.keep {
            let (lines, stopped) = (self.clone(), stop.clone());
            let spawned = std::thread::Builder::new()
                .name("kubiq-db-job-log".into())
                .spawn(move || {
                    loop {
                        std::thread::park_timeout(BATCH);
                        if stopped.load(Ordering::Acquire) {
                            break;
                        }
                        lines.flush();
                    }
                });
            match spawned {
                Ok(handle) => thread = Some(handle),
                Err(error) => {
                    tracing::warn!("a database job's log could not start a thread: {error}")
                }
            }
        }
        Ticker { stop, thread }
    }

    /// The last batch, sent; an agent's lines, taken, with how many were dropped.
    pub(super) fn finish(&self) -> (Vec<PgNotice>, usize) {
        self.flush();
        let mut state = self.state();
        let mut lines = std::mem::take(&mut state.head);
        lines.extend(std::mem::take(&mut state.tail));
        (lines, state.omitted)
    }
}

struct Ticker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Ticker {
    /// Stop the thread and wait for it, so no batch goes out after this returns.
    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_report_keeps_the_head_and_the_tail() {
        let lines = Lines::new(
            ProjectId::generate(),
            DbJobId::generate(),
            Mailbox::nowhere(),
            true,
        );
        let total = REPORT_HEAD + REPORT_TAIL + 7;
        for n in 0..total {
            lines.push(PgNotice {
                severity: "INFO".into(),
                message: n.to_string(),
            });
        }
        let (kept, omitted) = lines.finish();
        assert_eq!((kept.len(), omitted), (REPORT_HEAD + REPORT_TAIL, 7));
        let report = MaintenanceReport {
            lines: kept,
            omitted,
            ..MaintenanceReport::refused(DbFailure::new(DbFailureKind::Query, "x"))
        };
        let text = report.notice_lines();
        assert_eq!(text[REPORT_HEAD - 1], format!("INFO: {}", REPORT_HEAD - 1));
        assert_eq!(text[REPORT_HEAD], "… 7 lines omitted");
        assert_eq!(text[REPORT_HEAD + 1], format!("INFO: {}", REPORT_HEAD + 7));
        assert_eq!(text.last().unwrap(), &format!("INFO: {}", total - 1));
    }
}
