//! The catalog read behind the Activity panel: the client sessions, the locks, the prepared
//! transactions and the cumulative counters, in four queries (PostgreSQL 13 to 18).
//! `database` narrows every part to one database. `pg_stat_activity`, `pg_locks` and
//! `pg_stat_database` are cluster-wide, so the read never changes the session's database.
//! The `rows` closure runs a query and returns its rows as text, so the shaping is tested
//! without a server.

use crate::model::Result;
use crate::pg::activity::{
    LOCK_CAP, PgActivity, PgActivityStats, PgLock, PgPrepared, PgSession, QUERY_CUT,
    redact_passwords,
};
use crate::pg::quote_literal;

type Row = Vec<Option<String>>;

/// Separator of the database list (the ASCII unit separator).
const SEP: char = '\u{1f}';

fn sessions_sql(database: Option<&str>) -> String {
    let only = database
        .map(|db| format!(" AND a.datname = {}", quote_literal(db)))
        .unwrap_or_default();
    format!(
        "SELECT a.pid::text, a.usename, a.application_name, a.datname, host(a.client_addr), \
           a.state, a.wait_event_type, a.wait_event, \
           extract(epoch FROM clock_timestamp() - a.xact_start)::text, \
           extract(epoch FROM clock_timestamp() - a.query_start)::text, \
           extract(epoch FROM clock_timestamp() - a.state_change)::text, \
           left(a.query, {QUERY_CUT}), \
           CASE WHEN a.wait_event_type = 'Lock' \
                THEN array_to_string(pg_catalog.pg_blocking_pids(a.pid), ',') END, \
           a.pid = pg_catalog.pg_backend_pid(), \
           extract(epoch FROM a.backend_start)::text, \
           (a.state LIKE 'idle in transaction%' \
            OR (a.state = 'active' AND a.xact_start < a.query_start)), \
           length(a.query) > {QUERY_CUT} \
         FROM pg_catalog.pg_stat_activity a \
         WHERE a.backend_type = 'client backend'{only} ORDER BY a.pid"
    )
}

/// A lock a prepared transaction holds has no pid. Its virtual transaction is the one of the
/// prepared transaction's own `transactionid` lock, whose `transactionid` names the row of
/// `pg_prepared_xacts`. (The virtual transaction is not `-1/<xid>`: the server gives each prepared
/// transaction a dummy backend.)
fn locks_sql(database: Option<&str>) -> String {
    let only = database
        .map(|db| {
            let db = quote_literal(db);
            format!(
                " AND (l.pid IN (SELECT pid FROM pg_catalog.pg_stat_activity WHERE datname = {db}) \
                  OR p.database = {db})"
            )
        })
        .unwrap_or_default();
    format!(
        "SELECT COALESCE(l.pid, 0)::text, d.datname, \
           CASE WHEN l.relation IS NULL THEN NULL \
                WHEN d.datname = current_database() THEN l.relation::regclass::text \
                ELSE l.relation::text END, \
           l.locktype, l.mode, l.granted, p.gid, count(*) OVER ()::text \
         FROM pg_catalog.pg_locks l LEFT JOIN pg_catalog.pg_database d ON d.oid = l.database \
         LEFT JOIN (SELECT x.virtualtransaction, px.gid, px.database \
                    FROM pg_catalog.pg_locks x JOIN pg_catalog.pg_prepared_xacts px \
                      ON x.locktype = 'transactionid' AND x.transactionid = px.transaction \
                    WHERE x.pid IS NULL) p \
           ON l.pid IS NULL AND l.virtualtransaction = p.virtualtransaction \
         WHERE ((l.pid IS NOT NULL AND l.pid <> pg_catalog.pg_backend_pid()) \
                OR p.gid IS NOT NULL){only} \
         ORDER BY l.granted, l.pid LIMIT {LOCK_CAP}"
    )
}

fn prepared_sql(database: Option<&str>) -> String {
    let only = database
        .map(|db| format!(" WHERE database = {}", quote_literal(db)))
        .unwrap_or_default();
    format!(
        "SELECT gid, owner, database, prepared::text, transaction::text \
         FROM pg_catalog.pg_prepared_xacts{only} ORDER BY prepared"
    )
}

