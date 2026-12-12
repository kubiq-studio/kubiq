//! The Activity panel of an advanced PostgreSQL connection: the last round the host read
//! (`DbActivity`), the counters' history for the sparklines, the toolbar's choices, the selected
//! session and the Cancel or Terminate question.
//!
//! **One panel per connection**, keyed `dbactivity:<conn>`. **The panel polls only while it is
//! drawn and not paused.** The render marks the panel drawn ([`DbActivityTab::mark_drawn`]); a
//! request clears the mark. The window's poll loop asks again only for a panel drawn since its
//! last request, so a hidden panel stops after one more round.
//!
//! The counters are cumulative: a rate is the difference of two rounds of the same scope. A
//! change of database starts the history again.

use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use kubiq_db::pg::activity::{self, PgActivity, PgActivityStats, PgLock, PgPrepared, PgSession};
use kubiq_proto::db::DbFailure;
use kubiq_proto::ids::{DbConnId, DbQueryId};

use super::table::describe_failure;

/// What every Activity panel key starts with.
const ACTIVITY_PREFIX: &str = "dbactivity:";

/// The poll intervals offered, in seconds. The default is the second.
pub const INTERVALS: [u64; 5] = [1, 2, 5, 10, 30];
/// The rounds a sparkline shows.
pub const HISTORY: usize = 30;
/// A running query or an open transaction older than this gets the warning edge.
pub const LONG_SECS: f64 = 60.0;

/// The panel key of one connection's Activity panel: `dbactivity:<conn>`.
pub fn db_activity_key(conn: DbConnId) -> String {
    format!("{ACTIVITY_PREFIX}{conn}")
}

/// The connection an Activity panel key names.
pub fn db_activity_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(ACTIVITY_PREFIX)?.parse::<DbConnId>().ok()
}

/// The three lists under the stat tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityView {
    #[default]
    Sessions,
    Locks,
    Prepared,
}

impl ActivityView {
    pub const ALL: [ActivityView; 3] = [
        ActivityView::Sessions,
        ActivityView::Locks,
        ActivityView::Prepared,
    ];
}

/// The toolbar's open choice list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityMenu {
    Database,
    Interval,
}

/// One round, as the sparklines draw it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub sessions: usize,
    pub active: usize,
    /// `None` for the first round of a scope.
    pub tps: Option<f64>,
    pub hit: Option<f64>,
    pub temp_bytes: i64,
}

/// The Cancel or Terminate question, with what it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalAsk {
    pub pid: i32,
    pub terminate: bool,
    pub user: String,
    pub application: String,
    pub database: String,
    pub query: String,
    pub in_transaction: bool,
}

/// One connection's Activity panel.
pub struct DbActivityTab {
    pub key: String,
    pub conn: DbConnId,
    /// The `DbActivity` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    /// When the last `DbActivity` went.
    pub asked_at: Option<Instant>,
    /// The last round that arrived.
    pub activity: Option<PgActivity>,
    /// Why the last round failed. The last good round stays on screen under it.
    pub error: Option<String>,
    /// The counters of the round before, for the rate.
    pub previous: Option<PgActivityStats>,
    pub history: VecDeque<Sample>,
    /// `None`: every database.
    pub database: Option<String>,
    /// Idle sessions are not listed.
    pub hide_idle: bool,
    /// Matched, lowercase, against the pid, the user, the application, the database and the query.
    pub filter: String,
    pub view: ActivityView,
    /// Seconds between rounds, one of [`INTERVALS`].
    pub interval: u64,
    pub paused: bool,
    pub selected: Option<i32>,
    pub menu: Option<ActivityMenu>,
    pub confirm: Option<SignalAsk>,
    /// The `DbSignalBackend` whose reply is still wanted.
    pub signal_request: Option<DbQueryId>,
    /// Set by the render, cleared by a request: the panel was drawn since it last asked.
    pub drawn: Cell<bool>,
    /// The widgets this panel owns, built in `render`. Opaque here.
    pub widgets: Option<Box<dyn Any>>,
}

