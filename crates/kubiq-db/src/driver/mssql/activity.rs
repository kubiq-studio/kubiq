//! The DMV read behind the Activity panel of SQL Server: the user sessions, the locks and the
//! server counters, in three queries, into the model PostgreSQL fills
//! ([`crate::pg::activity::PgActivity`]). One shape lets the panel, its state and the wire serve
//! both engines. The fields map so:
//!
//! | Field | SQL Server |
//! |---|---|
//! | `pid`, `own` | `session_id`, `session_id = @@SPID` |
//! | `user`, `application`, `client` | `login_name`, `program_name`, `client_net_address` |
//! | `state` | `active` with a request, `idle in transaction` with an open transaction, else `idle` |
//! | `wait_event_type` | the request's `wait_type` |
//! | `blocked_by` | the request's `blocking_session_id` |
//! | `backend_start` | `login_time`, ISO 8601 |
//! | `stats.transactions` | the cumulative `Batch Requests/sec` counter |
//! | `stats.blocks_hit`, `blocks_read` | `Buffer cache hit ratio` and its base, less the ratio |
//! | `stats.temp_bytes` | the tempdb space allocated now (not cumulative) |
//!
//! The counters are server-wide: a database choice narrows the sessions and the locks only.
//! SQL Server has no prepared transactions here, and the list stays empty. When the request asks,
//! a fourth query reads the heaviest cached statements ([`top_sql`]). The queries need
//! `VIEW SERVER STATE` and are unlogged. Every cell is cast to `nvarchar`, so the shaping is
//! tested without a server.

use super::props::{Row, flag, list, num, s, st};
use crate::model::Result;
use crate::mssql::quote_literal;
use crate::pg::activity::{
    LOCK_CAP, PgActivity, PgActivityStats, PgLock, PgSession, QUERY_CUT, TOP_CAP, TOP_QUERY_CUT,
    TopQuery, TopSort, redact_passwords,
};

/// Seconds from `from` to now, as text with three decimals.
fn since(from: &str) -> String {
    format!(
        "CAST(CAST(DATEDIFF_BIG(millisecond, {from}, SYSDATETIME()) / 1000.0 \
         AS decimal(19, 3)) AS nvarchar(30))"
    )
}

pub(super) fn sessions_sql(database: Option<&str>) -> String {
    let only = database
        .map(|db| {
            format!(
                " AND DB_NAME(COALESCE(r.database_id, s.database_id)) = {}",
                quote_literal(db)
            )
        })
        .unwrap_or_default();
    format!(
        "SELECT CAST(s.session_id AS nvarchar(11)), CAST(s.login_name AS nvarchar(128)), \
           CAST(s.program_name AS nvarchar(128)), \
           CAST(DB_NAME(COALESCE(r.database_id, s.database_id)) AS nvarchar(128)), \
           CAST(c.client_net_address AS nvarchar(48)), \
           CAST(CASE WHEN r.session_id IS NOT NULL THEN N'active' \
                     WHEN s.open_transaction_count > 0 THEN N'idle in transaction' \
                     ELSE N'idle' END AS nvarchar(30)), \
           CAST(r.wait_type AS nvarchar(60)), \
           (SELECT {xact} FROM (SELECT MIN(at.transaction_begin_time) AS b \
              FROM sys.dm_tran_session_transactions st \
              JOIN sys.dm_tran_active_transactions at ON at.transaction_id = st.transaction_id \
              WHERE st.session_id = s.session_id) x WHERE x.b IS NOT NULL), \
           {query}, {state}, \
           CAST(LEFT(t.text, {QUERY_CUT}) AS nvarchar({QUERY_CUT})), \
           CAST(NULLIF(r.blocking_session_id, 0) AS nvarchar(11)), \
           CAST(CASE WHEN s.session_id = @@SPID THEN 1 ELSE 0 END AS nvarchar(1)), \
           CONVERT(nvarchar(30), s.login_time, 126), \
           CAST(CASE WHEN s.open_transaction_count > 0 THEN 1 ELSE 0 END AS nvarchar(1)), \
           CAST(CASE WHEN LEN(t.text) > {QUERY_CUT} THEN 1 ELSE 0 END AS nvarchar(1)) \
         FROM sys.dm_exec_sessions s \
         LEFT JOIN sys.dm_exec_requests r ON r.session_id = s.session_id \
         LEFT JOIN sys.dm_exec_connections c \
           ON c.session_id = s.session_id AND c.parent_connection_id IS NULL \
         OUTER APPLY sys.dm_exec_sql_text(COALESCE(r.sql_handle, c.most_recent_sql_handle)) t \
         WHERE s.is_user_process = 1{only} ORDER BY s.session_id",
        xact = since("x.b"),
        query = since("r.start_time"),
        state = since("COALESCE(r.start_time, s.last_request_end_time, s.login_time)"),
    )
}

