//! The Activity panel of an advanced PostgreSQL or SQL Server connection: the last round the host
//! read (`DbActivity`), the counters' history for the sparklines, the toolbar's choices, the
//! selected session and the Cancel or Terminate question.
//!
//! **Both engines share one model** (`PgActivity`). [`DbActivityTab::engine`] says which one
//! filled it: SQL Server has no Prepared list and no Cancel (its one signal, `KILL`, ends the
//! session), and has a Top queries list. A round reads the heaviest statements only while that
//! list is on screen ([`DbActivityTab::wants_top`]).
//!
//! **One panel per connection**, keyed `dbactivity:<conn>`. **The panel polls only while it is
//! drawn and not paused.** The render marks the panel drawn ([`DbActivityTab::mark_drawn`]); a
//! request clears the mark. The window's poll loop asks again only for a panel drawn since its
//! last request, so a hidden panel stops after one more round.
//!
//! **A request that gets no reply is given up** after [`DbActivityTab::stall`], or at once when
//! the connection goes down, so the poll and the row actions never stop for good.
//!
//! The counters are cumulative: a rate is the difference of two rounds of the same scope. A
//! change of database starts the history again and drops the request in flight.

use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;
use web_time::Instant;

use kubiq_db::pg::activity::{
    self, PgActivity, PgActivityStats, PgLock, PgPrepared, PgSession, TopQuery, TopSort,
};
use kubiq_proto::db::{DbFailure, DbKind};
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
/// A request with no reply after this long (or three intervals, if longer) is given up, so the
/// poll and the row actions come back.
pub const STALL: Duration = Duration::from_secs(30);

/// The panel key of one connection's Activity panel: `dbactivity:<conn>`.
pub fn db_activity_key(conn: DbConnId) -> String {
    format!("{ACTIVITY_PREFIX}{conn}")
}

/// The connection an Activity panel key names.
pub fn db_activity_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(ACTIVITY_PREFIX)?.parse::<DbConnId>().ok()
}

/// The lists under the stat tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityView {
    #[default]
    Sessions,
    Locks,
    Prepared,
    /// The heaviest cached statements: SQL Server only.
    Top,
}

impl ActivityView {
    /// The lists an engine shows: PostgreSQL has prepared transactions, SQL Server the heaviest
    /// statements.
    pub fn of(engine: DbKind) -> &'static [ActivityView] {
        match engine {
            DbKind::MsSql => &[
                ActivityView::Sessions,
                ActivityView::Locks,
                ActivityView::Top,
            ],
            _ => &[
                ActivityView::Sessions,
                ActivityView::Locks,
                ActivityView::Prepared,
            ],
        }
    }
}

/// The toolbar's open choice list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityMenu {
    Database,
    Interval,
    /// The order of the Top queries list.
    Sort,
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
    /// The target's start, so a pid used again by another session is refused.
    pub backend_start: Option<String>,
    pub user: String,
    pub application: String,
    pub database: String,
    pub query: String,
    pub in_transaction: bool,
}

/// The text of one session, made once per round: the list's one line and the filter's lowercase
/// haystack.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionText {
    pub line: String,
    search: String,
}

impl SessionText {
    fn of(s: &PgSession) -> Self {
        let line = s.query.split_whitespace().collect::<Vec<_>>().join(" ");
        let search = [
            s.pid.to_string(),
            s.user.clone().unwrap_or_default(),
            s.application.clone(),
            s.database.clone().unwrap_or_default(),
            s.query.clone(),
        ]
        .join("\n")
        .to_lowercase();
        Self { line, search }
    }
}

