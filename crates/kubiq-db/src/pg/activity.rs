//! The Activity panel's model: the client sessions, the locks, the prepared transactions and the
//! cumulative counters of one server, read in one round (`driver/postgres/activity.rs`).
//!
//! The counters are cumulative. A rate (transactions per second) is the difference of two
//! samples, so the reader of two snapshots computes it ([`tps`]).

use serde::{Deserialize, Serialize};

/// One round of the Activity panel. `database` `None` in the request reads every database.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgActivity {
    /// The client backends (`pg_stat_activity`, `backend_type = 'client backend'`), by pid.
    pub sessions: Vec<PgSession>,
    /// The locks held or awaited by other sessions (`pg_locks`), waiting ones first.
    pub locks: Vec<PgLock>,
    /// The prepared transactions (`pg_prepared_xacts`), oldest first.
    pub prepared: Vec<PgPrepared>,
    pub stats: PgActivityStats,
    /// Every database that accepts connections, for the database choice.
    pub databases: Vec<String>,
}

/// One client session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgSession {
    pub pid: i32,
    pub user: Option<String>,
    /// `application_name`; empty when the client set none.
    pub application: String,
    pub database: Option<String>,
    /// The client address; `None` for a Unix socket.
    pub client: Option<String>,
    /// `active`, `idle`, `idle in transaction`, `idle in transaction (aborted)`, `fastpath function
    /// call`, `disabled`. `None` when the reader may not see it.
    pub state: Option<String>,
    pub wait_event_type: Option<String>,
    pub wait_event: Option<String>,
    /// Seconds since the open transaction began.
    pub xact_secs: Option<f64>,
    /// Seconds since the current or last query began.
    pub query_secs: Option<f64>,
    /// Seconds since `state` last changed.
    pub state_secs: Option<f64>,
    /// The current or last query. Empty when the reader may not see it.
    pub query: String,
    /// `pg_blocking_pids(pid)`: the sessions this one waits for.
    pub blocked_by: Vec<i32>,
    /// The session that read this round: Kubiq's own.
    pub own: bool,
}

impl PgSession {
    /// The session is running a statement.
    pub fn is_active(&self) -> bool {
        self.state.as_deref() == Some("active")
    }

    /// The session is idle with an open transaction.
    pub fn idle_in_transaction(&self) -> bool {
        self.state
            .as_deref()
            .is_some_and(|s| s.starts_with("idle in transaction"))
    }

    /// The seconds the duration column shows: the running query's, or the time in the state.
    pub fn duration_secs(&self) -> Option<f64> {
        if self.is_active() {
            self.query_secs
        } else {
            self.state_secs
        }
    }

    /// The wait as one label, `Lock: transactionid`.
    pub fn wait(&self) -> Option<String> {
        match (&self.wait_event_type, &self.wait_event) {
            (Some(kind), Some(event)) => Some(format!("{kind}: {event}")),
            (Some(kind), None) => Some(kind.clone()),
            (None, Some(event)) => Some(event.clone()),
            (None, None) => None,
        }
    }
}

/// One lock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgLock {
    pub pid: i32,
    pub database: Option<String>,
    /// The relation name in the reading database, else its oid. `None` for a lock on no relation.
    pub relation: Option<String>,
    /// `relation`, `transactionid`, `virtualxid`, `tuple`, `advisory`, …
    pub lock_type: String,
    /// `AccessShareLock`, `RowExclusiveLock`, …
    pub mode: String,
    pub granted: bool,
}

/// One prepared transaction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgPrepared {
    pub gid: String,
    pub owner: String,
    pub database: String,
    /// When it was prepared, as text.
    pub prepared: String,
    pub transaction: String,
}

/// The cumulative counters of `pg_stat_database`, summed over the databases read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgActivityStats {
    /// `xact_commit + xact_rollback`.
    pub transactions: i64,
    pub blocks_hit: i64,
    pub blocks_read: i64,
    pub temp_files: i64,
    pub temp_bytes: i64,
    /// The server's clock when the round was read, in seconds since the epoch.
    pub sampled_at: f64,
}

impl PgActivityStats {
    /// The share of block reads served from the buffer cache, in percent. `None` before any read.
    pub fn hit_percent(&self) -> Option<f64> {
        let total = self.blocks_hit + self.blocks_read;
        (total > 0).then(|| self.blocks_hit as f64 * 100.0 / total as f64)
    }
}

/// Transactions per second between two samples of the same scope. `None` when the clock did not
/// move forward or the counters went back (a statistics reset).
pub fn tps(before: &PgActivityStats, after: &PgActivityStats) -> Option<f64> {
    let secs = after.sampled_at - before.sampled_at;
    let done = after.transactions - before.transactions;
    (secs > 0.0 && done >= 0).then(|| done as f64 / secs)
}

/// The statement that cancels the running query of `pid` (`terminate` false), or ends its session.
pub fn signal_sql(pid: i32, terminate: bool) -> String {
    let function = if terminate {
        "pg_terminate_backend"
    } else {
        "pg_cancel_backend"
    };
    format!("SELECT pg_catalog.{function}({pid})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(transactions: i64, sampled_at: f64) -> PgActivityStats {
        PgActivityStats {
            transactions,
            sampled_at,
            ..PgActivityStats::default()
        }
    }

    #[test]
    fn tps_is_the_difference_over_the_time() {
        assert_eq!(tps(&at(1000, 10.0), &at(1500, 12.0)), Some(250.0));
        assert_eq!(tps(&at(1000, 10.0), &at(1000, 10.0)), None);
        assert_eq!(tps(&at(1000, 10.0), &at(10, 12.0)), None);
    }

    #[test]
    fn hit_percent_and_signals() {
        let stats = PgActivityStats {
            blocks_hit: 99,
            blocks_read: 1,
            ..PgActivityStats::default()
        };
        assert_eq!(stats.hit_percent(), Some(99.0));
        assert_eq!(PgActivityStats::default().hit_percent(), None);
        assert_eq!(signal_sql(42, false), "SELECT pg_catalog.pg_cancel_backend(42)");
        assert_eq!(signal_sql(42, true), "SELECT pg_catalog.pg_terminate_backend(42)");
    }

    #[test]
    fn a_session_says_its_duration_and_wait() {
        let mut s = PgSession {
            state: Some("active".into()),
            query_secs: Some(3.0),
            state_secs: Some(9.0),
            wait_event_type: Some("Lock".into()),
            wait_event: Some("transactionid".into()),
            ..PgSession::default()
        };
        assert_eq!(s.duration_secs(), Some(3.0));
        assert_eq!(s.wait().as_deref(), Some("Lock: transactionid"));
        s.state = Some("idle in transaction".into());
        assert!(s.idle_in_transaction() && !s.is_active());
        assert_eq!(s.duration_secs(), Some(9.0));
    }
}