/// The locks of other sessions. The shared database lock every session holds is left out.
pub(super) fn locks_sql(database: Option<&str>) -> String {
    let only = database
        .map(|db| {
            format!(
                " AND DB_NAME(l.resource_database_id) = {}",
                quote_literal(db)
            )
        })
        .unwrap_or_default();
    format!(
        "SELECT TOP ({LOCK_CAP}) CAST(l.request_session_id AS nvarchar(11)), \
           CAST(DB_NAME(l.resource_database_id) AS nvarchar(128)), \
           CAST(CASE WHEN l.resource_type = N'OBJECT' THEN \
             OBJECT_SCHEMA_NAME(l.resource_associated_entity_id, l.resource_database_id) + N'.' \
             + OBJECT_NAME(l.resource_associated_entity_id, l.resource_database_id) END \
             AS nvarchar(300)), \
           CAST(l.resource_type AS nvarchar(60)), CAST(l.request_mode AS nvarchar(60)), \
           CAST(CASE WHEN l.request_status = N'GRANT' THEN 1 ELSE 0 END AS nvarchar(1)), \
           CAST(COUNT(*) OVER () AS nvarchar(11)) \
         FROM sys.dm_tran_locks l \
         WHERE l.request_session_id > 0 AND l.request_session_id <> @@SPID \
           AND NOT (l.resource_type = N'DATABASE' AND l.request_mode = N'S' \
                    AND l.request_status = N'GRANT'){only} \
         ORDER BY CASE WHEN l.request_status = N'GRANT' THEN 1 ELSE 0 END, \
           l.request_session_id"
    )
}

/// The server counters, the server's clock and the databases the login can open.
pub(super) const STATS_SQL: &str = "SELECT \
       CAST(SUM(CASE WHEN c.object_name LIKE N'%:SQL Statistics%' \
                      AND RTRIM(c.counter_name) = N'Batch Requests/sec' \
                     THEN c.cntr_value END) AS nvarchar(20)), \
       CAST(SUM(CASE WHEN c.object_name LIKE N'%:Buffer Manager%' \
                      AND RTRIM(c.counter_name) = N'Buffer cache hit ratio' \
                     THEN c.cntr_value END) AS nvarchar(20)), \
       CAST(SUM(CASE WHEN c.object_name LIKE N'%:Buffer Manager%' \
                      AND RTRIM(c.counter_name) = N'Buffer cache hit ratio base' \
                     THEN c.cntr_value END) AS nvarchar(20)), \
       CAST((SELECT SUM(u.allocated_extent_page_count) * 8192 \
             FROM tempdb.sys.dm_db_file_space_usage u) AS nvarchar(20)), \
       CAST(CAST(DATEDIFF_BIG(millisecond, '19700101', SYSUTCDATETIME()) / 1000.0 \
            AS decimal(19, 3)) AS nvarchar(30)), \
       (SELECT STRING_AGG(CAST(d.name AS nvarchar(max)), NCHAR(31)) WITHIN GROUP (ORDER BY d.name) \
        FROM sys.databases d WHERE d.state = 0 AND HAS_DBACCESS(d.name) = 1) \
     FROM sys.dm_os_performance_counters c";

