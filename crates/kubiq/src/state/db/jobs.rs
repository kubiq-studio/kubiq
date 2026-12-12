//! The Jobs panel's list: the maintenance jobs this window started, in memory only.
//!
//! A job is filed the moment Run is pressed, under the `DbJobId` the window minted, so it shows
//! before the host answers. `DbJobStarted` puts the exact statement in, `DbJobOutput` appends the
//! server's notices, and `DbJobFinished` ends it. A reply for a job the list no longer holds is
//! dropped. Nothing here is saved: a new window starts with an empty list.

use std::time::Instant;

use kubiq_db::pg::maintenance::PgNotice;
use kubiq_proto::db::{DbFailure, DbFailureKind};
use kubiq_proto::ids::{DbConnId, DbJobId};

/// The most notice lines one job keeps. Older lines go first.
pub const MAX_LINES: usize = 5_000;

/// Where a job stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobState {
    Running,
    Done,
    /// The error, as `<what failed>: <cause>` wants its cause.
    Failed(String),
    Cancelled,
}

impl JobState {
    pub fn word(&self) -> &'static str {
        match self {
            JobState::Running => "running",
            JobState::Done => "done",
            JobState::Failed(_) => "failed",
            JobState::Cancelled => "cancelled",
        }
    }

    pub fn finished(&self) -> bool {
        *self != JobState::Running
    }
}

/// One job.
#[derive(Clone, Debug)]
pub struct DbJob {
    pub id: DbJobId,
    pub conn: DbConnId,
    /// The statement: the window's own rendering until `DbJobStarted` gives the host's.
    pub statement: String,
    pub lines: Vec<PgNotice>,
    pub state: JobState,
    /// When Run was pressed: the elapsed time while it runs.
    pub started: Instant,
    /// The statement's run time, once the host said.
    pub elapsed_ms: Option<u64>,
    /// Stop was pressed and the answer has not come.
    pub stopping: bool,
}

impl DbJob {
    /// Seconds to show: the host's figure once finished, else the time since Run.
    pub fn seconds(&self) -> f64 {
        match self.elapsed_ms {
            Some(ms) => ms as f64 / 1_000.0,
            None => self.started.elapsed().as_secs_f64(),
        }
    }
}

/// The list, newest first, and the job whose log is on screen.
#[derive(Default)]
pub struct DbJobs {
    pub list: Vec<DbJob>,
    pub selected: Option<DbJobId>,
}

impl DbJobs {
    /// A job the window just asked for. It becomes the one on screen.
    pub fn start(&mut self, id: DbJobId, conn: DbConnId, statement: String) {
        self.list.insert(
            0,
            DbJob {
                id,
                conn,
                statement,
                lines: Vec::new(),
                state: JobState::Running,
                started: Instant::now(),
                elapsed_ms: None,
                stopping: false,
            },
        );
        self.selected = Some(id);
    }

    pub fn get(&self, id: DbJobId) -> Option<&DbJob> {
        self.list.iter().find(|job| job.id == id)
    }

    fn get_mut(&mut self, id: DbJobId) -> Option<&mut DbJob> {
        self.list.iter_mut().find(|job| job.id == id)
    }

    /// The job on screen: the selected one, else the newest.
    pub fn shown(&self) -> Option<&DbJob> {
        self.selected
            .and_then(|id| self.get(id))
            .or_else(|| self.list.first())
    }

    pub fn started(&mut self, id: DbJobId, statement: String) -> bool {
        self.get_mut(id).map(|job| job.statement = statement).is_some()
    }

    pub fn output(&mut self, id: DbJobId, lines: Vec<PgNotice>) -> bool {
        let Some(job) = self.get_mut(id) else {
            return false;
        };
        job.lines.extend(lines);
        let over = job.lines.len().saturating_sub(MAX_LINES);
        job.lines.drain(..over);
        true
    }

    /// The end of a job. Answers it as it now stands, for the notification.
    pub fn finished(
        &mut self,
        id: DbJobId,
        result: Result<(), DbFailure>,
        elapsed_ms: u64,
    ) -> Option<&DbJob> {
        let job = self.get_mut(id)?;
        job.stopping = false;
        job.elapsed_ms = Some(elapsed_ms);
        job.state = match result {
            Ok(()) => JobState::Done,
            Err(failure) if failure.kind == DbFailureKind::Cancelled => JobState::Cancelled,
            Err(failure) => JobState::Failed(failure.message),
        };
        Some(job)
    }

    /// Stop was pressed. Answers whether the job is still running, so a Stop is worth sending.
    pub fn stopping(&mut self, id: DbJobId) -> Option<DbConnId> {
        let job = self.get_mut(id).filter(|job| job.state == JobState::Running)?;
        job.stopping = true;
        Some(job.conn)
    }

    /// Drop every job that has ended.
    pub fn clear_finished(&mut self) {
        self.list.retain(|job| !job.state.finished());
        if self.selected.is_some_and(|id| self.get(id).is_none()) {
            self.selected = None;
        }
    }

    pub fn running(&self) -> usize {
        self.list
            .iter()
            .filter(|job| job.state == JobState::Running)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(text: &str) -> PgNotice {
        PgNotice {
            severity: "INFO".into(),
            message: text.into(),
        }
    }

    #[test]
    fn a_job_runs_streams_and_ends() {
        let mut jobs = DbJobs::default();
        let (a, b) = (DbJobId::generate(), DbJobId::generate());
        let conn = DbConnId::generate();
        jobs.start(a, conn, "VACUUM t".into());
        jobs.start(b, conn, "ANALYZE t".into());
        assert_eq!(jobs.shown().map(|job| job.id), Some(b));
        assert_eq!(jobs.running(), 2);
        assert!(jobs.started(a, "VACUUM public.t".into()));
        assert!(jobs.output(a, vec![notice("vacuuming")]));
        assert!(!jobs.output(DbJobId::generate(), vec![notice("stray")]));
        let done = jobs.finished(a, Ok(()), 4200).unwrap();
        assert_eq!((done.state.word(), done.seconds()), ("done", 4.2));
        let cancelled = DbFailure::new(DbFailureKind::Cancelled, "stopped");
        assert_eq!(jobs.stopping(b), Some(conn));
        jobs.finished(b, Err(cancelled), 10);
        assert_eq!(jobs.get(b).unwrap().state, JobState::Cancelled);
        assert_eq!(jobs.stopping(b), None, "an ended job is not stopped");
        jobs.clear_finished();
        assert!(jobs.list.is_empty());
        assert_eq!(jobs.selected, None);
    }

    #[test]
    fn the_log_keeps_its_newest_lines() {
        let mut jobs = DbJobs::default();
        let id = DbJobId::generate();
        jobs.start(id, DbConnId::generate(), "VACUUM".into());
        let many = (0..MAX_LINES + 3).map(|n| notice(&n.to_string())).collect();
        jobs.output(id, many);
        let job = jobs.get(id).unwrap();
        assert_eq!(job.lines.len(), MAX_LINES);
        assert_eq!(job.lines[0].message, "3");
    }
}