fn stats_sql(database: Option<&str>) -> String {
    let only = database
        .map(|db| format!(" WHERE datname = {}", quote_literal(db)))
        .unwrap_or_default();
    format!(
        "SELECT COALESCE(sum(xact_commit + xact_rollback), 0)::text, \
           COALESCE(sum(blks_hit), 0)::text, COALESCE(sum(blks_read), 0)::text, \
           COALESCE(sum(temp_files), 0)::text, COALESCE(sum(temp_bytes), 0)::text, \
           extract(epoch FROM clock_timestamp())::text, \
           (SELECT string_agg(datname, chr(31) ORDER BY datname) FROM pg_catalog.pg_database \
            WHERE datallowconn AND NOT datistemplate) \
         FROM pg_catalog.pg_stat_database{only}"
    )
}

/// Read one round. `database` `None` reads every database.
pub fn read(
    database: Option<&str>,
    mut rows: impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<PgActivity> {
    let sessions = rows(&sessions_sql(database))?.iter().map(session).collect();
    let lock_rows = rows(&locks_sql(database))?;
    let total = lock_rows.first().map_or(0, |r| int(r, 7).max(0) as usize);
    let locks: Vec<PgLock> = lock_rows.iter().map(lock).collect();
    let locks_more = total.saturating_sub(locks.len());
    let prepared = rows(&prepared_sql(database))?
        .iter()
        .map(prepared)
        .collect();
    let stats_rows = rows(&stats_sql(database))?;
    let (stats, databases) = stats_rows.first().map(stats).unwrap_or_default();
    Ok(PgActivity {
        sessions,
        locks,
        locks_more,
        prepared,
        stats,
        databases,
        top: Vec::new(),
    })
}

fn s(r: &Row, i: usize) -> Option<String> {
    r.get(i).cloned().flatten()
}

fn st(r: &Row, i: usize) -> String {
    s(r, i).unwrap_or_default()
}

fn flag(r: &Row, i: usize) -> bool {
    s(r, i).is_some_and(|t| t == "t" || t == "true")
}

fn secs(r: &Row, i: usize) -> Option<f64> {
    s(r, i).and_then(|t| t.parse().ok())
}

fn int(r: &Row, i: usize) -> i64 {
    s(r, i).and_then(|t| t.parse().ok()).unwrap_or(0)
}

fn session(r: &Row) -> PgSession {
    PgSession {
        pid: int(r, 0) as i32,
        user: s(r, 1),
        application: st(r, 2),
        database: s(r, 3),
        client: s(r, 4),
        state: s(r, 5),
        wait_event_type: s(r, 6),
        wait_event: s(r, 7),
        xact_secs: secs(r, 8),
        query_secs: secs(r, 9),
        state_secs: secs(r, 10),
        query: redact_passwords(&st(r, 11)),
        query_truncated: flag(r, 16),
        blocked_by: st(r, 12)
            .split(',')
            .filter_map(|p| p.trim().parse().ok())
            .collect(),
        own: flag(r, 13),
        backend_start: s(r, 14),
        in_transaction: flag(r, 15),
    }
}

fn lock(r: &Row) -> PgLock {
    PgLock {
        pid: int(r, 0) as i32,
        prepared: s(r, 6),
        database: s(r, 1),
        relation: s(r, 2),
        lock_type: st(r, 3),
        mode: st(r, 4),
        granted: flag(r, 5),
    }
}

fn prepared(r: &Row) -> PgPrepared {
    PgPrepared {
        gid: st(r, 0),
        owner: st(r, 1),
        database: st(r, 2),
        prepared: st(r, 3),
        transaction: st(r, 4),
    }
}

fn stats(r: &Row) -> (PgActivityStats, Vec<String>) {
    let databases = s(r, 6)
        .filter(|t| !t.is_empty())
        .map(|t| t.split(SEP).map(String::from).collect())
        .unwrap_or_default();
    (
        PgActivityStats {
            transactions: int(r, 0),
            blocks_hit: int(r, 1),
            blocks_read: int(r, 2),
            temp_files: int(r, 3),
            temp_bytes: int(r, 4),
            sampled_at: secs(r, 5).unwrap_or(0.0),
        },
        databases,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells
            .iter()
            .map(|c| {
                if c.is_empty() {
                    None
                } else {
                    Some(c.to_string())
                }
            })
            .collect()
    }

    /// Answer each of the four queries by what it reads.
    fn canned(sql: &str) -> Result<Vec<Row>> {
        Ok(if sql.contains("pg_stat_activity a") {
            vec![
                row(&[
                    "4121",
                    "app",
                    "swingo-api",
                    "swingo",
                    "10.0.0.5",
                    "active",
                    "Lock",
                    "transactionid",
                    "134.5",
                    "134.2",
                    "134.2",
                    "UPDATE orders SET x = 1",
                    "4133",
                    "f",
                    "1700000000.25",
                    "t",
                    "f",
                ]),
                row(&[
                    "4160",
                    "postgres",
                    "kubiq",
                    "swingo",
                    "",
                    "active",
                    "",
                    "",
                    "0.01",
                    "0.01",
                    "0.01",
                    "ALTER ROLE a PASSWORD 'pw'",
                    "",
                    "t",
                    "",
                    "f",
                    "t",
                ]),
            ]
        } else if sql.contains("pg_locks") {
            vec![
                row(&[
                    "4121",
                    "swingo",
                    "",
                    "transactionid",
                    "ShareLock",
                    "f",
                    "",
                    "2003",
                ]),
                row(&[
                    "0",
                    "swingo",
                    "orders",
                    "relation",
                    "RowExclusiveLock",
                    "t",
                    "tx1",
                    "2003",
                ]),
            ]
        } else if sql.contains("pg_prepared_xacts") {
            vec![row(&[
                "tx1",
                "app",
                "swingo",
                "2026-01-01 00:00:00+00",
                "777",
            ])]
        } else {
            vec![row(&[
                "1500",
                "990",
                "10",
                "2",
                "4096",
                "1700000000.5",
                &format!("postgres{SEP}swingo"),
            ])]
        })
    }

    #[test]
    fn a_round_maps_every_part() {
        let a = read(None, canned).unwrap();
        assert_eq!(a.sessions.len(), 2);
        let s = &a.sessions[0];
        assert_eq!(s.pid, 4121);
        assert_eq!(s.application, "swingo-api");
        assert_eq!(s.client.as_deref(), Some("10.0.0.5"));
        assert_eq!(s.wait().as_deref(), Some("Lock: transactionid"));
        assert_eq!(s.blocked_by, vec![4133]);
        assert_eq!(s.query_secs, Some(134.2));
        assert!(!s.own && a.sessions[1].own && a.sessions[1].blocked_by.is_empty());
        assert_eq!(a.sessions[1].client, None);
        assert_eq!(s.backend_start.as_deref(), Some("1700000000.25"));
        assert!(s.in_transaction && !s.query_truncated);
        let own = &a.sessions[1];
        assert!(!own.in_transaction && own.query_truncated && own.backend_start.is_none());
        assert_eq!(own.query, "ALTER ROLE a PASSWORD 'xxxxxx'");
        let l = &a.locks[0];
        assert_eq!(
            (l.pid, l.relation.as_deref(), l.granted),
            (4121, None, false)
        );
        assert_eq!(l.mode, "ShareLock");
        assert_eq!(
            (a.locks[1].pid, a.locks[1].prepared.as_deref()),
            (0, Some("tx1"))
        );
        assert_eq!(a.locks_more, 2001);
        assert_eq!(a.prepared[0].gid, "tx1");
        assert_eq!(a.stats.transactions, 1500);
        assert_eq!(a.stats.hit_percent(), Some(99.0));
        assert_eq!(a.stats.temp_bytes, 4096);
        assert_eq!(a.stats.sampled_at, 1_700_000_000.5);
        assert_eq!(a.databases, vec!["postgres", "swingo"]);
    }

    #[test]
    fn a_database_narrows_every_query() {
        let mut seen = Vec::new();
        read(Some("it's"), |sql| {
            seen.push(sql.to_string());
            canned(sql)
        })
        .unwrap();
        assert_eq!(seen.len(), 4);
        assert!(seen.iter().all(|sql| sql.contains("'it''s'")));
        let mut all = Vec::new();
        read(None, |sql| {
            all.push(sql.to_string());
            canned(sql)
        })
        .unwrap();
        assert!(all.iter().all(|sql| !sql.contains("datname = '")));
    }

    #[test]
    fn a_failing_query_passes_through() {
        assert!(read(None, |_| Err(crate::model::DbError::Query("no".into()))).is_err());
    }
}