/// The heaviest cached statements (`sys.dm_exec_query_stats`), the largest total of `sort` first.
/// The text is the statement's slice of its batch (`statement_start_offset`, `statement_end_offset`,
/// in bytes of UTF-16). The database is the plan's `dbid` attribute, so an ad hoc statement has
/// one too.
pub(super) fn top_sql(database: Option<&str>, sort: TopSort) -> String {
    let only = database
        .map(|db| format!(" WHERE DB_NAME(pa.dbid) = {}", quote_literal(db)))
        .unwrap_or_default();
    let order = match sort {
        TopSort::Cpu => "qs.total_worker_time",
        TopSort::Duration => "qs.total_elapsed_time",
        TopSort::Reads => "qs.total_logical_reads",
        TopSort::Executions => "qs.execution_count",
    };
    format!(
        "SELECT TOP ({TOP_CAP}) \
           CAST(LEFT(x.stmt, {TOP_QUERY_CUT}) AS nvarchar({TOP_QUERY_CUT})), \
           CAST(DB_NAME(pa.dbid) AS nvarchar(128)), \
           CAST(qs.execution_count AS nvarchar(20)), CAST(qs.total_worker_time AS nvarchar(20)), \
           CAST(qs.total_elapsed_time AS nvarchar(20)), \
           CAST(qs.total_logical_reads AS nvarchar(20)), \
           CONVERT(nvarchar(30), qs.last_execution_time, 126), \
           CAST(CASE WHEN LEN(x.stmt) > {TOP_QUERY_CUT} THEN 1 ELSE 0 END AS nvarchar(1)) \
         FROM sys.dm_exec_query_stats qs \
         CROSS APPLY sys.dm_exec_sql_text(qs.sql_handle) t \
         CROSS APPLY (SELECT CAST(a.value AS int) AS dbid \
                      FROM sys.dm_exec_plan_attributes(qs.plan_handle) a \
                      WHERE a.attribute = N'dbid') pa \
         CROSS APPLY (SELECT SUBSTRING(t.text, qs.statement_start_offset / 2 + 1, \
             (CASE WHEN qs.statement_end_offset = -1 THEN DATALENGTH(t.text) \
                   ELSE qs.statement_end_offset END - qs.statement_start_offset) / 2 + 1) \
             AS stmt) x{only} \
         ORDER BY {order} DESC"
    )
}