/// One connection's Activity panel.
pub struct DbActivityTab {
    pub key: String,
    pub conn: DbConnId,
    /// The engine of the connection: PostgreSQL unless the state was made for SQL Server.
    pub engine: DbKind,
    /// The `DbActivity` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    /// When the last `DbActivity` went.
    pub asked_at: Option<Instant>,
    /// The last round that arrived.
    pub activity: Option<PgActivity>,
    /// The text of each session of `activity`, in its order.
    pub texts: Vec<SessionText>,
    /// Why the last round failed. The last good round stays on screen under it.
    pub error: Option<String>,
    /// The counters of the round before, for the rate, with the database they were read for.
    pub previous: Option<(Option<String>, PgActivityStats)>,
    pub history: VecDeque<Sample>,
    /// `None`: every database.
    pub database: Option<String>,
    /// Idle sessions are not listed.
    pub hide_idle: bool,
    /// Matched, lowercase, against the pid, the user, the application, the database and the query.
    pub filter: String,
    pub view: ActivityView,
    /// The order of the Top queries list.
    pub top_sort: TopSort,
    /// Seconds between rounds, one of [`INTERVALS`].
    pub interval: u64,
    pub paused: bool,
    pub selected: Option<i32>,
    pub menu: Option<ActivityMenu>,
    pub confirm: Option<SignalAsk>,
    /// The `DbSignalBackend` whose reply is still wanted.
    pub signal_request: Option<DbQueryId>,
    /// When the `DbSignalBackend` went.
    pub signal_at: Option<Instant>,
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
            engine: DbKind::Postgres,
            request: None,
            asked_at: None,
            activity: None,
            texts: Vec::new(),
            error: None,
            previous: None,
            history: VecDeque::new(),
            database: None,
            hide_idle: false,
            filter: String::new(),
            view: ActivityView::Sessions,
            top_sort: TopSort::Cpu,
            interval: INTERVALS[1],
            paused: false,
            selected: None,
            menu: None,
            confirm: None,
            signal_request: None,
            signal_at: None,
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

    /// How long a request may go without a reply: three intervals, at least [`STALL`].
    pub fn stall(&self) -> Duration {
        (Duration::from_secs(self.interval) * 3).max(STALL)
    }

    /// Give up a request that had no reply in [`Self::stall`]: its reply, if it ever comes, is
    /// not taken. The poll calls this on each tick.
    pub fn expire(&mut self, now: Instant) {
        let stall = self.stall();
        let late = |at: Option<Instant>| at.is_some_and(|at| now.duration_since(at) >= stall);
        if self.request.is_some() && late(self.asked_at) {
            self.request = None;
            self.drawn.set(true);
        }
        if self.signal_request.is_some() && late(self.signal_at) {
            self.signal_request = None;
        }
    }

    /// The connection went down (disconnected, failed, needs a password): nothing in flight will
    /// be answered. `why` shows over the last round.
    pub fn connection_lost(&mut self, why: Option<String>) {
        self.request = None;
        self.signal_request = None;
        self.drawn.set(true);
        if why.is_some() {
            self.error = why;
        }
    }