impl DbActivityTab {
    pub fn new(conn: DbConnId) -> Self {
        Self {
            key: db_activity_key(conn),
            conn,
            request: None,
            asked_at: None,
            activity: None,
            error: None,
            previous: None,
            history: VecDeque::new(),
            database: None,
            hide_idle: false,
            filter: String::new(),
            view: ActivityView::Sessions,
            interval: INTERVALS[1],
            paused: false,
            selected: None,
            menu: None,
            confirm: None,
            signal_request: None,
            drawn: Cell::new(true),
            widgets: None,
        }
    }

    /// The render calls this: the panel is on screen.
    pub fn mark_drawn(&self) {
        self.drawn.set(true);
    }

    /// Whether the poll should ask again at `now`: drawn since the last request, not paused,
    /// nothing in flight, and the interval passed.
    pub fn due(&self, now: Instant) -> bool {
        !self.paused
            && self.request.is_none()
            && self.drawn.get()
            && self
                .asked_at
                .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(self.interval))
    }

    /// A `DbActivity` went.
    pub fn asked(&mut self, request: DbQueryId, now: Instant) {
        self.request = Some(request);
        self.asked_at = Some(now);
        self.drawn.set(false);
    }

    /// Take a `DbActivityResult`. Answers whether it was the wanted one.
    pub fn accept(
        &mut self,
        request: DbQueryId,
        result: Result<Box<PgActivity>, DbFailure>,
    ) -> bool {
        if self.request != Some(request) {
            return false;
        }
        self.request = None;
        match result {
            Ok(round) => {
                let tps = self
                    .previous
                    .as_ref()
                    .and_then(|before| activity::tps(before, &round.stats));
                self.history.push_back(Sample {
                    sessions: round.sessions.len(),
                    active: round.sessions.iter().filter(|s| s.is_active()).count(),
                    tps,
                    hit: round.stats.hit_percent(),
                    temp_bytes: round.stats.temp_bytes,
                });
                while self.history.len() > HISTORY {
                    self.history.pop_front();
                }
                self.previous = Some(round.stats.clone());
                self.error = None;
                self.activity = Some(*round);
            }
            Err(failure) => self.error = Some(describe_failure(&failure)),
        }
        true
    }

    /// Narrow to one database, or every one. The history starts again.
    pub fn set_database(&mut self, database: Option<String>) {
        if self.database == database {
            return;
        }
        self.database = database;
        self.history.clear();
        self.previous = None;
        self.asked_at = None;
        self.drawn.set(true);
    }

    /// The sessions the list shows, after Hide idle and the filter. Kubiq's own session stays.
    pub fn visible_sessions(&self) -> Vec<&PgSession> {
        let needle = self.filter.trim().to_lowercase();
        self.sessions()
            .iter()
            .filter(|s| !self.hide_idle || s.own || s.state.as_deref() != Some("idle"))
            .filter(|s| needle.is_empty() || session_matches(s, &needle))
            .collect()
    }

    pub fn sessions(&self) -> &[PgSession] {
        self.activity.as_ref().map_or(&[], |a| &a.sessions)
    }

    pub fn locks(&self) -> &[PgLock] {
        self.activity.as_ref().map_or(&[], |a| &a.locks)
    }

    pub fn prepared(&self) -> &[PgPrepared] {
        self.activity.as_ref().map_or(&[], |a| &a.prepared)
    }

    pub fn session(&self, pid: i32) -> Option<&PgSession> {
        self.sessions().iter().find(|s| s.pid == pid)
    }

    pub fn selected_session(&self) -> Option<&PgSession> {
        self.session(self.selected?)
    }

    /// The last sample, for the tiles.
    pub fn last(&self) -> Option<&Sample> {
        self.history.back()
    }

    /// The last rate the history holds.
    pub fn last_tps(&self) -> Option<f64> {
        self.history.iter().rev().find_map(|s| s.tps)
    }

    /// Ask before signalling `pid`. `None` when the session is not listed.
    pub fn ask_signal(&mut self, pid: i32, terminate: bool) -> bool {
        let Some(s) = self.session(pid) else {
            return false;
        };
        self.confirm = Some(SignalAsk {
            pid,
            terminate,
            user: s.user.clone().unwrap_or_default(),
            application: s.application.clone(),
            database: s.database.clone().unwrap_or_default(),
            query: s.query.clone(),
            in_transaction: s.xact_secs.is_some(),
        });
        true
    }

    /// The relation the blocker of `waiting` holds a lock on: one `waiting` also locks, else the
    /// first relation the blocker holds.
    pub fn held_relation(&self, blocker: i32, waiting: i32) -> Option<&str> {
        let held = || {
            self.locks()
                .iter()
                .filter(|l| l.pid == blocker && l.granted)
                .filter_map(|l| l.relation.as_deref())
        };
        held()
            .find(|rel| {
                self.locks()
                    .iter()
                    .any(|l| l.pid == waiting && l.relation.as_deref() == Some(*rel))
            })
            .or_else(|| held().next())
    }

    /// The lock `pid` waits for, if any.
    pub fn awaited_lock(&self, pid: i32) -> Option<&PgLock> {
        self.locks().iter().find(|l| l.pid == pid && !l.granted)
    }

    /// The detail strip's line for `s`: `4121 · app@api · active for 2m24s · blocked by 4133 (idle
    /// in transaction, holds a lock on orders) · waits for ShareLock`.
    pub fn summary(&self, s: &PgSession) -> String {
        let mut parts = vec![
            s.pid.to_string(),
            format!(
                "{}@{}",
                s.user.as_deref().unwrap_or("?"),
                if s.application.is_empty() {
                    "?"
                } else {
                    &s.application
                }
            ),
        ];
        let state = s.state.as_deref().unwrap_or("unknown");
        parts.push(match s.duration_secs() {
            Some(secs) => format!("{state} for {}", duration(secs)),
            None => state.to_string(),
        });
        if let Some(&blocker) = s.blocked_by.first() {
            let mut why = Vec::new();
            if let Some(state) = self.session(blocker).and_then(|b| b.state.as_deref()) {
                why.push(state.to_string());
            }
            if let Some(rel) = self.held_relation(blocker, s.pid) {
                why.push(format!("holds a lock on {rel}"));
            }
            parts.push(match why.is_empty() {
                true => format!("blocked by {blocker}"),
                false => format!("blocked by {blocker} ({})", why.join(", ")),
            });
        }
        if let Some(lock) = self.awaited_lock(s.pid) {
            parts.push(format!("waits for {}", lock.mode));
        }
        parts.join(" \u{b7} ")
    }

    /// What "Ask agent" sends about the selected session: its facts, the chain that blocks it and
    /// where to read more.
    pub fn agent_prompt(&self, connection: &str) -> Option<String> {
        let s = self.selected_session()?;
        let mut text = format!(
            "On the PostgreSQL connection '{connection}', look at session {}: {}.\n\nIts query:\n```sql\n{}\n```\n",
            s.pid,
            self.summary(s),
            s.query
        );
        for pid in &s.blocked_by {
            if let Some(b) = self.session(*pid) {
                text.push_str(&format!(
                    "\nThe blocking session {pid} ({}) runs:\n```sql\n{}\n```\n",
                    self.summary(b),
                    b.query
                ));
            }
        }
        text.push_str(
            "\nRead the sessions and locks with the list_activity tool of kubiq-sql-read. \
             Explain what is happening and what I should do.",
        );
        Some(text)
    }
}