/// Read one round. `database` `None` reads every database. `top` reads the heaviest statements
/// too, in that order.
pub(super) fn read(
    database: Option<&str>,
    top: Option<TopSort>,
    mut rows: impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<PgActivity> {
    let sessions = rows(&sessions_sql(database))?.iter().map(session).collect();
    let lock_rows = rows(&locks_sql(database))?;
    let total = lock_rows
        .first()
        .and_then(|r| num(r, 6))
        .map_or(0, |n| n.max(0) as usize);
    let locks: Vec<PgLock> = lock_rows.iter().map(lock).collect();
    let locks_more = total.saturating_sub(locks.len());
    let (stats, databases) = rows(STATS_SQL)?.first().map(stats).unwrap_or_default();
    let top = match top {
        Some(sort) => rows(&top_sql(database, sort))?
            .iter()
            .map(top_query)
            .collect(),
        None => Vec::new(),
    };
    Ok(PgActivity {
        sessions,
        locks,
        locks_more,
        prepared: Vec::new(),
        stats,
        databases,
        top,
    })
}

fn top_query(r: &Row) -> TopQuery {
    TopQuery {
        query: redact_passwords(&st(r, 0)),
        query_truncated: flag(r, 7),
        database: s(r, 1),
        executions: num(r, 2).unwrap_or(0),
        cpu_us: num(r, 3).unwrap_or(0),
        duration_us: num(r, 4).unwrap_or(0),
        reads: num(r, 5).unwrap_or(0),
        last_run: s(r, 6),
    }
}

fn secs(r: &Row, i: usize) -> Option<f64> {
    s(r, i).and_then(|t| t.trim().parse().ok())
}

fn session(r: &Row) -> PgSession {
    PgSession {
        pid: num(r, 0).unwrap_or(0) as i32,
        user: s(r, 1),
        application: st(r, 2),
        database: s(r, 3),
        client: s(r, 4),
        state: s(r, 5),
        wait_event_type: s(r, 6),
        wait_event: None,
        xact_secs: secs(r, 7),
        query_secs: secs(r, 8),
        state_secs: secs(r, 9),
        query: redact_passwords(&st(r, 10)),
        blocked_by: num(r, 11)
            .filter(|n| *n > 0)
            .map(|n| vec![n as i32])
            .unwrap_or_default(),
        own: flag(r, 12),
        backend_start: s(r, 13),
        in_transaction: flag(r, 14),
        query_truncated: flag(r, 15),
    }
}

fn lock(r: &Row) -> PgLock {
    PgLock {
        pid: num(r, 0).unwrap_or(0) as i32,
        prepared: None,
        database: s(r, 1),
        relation: s(r, 2),
        lock_type: st(r, 3),
        mode: st(r, 4),
        granted: flag(r, 5),
    }
}

fn stats(r: &Row) -> (PgActivityStats, Vec<String>) {
    let ratio = num(r, 1).unwrap_or(0);
    let base = num(r, 2).unwrap_or(0);
    (
        PgActivityStats {
            transactions: num(r, 0).unwrap_or(0),
            blocks_hit: ratio,
            blocks_read: (base - ratio).max(0),
            temp_files: 0,
            temp_bytes: num(r, 3).unwrap_or(0),
            sampled_at: secs(r, 4).unwrap_or(0.0),
        },
        list(r, 5),
    )
}

/// The batch that ends session `pid` with `KILL`, only if it is still the session the caller saw:
/// a user session, not the session that runs the batch, not `reader` (the session that reads the
/// activity, when the kill runs on another one), logged in at `login_time` when given, and in
/// `database` when given. One batch, so nothing comes between the check and the kill. Its one
/// row (none when `pid` is gone) is read by [`kill_outcome`].
pub fn kill_sql(
    pid: i32,
    login_time: Option<&str>,
    reader: Option<i32>,
    database: Option<&str>,
) -> String {
    let own = match reader {
        Some(reader) => format!("(@@SPID, {reader})"),
        None => "(@@SPID)".to_string(),
    };
    let start = login_time
        .map(|t| {
            format!(
                " AND CONVERT(nvarchar(30), s.login_time, 126) = {}",
                quote_literal(t)
            )
        })
        .unwrap_or_default();
    let db = database
        .map(|d| format!(" AND DB_NAME(s.database_id) = {}", quote_literal(d)))
        .unwrap_or_default();
    format!(
        "DECLARE @user nvarchar(1), @own nvarchar(1), @kill nvarchar(1); \
         SELECT @user = CAST(s.is_user_process AS nvarchar(1)), \
           @own = CASE WHEN s.session_id IN {own} THEN N'1' ELSE N'0' END, \
           @kill = CASE WHEN s.is_user_process = 1 AND s.session_id NOT IN {own}{start}{db} \
                        THEN N'1' ELSE N'0' END \
         FROM sys.dm_exec_sessions s WHERE s.session_id = {pid}; \
         IF @kill = N'1' KILL {pid}; \
         SELECT @user, @own, @kill WHERE @user IS NOT NULL"
    )
}

/// The answer of [`kill_sql`], its row as text: whether the server ended the session (`false`: no
/// such session), or why nothing was done.
pub fn kill_outcome(pid: i32, row: Option<&[Option<String>]>) -> std::result::Result<bool, String> {
    let Some(row) = row else {
        return Ok(false);
    };
    let yes = |i: usize| row.get(i).cloned().flatten().is_some_and(|t| t == "1");
    if yes(1) {
        return Err(format!(
            "session {pid} is this session: Kubiq reads the activity on it. Nothing was killed."
        ));
    }
    if !yes(0) {
        return Err(format!(
            "session {pid} is a system session, not a user session. Nothing was killed."
        ));
    }
    if yes(2) {
        Ok(true)
    } else {
        Err(format!(
            "session {pid} now belongs to another login, or is on another database: it changed \
             after the activity was read. Nothing was killed. Read the activity again."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::props::SEP;
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells
            .iter()
            .map(|c| (!c.is_empty()).then(|| c.to_string()))
            .collect()
    }

    /// Answer each of the three queries by what it reads.
    fn canned(sql: &str) -> Result<Vec<Row>> {
        Ok(if sql.contains("dm_exec_sessions s") {
            vec![
                row(&[
                    "53",
                    "app",
                    "swingo-api",
                    "swingo",
                    "10.0.0.5",
                    "active",
                    "LCK_M_X",
                    "134.500",
                    "134.200",
                    "134.200",
                    "UPDATE orders SET x = 1",
                    "61",
                    "0",
                    "2026-01-01T10:00:00.123",
                    "1",
                    "0",
                ]),
                row(&[
                    "61",
                    "sa",
                    "kubiq",
                    "master",
                    "",
                    "idle",
                    "",
                    "",
                    "",
                    "12.000",
                    "CREATE LOGIN a WITH PASSWORD = N'pw'",
                    "",
                    "1",
                    "",
                    "0",
                    "1",
                ]),
            ]
        } else if sql.contains("dm_exec_query_stats") {
            vec![row(&[
                "SELECT * FROM orders WHERE id = @p1",
                "swingo",
                "40",
                "2000000",
                "5000000",
                "8000",
                "2026-01-01T10:00:00.123",
                "0",
            ])]
        } else if sql.contains("dm_tran_locks") {
            vec![
                row(&["53", "swingo", "", "KEY", "X", "0", "2003"]),
                row(&["61", "swingo", "dbo.orders", "OBJECT", "IX", "1", "2003"]),
            ]
        } else {
            vec![row(&[
                "1500",
                "99",
                "100",
                "65536",
                "1700000000.500",
                &format!("master{SEP}swingo"),
            ])]
        })
    }

    #[test]
    fn a_round_maps_every_part() {
        let a = read(None, None, canned).unwrap();
        assert_eq!(a.sessions.len(), 2);
        let s = &a.sessions[0];
        assert_eq!((s.pid, s.application.as_str()), (53, "swingo-api"));
        assert_eq!(s.client.as_deref(), Some("10.0.0.5"));
        assert!(s.is_active() && s.in_transaction && !s.own && !s.query_truncated);
        assert_eq!(s.wait().as_deref(), Some("LCK_M_X"));
        assert_eq!(s.blocked_by, vec![61]);
        assert_eq!((s.xact_secs, s.query_secs), (Some(134.5), Some(134.2)));
        assert_eq!(s.backend_start.as_deref(), Some("2026-01-01T10:00:00.123"));
        let own = &a.sessions[1];
        assert!(own.own && own.blocked_by.is_empty() && own.query_truncated);
        assert_eq!((own.client.as_deref(), own.xact_secs), (None, None));
        assert_eq!(own.state.as_deref(), Some("idle"));
        assert!(!own.query.contains("pw"), "{}", own.query);
        let l = &a.locks[0];
        assert_eq!((l.pid, l.relation.as_deref(), l.granted), (53, None, false));
        assert_eq!((l.lock_type.as_str(), l.mode.as_str()), ("KEY", "X"));
        assert_eq!(a.locks[1].relation.as_deref(), Some("dbo.orders"));
        assert_eq!(a.locks_more, 2001);
        assert!(a.prepared.is_empty());
        assert_eq!(a.stats.transactions, 1500);
        assert_eq!(a.stats.hit_percent(), Some(99.0));
        assert_eq!(a.stats.temp_bytes, 65536);
        assert_eq!(a.stats.sampled_at, 1_700_000_000.5);
        assert_eq!(a.databases, vec!["master", "swingo"]);
    }

    #[test]
    fn the_top_queries_come_only_when_asked_in_their_order() {
        let mut seen = Vec::new();
        let a = read(None, None, |sql| {
            seen.push(sql.to_string());
            canned(sql)
        })
        .unwrap();
        assert!(a.top.is_empty() && seen.len() == 3);
        let a = read(Some("it's"), Some(TopSort::Reads), canned).unwrap();
        let q = &a.top[0];
        assert_eq!(q.query, "SELECT * FROM orders WHERE id = @p1");
        assert_eq!((q.database.as_deref(), q.executions), (Some("swingo"), 40));
        assert_eq!(
            (q.cpu_us, q.duration_us, q.reads),
            (2_000_000, 5_000_000, 8000)
        );
        assert_eq!(q.per_run(q.cpu_us), Some(50_000.0));
        assert_eq!(q.last_run.as_deref(), Some("2026-01-01T10:00:00.123"));
        assert!(!q.query_truncated);
        for (sort, column) in [
            (TopSort::Cpu, "total_worker_time"),
            (TopSort::Duration, "total_elapsed_time"),
            (TopSort::Reads, "total_logical_reads"),
            (TopSort::Executions, "execution_count"),
        ] {
            let sql = top_sql(None, sort);
            assert!(
                sql.ends_with(&format!("ORDER BY qs.{column} DESC")),
                "{sql}"
            );
            assert!(sql.contains("TOP (50)") && !sql.contains("WHERE DB_NAME"));
        }
        let narrowed = top_sql(Some("it's"), TopSort::Cpu);
        assert!(
            narrowed.contains("WHERE DB_NAME(pa.dbid) = N'it''s'"),
            "{narrowed}"
        );
        assert!(narrowed.contains("statement_start_offset / 2 + 1"));
    }

    #[test]
    fn a_database_narrows_the_sessions_and_the_locks() {
        let mut seen = Vec::new();
        read(Some("it's"), None, |sql| {
            seen.push(sql.to_string());
            canned(sql)
        })
        .unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen[..2].iter().all(|sql| sql.contains("N'it''s'")));
        assert!(
            !seen[2].contains("N'it''s'"),
            "the counters are server-wide"
        );
        let all = sessions_sql(None) + &locks_sql(None);
        assert!(!all.contains("DB_NAME(COALESCE(r.database_id, s.database_id)) = N"));
    }

    #[test]
    fn a_failing_query_passes_through() {
        assert!(
            read(None, None, |_| Err(crate::model::DbError::Query(
                "no".into()
            )))
            .is_err()
        );
    }

    #[test]
    fn the_kill_checks_the_session_before_it_kills() {
        let sql = kill_sql(53, Some("2026-01-01T10:00:00.123"), Some(61), Some("it's"));
        assert!(sql.contains("IF @kill = N'1' KILL 53;"), "{sql}");
        assert!(sql.contains("NOT IN (@@SPID, 61)"), "{sql}");
        assert!(sql.contains("= N'2026-01-01T10:00:00.123'"), "{sql}");
        assert!(sql.contains("DB_NAME(s.database_id) = N'it''s'"), "{sql}");
        let bare = kill_sql(53, None, None, None);
        assert!(bare.contains("NOT IN (@@SPID)") && !bare.contains("login_time"));
    }

    #[test]
    fn the_kill_outcome_says_why_nothing_was_done() {
        let r = |cells: &[&str]| row(cells);
        assert_eq!(kill_outcome(53, None), Ok(false));
        assert_eq!(kill_outcome(53, Some(&r(&["1", "0", "1"]))), Ok(true));
        assert!(
            kill_outcome(53, Some(&r(&["1", "1", "0"])))
                .unwrap_err()
                .contains("this session")
        );
        assert!(
            kill_outcome(53, Some(&r(&["0", "0", "0"])))
                .unwrap_err()
                .contains("system")
        );
        assert!(
            kill_outcome(53, Some(&r(&["1", "0", "0"])))
                .unwrap_err()
                .contains("changed")
        );
    }
}