    /// A `DbSignalBackend` went.
    pub fn signalled(&mut self, request: DbQueryId, now: Instant) {
        self.signal_request = Some(request);
        self.signal_at = Some(now);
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
                // A rate needs two rounds of the same database.
                let tps = self
                    .previous
                    .as_ref()
                    .filter(|(scope, _)| *scope == self.database)
                    .and_then(|(_, before)| activity::tps(before, &round.stats));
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
                self.previous = Some((self.database.clone(), round.stats.clone()));
                self.error = None;
                self.texts = round.sessions.iter().map(SessionText::of).collect();
                self.activity = Some(*round);
            }
            Err(failure) => self.error = Some(describe_failure(&failure)),
        }
        true
    }

    /// Narrow to one database, or every one. The history starts again, and the reply to a
    /// request of the old database is not taken.
    pub fn set_database(&mut self, database: Option<String>) {
        if self.database == database {
            return;
        }
        self.database = database;
        self.history.clear();
        self.previous = None;
        self.request = None;
        self.asked_at = None;
        self.drawn.set(true);
    }

    /// The sessions the list shows, with their text, after Hide idle and the filter. Kubiq's own
    /// session stays.
    pub fn visible(&self) -> Vec<(&PgSession, &SessionText)> {
        let needle = self.filter.trim().to_lowercase();
        self.sessions()
            .iter()
            .zip(&self.texts)
            .filter(|(s, _)| !self.hide_idle || s.own || s.state.as_deref() != Some("idle"))
            .filter(|(_, t)| needle.is_empty() || t.search.contains(&needle))
            .collect()
    }

    pub fn visible_sessions(&self) -> Vec<&PgSession> {
        self.visible().into_iter().map(|(s, _)| s).collect()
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

    /// The order a round asks the heaviest statements in: only while their list is on screen.
    pub fn wants_top(&self) -> Option<TopSort> {
        (self.view == ActivityView::Top).then_some(self.top_sort)
    }

    /// Order the heaviest statements by `sort`. The reply to a request in the old order is not
    /// taken, and the poll asks again at once.
    pub fn set_top_sort(&mut self, sort: TopSort) {
        if self.top_sort == sort {
            return;
        }
        self.top_sort = sort;
        self.request = None;
        self.asked_at = None;
        self.drawn.set(true);
    }

    /// The heaviest statements the list shows, after the filter (matched against the text and
    /// the database).
    pub fn visible_top(&self) -> Vec<&TopQuery> {
        let needle = self.filter.trim().to_lowercase();
        self.activity
            .as_ref()
            .map_or(&[][..], |a| &a.top)
            .iter()
            .filter(|q| {
                needle.is_empty()
                    || q.query.to_lowercase().contains(&needle)
                    || q.database
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(&needle))
            })
            .collect()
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

    /// Whether the engine can cancel a session's query and keep the session: PostgreSQL only.
    pub fn can_cancel(&self) -> bool {
        self.engine != DbKind::MsSql
    }

    /// The engine's name, as a prompt or a question writes it.
    pub fn engine_name(&self) -> &'static str {
        match self.engine {
            DbKind::MsSql => "SQL Server",
            _ => "PostgreSQL",
        }
    }

    /// Ask before signalling `pid`. `false` when the session is not listed or is Kubiq's own, or
    /// for a cancel the engine cannot do.
    pub fn ask_signal(&mut self, pid: i32, terminate: bool) -> bool {
        if !terminate && !self.can_cancel() {
            return false;
        }
        let Some(s) = self.session(pid).filter(|s| !s.own) else {
            return false;
        };
        self.confirm = Some(SignalAsk {
            pid,
            terminate,
            backend_start: s.backend_start.clone(),
            user: s.user.clone().unwrap_or_default(),
            application: s.application.clone(),
            database: s.database.clone().unwrap_or_default(),
            query: s.query.clone(),
            in_transaction: s.in_transaction,
        });
        true
    }

    /// The session `ask` names is still in the latest round: same pid, same start, not Kubiq's.
    pub fn still_listed(&self, ask: &SignalAsk) -> bool {
        self.session(ask.pid)
            .is_some_and(|s| !s.own && s.backend_start == ask.backend_start)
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
        if s.blocked_by.first() == Some(&0) {
            parts.push("blocked by a prepared transaction".to_string());
        } else if let Some(&blocker) = s.blocked_by.first() {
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
            "On the {} connection '{connection}', look at session {}: {}.\n\nIts query:\n```sql\n{}\n```\n",
            self.engine_name(),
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

/// A count: `840`, `12.3k`, `4.5M`.
pub fn count(n: f64) -> String {
    match n.max(0.0) {
        n if n < 1000.0 => format!("{n:.0}"),
        n if n < 1_000_000.0 => format!("{:.1}k", n / 1000.0),
        n => format!("{:.1}M", n / 1_000_000.0),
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
        let mut holder = session(
            4133,
            "idle in transaction",
            "app",
            "SELECT * FROM orders FOR UPDATE",
        );
        holder.xact_secs = Some(400.0);
        holder.in_transaction = true;
        holder.backend_start = Some("1700000000.25".into());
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
        assert!(
            !t.due(now + Duration::from_secs(1)),
            "the interval has not passed"
        );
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
        assert!(!t.ask_signal(4160, false), "Kubiq's own session");
        // the pid was used again by another session
        assert!(t.still_listed(&ask));
        let mut reused = round(2, 2.0);
        reused.sessions[1].backend_start = Some("1700000999.5".into());
        take(&mut t, Ok(reused));
        assert!(!t.still_listed(&ask));
    }

    #[test]
    fn a_prepared_transaction_blocker_is_named() {
        let mut t = tab();
        let mut r = round(1, 1.0);
        r.sessions[0].blocked_by = vec![0];
        take(&mut t, Ok(r));
        let s = t.session(4121).unwrap().clone();
        assert!(t.summary(&s).contains("blocked by a prepared transaction"));
    }

    #[test]
    fn a_lost_reply_does_not_stop_the_poll() {
        let mut t = tab();
        let now = Instant::now();
        t.asked(DbQueryId::generate(), now);
        t.signalled(DbQueryId::generate(), now);
        t.expire(now + Duration::from_secs(10));
        assert!(t.request.is_some() && t.signal_request.is_some());
        t.expire(now + STALL);
        assert!(t.request.is_none() && t.signal_request.is_none());
        assert!(t.due(now + STALL));
        t.interval = 30;
        assert_eq!(t.stall(), Duration::from_secs(90));
        // a connection that goes down clears what is in flight
        t.asked(DbQueryId::generate(), now);
        t.connection_lost(Some("gone".into()));
        assert!(t.request.is_none() && t.error.as_deref() == Some("gone"));
    }

    #[test]
    fn a_database_change_drops_the_old_request() {
        let mut t = tab();
        let request = DbQueryId::generate();
        t.asked(request, Instant::now());
        t.set_database(Some("shop".into()));
        assert!(!t.accept(request, Ok(round(5, 5.0))));
        take(&mut t, Ok(round(1, 1.0)));
        // a previous round of another database gives no rate
        t.previous = Some((None, t.previous.take().unwrap().1));
        take(&mut t, Ok(round(500, 3.0)));
        assert_eq!(t.last_tps(), None);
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
        assert_eq!(count(840.0), "840");
        assert_eq!(count(12_345.0), "12.3k");
        assert_eq!(count(4_500_000.0), "4.5M");
    }

    #[test]
    fn the_top_list_is_read_only_while_it_shows_and_a_new_order_asks_again() {
        let mut tab = DbActivityTab::new(DbConnId::generate());
        tab.engine = DbKind::MsSql;
        assert_eq!(tab.wants_top(), None);
        tab.view = ActivityView::Top;
        assert_eq!(tab.wants_top(), Some(TopSort::Cpu));
        assert!(ActivityView::of(DbKind::MsSql).contains(&ActivityView::Top));
        assert!(!ActivityView::of(DbKind::Postgres).contains(&ActivityView::Top));
        let request = DbQueryId::generate();
        tab.asked(request, Instant::now());
        tab.set_top_sort(TopSort::Reads);
        assert_eq!(tab.wants_top(), Some(TopSort::Reads));
        assert!(tab.request.is_none() && tab.due(Instant::now()));
        let round = Box::new(PgActivity {
            top: vec![
                TopQuery {
                    query: "SELECT * FROM orders".into(),
                    database: Some("shop".into()),
                    ..TopQuery::default()
                },
                TopQuery {
                    query: "UPDATE stock SET n = 0".into(),
                    database: Some("ware".into()),
                    ..TopQuery::default()
                },
            ],
            ..PgActivity::default()
        });
        assert!(
            !tab.accept(request, Ok(round.clone())),
            "the old order is not taken"
        );
        let request = DbQueryId::generate();
        tab.asked(request, Instant::now());
        assert!(tab.accept(request, Ok(round)));
        assert_eq!(tab.visible_top().len(), 2);
        tab.filter = "WARE".into();
        assert_eq!(tab.visible_top()[0].query, "UPDATE stock SET n = 0");
        assert!(!tab.ask_signal(1, false), "SQL Server has no cancel");
    }
}