fn session_matches(s: &PgSession, needle: &str) -> bool {
    s.pid.to_string().contains(needle)
        || s.user
            .as_deref()
            .is_some_and(|u| u.to_lowercase().contains(needle))
        || s.application.to_lowercase().contains(needle)
        || s.database
            .as_deref()
            .is_some_and(|d| d.to_lowercase().contains(needle))
        || s.query.to_lowercase().contains(needle)
}

/// A duration as the list writes it: `0.3s`, `41s`, `2m24s`, `1h05m`.
pub fn duration(secs: f64) -> String {
    let secs = secs.max(0.0);
    if secs < 10.0 {
        return format!("{secs:.1}s");
    }
    let whole = secs as u64;
    match whole {
        0..60 => format!("{whole}s"),
        60..3600 => format!("{}m{:02}s", whole / 60, whole % 60),
        _ => format!("{}h{:02}m", whole / 3600, (whole % 3600) / 60),
    }
}

/// A byte count: `0 B`, `512 B`, `4.0 kB`, `12.3 MB`, `1.2 GB`.
pub fn bytes(n: i64) -> String {
    let n = n.max(0) as f64;
    match n {
        n if n < 1024.0 => format!("{n:.0} B"),
        n if n < 1024.0 * 1024.0 => format!("{:.1} kB", n / 1024.0),
        n if n < 1024.0 * 1024.0 * 1024.0 => format!("{:.1} MB", n / (1024.0 * 1024.0)),
        n => format!("{:.1} GB", n / (1024.0 * 1024.0 * 1024.0)),
    }
}

/// A rate: `840`, `1.2k`.
pub fn rate(tps: f64) -> String {
    if tps >= 1000.0 {
        format!("{:.1}k", tps / 1000.0)
    } else {
        format!("{tps:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::db::DbFailureKind;

    fn session(pid: i32, state: &str, user: &str, query: &str) -> PgSession {
        PgSession {
            pid,
            user: Some(user.into()),
            application: "api".into(),
            database: Some("shop".into()),
            state: Some(state.into()),
            query: query.into(),
            query_secs: Some(134.0),
            state_secs: Some(362.0),
            ..PgSession::default()
        }
    }

    fn round(transactions: i64, at: f64) -> Box<PgActivity> {
        let mut blocked = session(4121, "active", "app", "UPDATE orders SET x = 1");
        blocked.blocked_by = vec![4133];
        let mut holder = session(4133, "idle in transaction", "app", "SELECT * FROM orders FOR UPDATE");
        holder.xact_secs = Some(400.0);
        let mut own = session(4160, "active", "postgres", "SELECT … pg_stat_activity");
        own.own = true;
        Box::new(PgActivity {
            sessions: vec![
                blocked,
                holder,
                session(4152, "idle", "etl", "SELECT 1"),
                own,
            ],
            locks: vec![
                PgLock {
                    pid: 4121,
                    relation: Some("orders".into()),
                    mode: "RowExclusiveLock".into(),
                    granted: true,
                    ..PgLock::default()
                },
                PgLock {
                    pid: 4121,
                    mode: "ShareLock".into(),
                    lock_type: "transactionid".into(),
                    granted: false,
                    ..PgLock::default()
                },
                PgLock {
                    pid: 4133,
                    relation: Some("orders".into()),
                    mode: "RowShareLock".into(),
                    granted: true,
                    ..PgLock::default()
                },
            ],
            stats: PgActivityStats {
                transactions,
                sampled_at: at,
                blocks_hit: 99,
                blocks_read: 1,
                ..PgActivityStats::default()
            },
            ..PgActivity::default()
        })
    }

    fn tab() -> DbActivityTab {
        DbActivityTab::new(DbConnId::generate())
    }

    fn take(tab: &mut DbActivityTab, r: Result<Box<PgActivity>, DbFailure>) {
        let request = DbQueryId::generate();
        tab.asked(request, Instant::now());
        assert!(tab.accept(request, r));
    }

    #[test]
    fn keys_round_trip() {
        let conn = DbConnId::generate();
        assert_eq!(db_activity_from_key(&db_activity_key(conn)), Some(conn));
        assert_eq!(db_activity_from_key("dbroles:x"), None);
    }

    #[test]
    fn the_rate_comes_from_two_rounds() {
        let mut t = tab();
        take(&mut t, Ok(round(1000, 10.0)));
        assert_eq!(t.last().unwrap().tps, None);
        assert_eq!(t.last().unwrap().sessions, 4);
        assert_eq!(t.last().unwrap().active, 2);
        take(&mut t, Ok(round(1500, 12.0)));
        assert_eq!(t.last_tps(), Some(250.0));
        assert_eq!(t.last().unwrap().hit, Some(99.0));
        // a new scope starts the history again
        t.set_database(Some("shop".into()));
        assert!(t.history.is_empty() && t.previous.is_none());
        take(&mut t, Ok(round(9000, 14.0)));
        assert_eq!(t.last_tps(), None);
    }

    #[test]
    fn a_failure_keeps_the_last_round() {
        let mut t = tab();
        take(&mut t, Ok(round(1, 1.0)));
        take(
            &mut t,
            Err(DbFailure::new(DbFailureKind::Disconnected, "gone")),
        );
        assert_eq!(t.error.as_deref(), Some("gone"));
        assert_eq!(t.sessions().len(), 4);
        // a stale reply is not taken
        assert!(!t.accept(DbQueryId::generate(), Ok(round(1, 1.0))));
    }

    #[test]
    fn hide_idle_and_the_filter_narrow_the_list() {
        let mut t = tab();
        take(&mut t, Ok(round(1, 1.0)));
        assert_eq!(t.visible_sessions().len(), 4);
        t.hide_idle = true;
        let pids: Vec<i32> = t.visible_sessions().iter().map(|s| s.pid).collect();
        assert_eq!(pids, vec![4121, 4133, 4160]);
        t.filter = "FOR UPDATE".into();
        assert_eq!(t.visible_sessions()[0].pid, 4133);
        t.filter = "4160".into();
        assert_eq!(t.visible_sessions().len(), 1);
        t.filter = "postgres".into();
        assert_eq!(t.visible_sessions()[0].pid, 4160);
    }

    #[test]
    fn the_poll_asks_only_when_drawn_and_not_paused() {
        let mut t = tab();
        let now = Instant::now();
        assert!(t.due(now));
        let request = DbQueryId::generate();
        t.asked(request, now);
        assert!(!t.due(now + Duration::from_secs(5)), "in flight");
        t.accept(request, Ok(round(1, 1.0)));
        assert!(!t.due(now + Duration::from_secs(5)), "not drawn since");
        t.mark_drawn();
        assert!(!t.due(now + Duration::from_secs(1)), "the interval has not passed");
        assert!(t.due(now + Duration::from_secs(2)));
        t.paused = true;
        assert!(!t.due(now + Duration::from_secs(9)));
    }

    #[test]
    fn the_summary_names_the_blocker_and_the_lock() {
        let mut t = tab();
        take(&mut t, Ok(round(1, 1.0)));
        let s = t.session(4121).unwrap().clone();
        assert_eq!(
            t.summary(&s),
            "4121 \u{b7} app@api \u{b7} active for 2m14s \u{b7} blocked by 4133 (idle in transaction, holds a lock on orders) \u{b7} waits for ShareLock"
        );
        t.selected = Some(4121);
        let prompt = t.agent_prompt("prod").unwrap();
        assert!(prompt.contains("'prod'") && prompt.contains("FOR UPDATE"));
        assert!(prompt.contains("list_activity"));
        assert!(t.ask_signal(4133, true));
        let ask = t.confirm.clone().unwrap();
        assert!(ask.terminate && ask.in_transaction && ask.user == "app");
        assert!(!t.ask_signal(1, false));
    }

    #[test]
    fn formats() {
        assert_eq!(duration(0.31), "0.3s");
        assert_eq!(duration(41.0), "41s");
        assert_eq!(duration(144.0), "2m24s");
        assert_eq!(duration(3900.0), "1h05m");
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(4096), "4.0 kB");
        assert_eq!(rate(1234.0), "1.2k");
        assert_eq!(rate(84.4), "84");
    }
}
