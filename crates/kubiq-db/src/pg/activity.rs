//! The Activity panel's model: the client sessions, the locks, the prepared transactions and the
//! cumulative counters of one server, read in one round (`driver/postgres/activity.rs`).
//!
//! The counters are cumulative. A rate (transactions per second) is the difference of two
//! samples, so the reader of two snapshots computes it ([`tps`]).
//!
//! SQL Server fills the same model from its DMVs (`driver/mssql/activity.rs` names the mapping),
//! so one panel, one state and one message serve both engines.

use serde::{Deserialize, Serialize};

/// A session's query text is cut at this many characters, on the server.
pub const QUERY_CUT: usize = 2_000;
/// A round carries at most this many locks. [`PgActivity::locks_more`] counts the rest.
pub const LOCK_CAP: usize = 2_000;

/// One round of the Activity panel. `database` `None` in the request reads every database.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgActivity {
    /// The client backends (`pg_stat_activity`, `backend_type = 'client backend'`), by pid.
    pub sessions: Vec<PgSession>,
    /// The locks held or awaited by other sessions and by prepared transactions (`pg_locks`),
    /// waiting ones first. At most [`LOCK_CAP`].
    pub locks: Vec<PgLock>,
    /// The locks the round left out past [`LOCK_CAP`].
    #[serde(default)]
    pub locks_more: usize,
    /// The prepared transactions (`pg_prepared_xacts`), oldest first.
    pub prepared: Vec<PgPrepared>,
    pub stats: PgActivityStats,
    /// Every database that accepts connections, for the database choice.
    pub databases: Vec<String>,
    /// The heaviest cached statements, in the order the request asked ([`TopSort`]), at most
    /// [`TOP_CAP`]. Read only when the request asks for them, and only on SQL Server.
    #[serde(default)]
    pub top: Vec<TopQuery>,
}

/// A round carries at most this many heavy statements.
pub const TOP_CAP: usize = 50;
/// A heavy statement's text is cut at this many characters, on the server.
pub const TOP_QUERY_CUT: usize = 16_000;

/// The cost the heavy statements are ordered by, the largest total first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TopSort {
    #[default]
    Cpu,
    Duration,
    Reads,
    Executions,
}

impl TopSort {
    pub const ALL: [TopSort; 4] = [
        TopSort::Cpu,
        TopSort::Duration,
        TopSort::Reads,
        TopSort::Executions,
    ];

    /// The choice's label.
    pub fn label(self) -> &'static str {
        match self {
            TopSort::Cpu => "Total CPU",
            TopSort::Duration => "Total duration",
            TopSort::Reads => "Total reads",
            TopSort::Executions => "Executions",
        }
    }
}

/// One cached statement and what its runs cost since its plan was cached
/// (`sys.dm_exec_query_stats`). The times are microseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TopQuery {
    /// The statement: the slice of its batch the plan covers, passwords redacted.
    pub query: String,
    /// The server cut the text at [`TOP_QUERY_CUT`] characters.
    #[serde(default)]
    pub query_truncated: bool,
    pub database: Option<String>,
    pub executions: i64,
    pub cpu_us: i64,
    pub duration_us: i64,
    /// Logical reads, in pages.
    pub reads: i64,
    /// The last run, as the server writes it (ISO 8601).
    pub last_run: Option<String>,
}

impl TopQuery {
    /// `total` over the executions. `None` before the first one.
    pub fn per_run(&self, total: i64) -> Option<f64> {
        (self.executions > 0).then(|| total as f64 / self.executions as f64)
    }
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
    /// The current or last query, cut at [`QUERY_CUT`] characters, its password literals
    /// replaced ([`redact_passwords`]). Empty when the reader may not see it.
    pub query: String,
    /// The server cut `query`.
    #[serde(default)]
    pub query_truncated: bool,
    /// `pg_blocking_pids(pid)`: the sessions this one waits for. Read only for a session that
    /// waits for a lock. Pid 0 is a prepared transaction.
    pub blocked_by: Vec<i32>,
    /// The session that read this round: Kubiq's own.
    pub own: bool,
    /// When the backend started, as epoch seconds in the server's text. A pid and this name one
    /// session: a pid is used again once its session ends. `None` when the reader may not see it.
    #[serde(default)]
    pub backend_start: Option<String>,
    /// The session is in an explicit transaction: idle in one, or active after its first
    /// statement (`xact_start < query_start`).
    #[serde(default)]
    pub in_transaction: bool,
}

impl PgSession {
    /// The session is running a statement.
    pub fn is_active(&self) -> bool {
        self.state.as_deref() == Some("active")
    }

    /// The session is idle in an open transaction.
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
    /// 0 for a lock a prepared transaction holds.
    pub pid: i32,
    /// The gid of the prepared transaction that holds the lock.
    #[serde(default)]
    pub prepared: Option<String>,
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

/// The statement that signals `pid` only if it is still the session the caller saw: a client
/// backend, not the session that runs the statement, not `reader` (the session that reads the
/// activity, when the signal runs on another one), started at `backend_start` when given, and
/// connected to `database` when given. One statement, so nothing comes between the check and the
/// signal. Its one row (none when `pid` is gone) is read by [`signal_outcome`].
pub fn guarded_signal_sql(
    pid: i32,
    terminate: bool,
    backend_start: Option<&str>,
    reader: Option<i32>,
    database: Option<&str>,
) -> String {
    let function = if terminate {
        "pg_terminate_backend"
    } else {
        "pg_cancel_backend"
    };
    let own = match reader {
        Some(reader) => format!("(pg_catalog.pg_backend_pid(), {reader})"),
        None => "(pg_catalog.pg_backend_pid())".to_string(),
    };
    let start = backend_start
        .map(|s| {
            format!(
                " AND extract(epoch FROM a.backend_start)::text = {}",
                super::quote_literal(s)
            )
        })
        .unwrap_or_default();
    let datname = database
        .map(|d| format!(" AND a.datname = {}", super::quote_literal(d)))
        .unwrap_or_default();
    format!(
        "SELECT a.backend_type, a.pid IN {own}, \
           CASE WHEN a.backend_type = 'client backend' \
                 AND a.pid NOT IN {own}{start}{datname} \
                THEN pg_catalog.{function}(a.pid) END \
         FROM pg_catalog.pg_stat_activity a WHERE a.pid = {pid}"
    )
}

/// The answer of [`guarded_signal_sql`], its row as text: whether the server sent the signal
/// (`false`: no such backend), or why nothing was sent.
pub fn signal_outcome(pid: i32, row: Option<&[Option<String>]>) -> Result<bool, String> {
    let Some(row) = row else {
        return Ok(false);
    };
    let cell = |i: usize| row.get(i).cloned().flatten();
    let yes = |i: usize| cell(i).is_some_and(|t| t == "t" || t == "true");
    if yes(1) {
        return Err(format!(
            "pid {pid} is this session: Kubiq reads the activity on it. Nothing was signalled."
        ));
    }
    match cell(0).as_deref() {
        Some("client backend") => {}
        Some(other) => {
            return Err(format!(
                "pid {pid} is a {other}, not a client session. Nothing was signalled."
            ));
        }
        None => {
            return Err(format!(
                "pid {pid} is not a client session. Nothing was signalled."
            ));
        }
    }
    match cell(2) {
        Some(_) => Ok(yes(2)),
        None => Err(format!(
            "pid {pid} now belongs to another session, or is on another database: it changed \
             after the activity was read. Nothing was signalled. Read the activity again."
        )),
    }
}

/// One lexical token of SQL text, as [`redact_passwords`] needs it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    /// Whitespace or a comment.
    Blank,
    /// A keyword or an unquoted identifier.
    Word,
    /// A string literal: `'…'`, `E'…'`, `U&'…'`, `B'…'`, `X'…'`, `N'…'` or dollar-quoted.
    Str,
    /// A quoted identifier, `"…"` or `U&"…"`.
    Quoted,
    /// A parameter, `$1`.
    Param,
    /// Any other single byte.
    Other,
}

/// A byte of an identifier or a dollar tag: a letter, `_` or any byte of a non-ASCII character.
fn ident_byte(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

/// The opening dollar tag (`$$` or `$tag$`) at the start of `b`, with both dollars.
fn dollar_tag(b: &[u8]) -> Option<&[u8]> {
    let name = b.get(1..)?;
    let len = name
        .iter()
        .enumerate()
        .take_while(|(n, c)| ident_byte(**c) || (*n > 0 && c.is_ascii_digit()))
        .count();
    (name.get(len) == Some(&b'$')).then(|| &b[..len + 2])
}

/// The end of the quoted text that opens with the `quote` byte at `at`. A doubled quote stays
/// inside. With `escaped`, a backslash escapes the next byte. Text the input cuts off ends at
/// the end of the input.
fn quoted_end(b: &[u8], at: usize, quote: u8, escaped: bool) -> usize {
    let mut k = at + 1;
    loop {
        match b.get(k) {
            None => break b.len(),
            Some(b'\\') if escaped => k += 2,
            Some(c) if *c == quote && b.get(k + 1) == Some(&quote) => k += 2,
            Some(c) if *c == quote => break k + 1,
            Some(_) => k += 1,
        }
    }
    .min(b.len())
}

/// The token that starts at `i` (`i < b.len()`), and where it ends.
fn token(b: &[u8], i: usize) -> (Tok, usize) {
    let at = |k: usize| b.get(k).copied();
    let c = b[i];
    if c.is_ascii_whitespace() {
        let n = b[i..]
            .iter()
            .take_while(|c| c.is_ascii_whitespace())
            .count();
        return (Tok::Blank, i + n);
    }
    if c == b'-' && at(i + 1) == Some(b'-') {
        let end = b[i..]
            .iter()
            .position(|c| *c == b'\n')
            .map_or(b.len(), |n| i + n + 1);
        return (Tok::Blank, end);
    }
    if c == b'/' && at(i + 1) == Some(b'*') {
        let (mut k, mut depth) = (i + 2, 1);
        while k < b.len() && depth > 0 {
            if b[k] == b'/' && at(k + 1) == Some(b'*') {
                depth += 1;
                k += 2;
            } else if b[k] == b'*' && at(k + 1) == Some(b'/') {
                depth -= 1;
                k += 2;
            } else {
                k += 1;
            }
        }
        return (Tok::Blank, k.min(b.len()));
    }
    match c {
        b'\'' => return (Tok::Str, quoted_end(b, i, b'\'', false)),
        b'"' => return (Tok::Quoted, quoted_end(b, i, b'"', false)),
        b'$' if at(i + 1).is_some_and(|c| c.is_ascii_digit()) => {
            let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            return (Tok::Param, i + 1 + n);
        }
        b'$' => {
            let Some(tag) = dollar_tag(&b[i..]) else {
                return (Tok::Other, i + 1);
            };
            let body = i + tag.len();
            let end = b[body..]
                .windows(tag.len())
                .position(|w| w == tag)
                .map_or(b.len(), |n| body + n + tag.len());
            return (Tok::Str, end);
        }
        _ => {}
    }
    if !ident_byte(c) {
        return (Tok::Other, i + 1);
    }
    match (c.to_ascii_lowercase(), at(i + 1), at(i + 2)) {
        (b'e', Some(b'\''), _) => return (Tok::Str, quoted_end(b, i + 1, b'\'', true)),
        (b'b' | b'x' | b'n', Some(b'\''), _) => {
            return (Tok::Str, quoted_end(b, i + 1, b'\'', false));
        }
        (b'u', Some(b'&'), Some(b'\'')) => return (Tok::Str, quoted_end(b, i + 2, b'\'', false)),
        (b'u', Some(b'&'), Some(b'"')) => return (Tok::Quoted, quoted_end(b, i + 2, b'"', false)),
        _ => {}
    }
    let n = b[i..]
        .iter()
        .take_while(|c| ident_byte(**c) || c.is_ascii_digit() || **c == b'$')
        .count();
    (Tok::Word, i + n)
}

/// The first position at or after `i` that is not whitespace or a comment.
fn skip_blank(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        match token(b, i) {
            (Tok::Blank, end) => i = end,
            _ => break,
        }
    }
    i
}

/// `sql` with the value after each `PASSWORD` keyword (and so `ENCRYPTED PASSWORD`) replaced
/// by `'xxxxxx'`. The text is read as tokens: a `password` inside a string literal, a quoted
/// identifier or a comment is not the keyword. Comments may stand between the keyword and the
/// value. The value is a string literal of any kind (`'…'`, `E'…'`, `U&'…'`, dollar-quoted with
/// any tag), with the literals that continue it. `NULL`, a parameter (`$1`) and a `,`, `)` or
/// `;` stay as they are. Any other value is replaced to the end of the statement. A literal the
/// text cuts off is replaced to the end.
pub fn redact_passwords(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        let (tok, end) = token(b, i);
        let keyword = tok == Tok::Word && b[i..end].eq_ignore_ascii_case(b"password");
        i = end;
        if !keyword {
            continue;
        }
        let value = skip_blank(b, end);
        if value >= b.len() {
            break;
        }
        let (tok, mut stop) = token(b, value);
        match tok {
            Tok::Str => loop {
                let next = skip_blank(b, stop);
                match (next < b.len()).then(|| token(b, next)) {
                    Some((Tok::Str, end)) => stop = end,
                    _ => break,
                }
            },
            Tok::Param => continue,
            Tok::Word if b[value..stop].eq_ignore_ascii_case(b"null") => continue,
            Tok::Other if matches!(b[value], b',' | b')' | b';') => continue,
            _ => {
                stop = value;
                while stop < b.len() && b[stop] != b';' {
                    stop = token(b, stop).1;
                }
            }
        }
        out.push_str(&sql[copied..value]);
        out.push_str("'xxxxxx'");
        copied = stop;
        i = stop;
    }
    out.push_str(&sql[copied..]);
    out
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
        assert_eq!(
            signal_sql(42, false),
            "SELECT pg_catalog.pg_cancel_backend(42)"
        );
        assert_eq!(
            signal_sql(42, true),
            "SELECT pg_catalog.pg_terminate_backend(42)"
        );
    }

    #[test]
    fn password_literals_are_redacted() {
        let r = redact_passwords;
        assert_eq!(
            r("ALTER ROLE app PASSWORD 's3cret'"),
            "ALTER ROLE app PASSWORD 'xxxxxx'"
        );
        assert_eq!(
            r("create role a with login encrypted password 'it''s' valid until 'x'"),
            "create role a with login encrypted password 'xxxxxx' valid until 'x'"
        );
        assert_eq!(
            r("ALTER ROLE a PASSWORD E'a\\'b''c'"),
            "ALTER ROLE a PASSWORD 'xxxxxx'"
        );
        assert_eq!(
            r("ALTER ROLE a PASSWORD\n  'x' ; SELECT 'é'"),
            "ALTER ROLE a PASSWORD\n  'xxxxxx' ; SELECT 'é'"
        );
        assert_eq!(
            r("ALTER ROLE a PASSWORD $$it's 'x'$$ VALID UNTIL 'y'"),
            "ALTER ROLE a PASSWORD 'xxxxxx' VALID UNTIL 'y'"
        );
        assert_eq!(
            r("ALTER ROLE a PASSWORD $t_1$a$$b$t_1$;"),
            "ALTER ROLE a PASSWORD 'xxxxxx';"
        );
        assert_eq!(
            r("ALTER ROLE a PASSWORD $tag$abc"),
            "ALTER ROLE a PASSWORD 'xxxxxx'"
        );
        // not a dollar tag
        assert_eq!(r("PASSWORD $1"), "PASSWORD $1");
        // a literal the cut ends
        assert_eq!(
            r("ALTER ROLE a PASSWORD 'abc"),
            "ALTER ROLE a PASSWORD 'xxxxxx'"
        );
        // not a keyword, or no literal
        assert_eq!(
            r("SELECT password_hash FROM t"),
            "SELECT password_hash FROM t"
        );
        assert_eq!(
            r("ALTER ROLE a PASSWORD NULL"),
            "ALTER ROLE a PASSWORD NULL"
        );
        assert_eq!(r("SELECT password, a FROM t"), "SELECT password, a FROM t");
        assert_eq!(r("password"), "password");
        // an unknown value is replaced to the end of the statement
        assert_eq!(
            r("WHERE password = 'x'; SELECT 1"),
            "WHERE password 'xxxxxx'; SELECT 1"
        );
    }

    #[test]
    fn password_redaction_is_not_bypassed() {
        let r = redact_passwords;
        // a dollar tag with a non-ASCII character
        assert_eq!(
            r("ALTER ROLE a PASSWORD $é$secret$é$"),
            "ALTER ROLE a PASSWORD 'xxxxxx'"
        );
        // a Unicode-escape string
        assert_eq!(
            r("ALTER ROLE a PASSWORD U&'secret'"),
            "ALTER ROLE a PASSWORD 'xxxxxx'"
        );
        // a comment between the keyword and the literal
        assert_eq!(
            r("ALTER ROLE a PASSWORD /* x */ -- y\n 'secret'"),
            "ALTER ROLE a PASSWORD /* x */ -- y\n 'xxxxxx'"
        );
        // literals that continue across a newline
        assert_eq!(
            r("ALTER ROLE a PASSWORD 'sec'\n'ret' VALID UNTIL 'y'"),
            "ALTER ROLE a PASSWORD 'xxxxxx' VALID UNTIL 'y'"
        );
        // the word inside an earlier string, identifier or comment is not the keyword
        assert_eq!(
            r("SELECT 'password'; ALTER ROLE a PASSWORD 'secret'"),
            "SELECT 'password'; ALTER ROLE a PASSWORD 'xxxxxx'"
        );
        assert_eq!(
            r("SELECT \"password\" /* password ' */; ALTER ROLE a PASSWORD 'secret'"),
            "SELECT \"password\" /* password ' */; ALTER ROLE a PASSWORD 'xxxxxx'"
        );
    }

    #[test]
    fn a_guarded_signal_checks_the_target() {
        let sql = guarded_signal_sql(42, true, Some("1700000000.123456"), None, None);
        assert!(sql.contains("pg_terminate_backend(a.pid)"));
        assert!(sql.contains("= '1700000000.123456'") && sql.contains("a.pid = 42"));
        assert!(sql.contains("a.pid NOT IN (pg_catalog.pg_backend_pid())"));
        assert!(!sql.contains("datname"));
        assert!(!guarded_signal_sql(42, false, None, None, None).contains("backend_start"));
        let on = guarded_signal_sql(42, true, None, None, Some("shop's"));
        assert!(on.contains("AND a.datname = 'shop''s' THEN"), "{on}");
        let reader = guarded_signal_sql(42, false, None, Some(7), None);
        assert!(reader.contains("a.pid IN (pg_catalog.pg_backend_pid(), 7),"));
        assert!(reader.contains("a.pid NOT IN (pg_catalog.pg_backend_pid(), 7)"));
        let row = |cells: &[Option<&str>]| -> Vec<Option<String>> {
            cells.iter().map(|c| c.map(String::from)).collect()
        };
        assert_eq!(signal_outcome(42, None), Ok(false));
        let sent = row(&[Some("client backend"), Some("f"), Some("t")]);
        assert_eq!(signal_outcome(42, Some(&sent)), Ok(true));
        let own = row(&[Some("client backend"), Some("t"), None]);
        assert!(
            signal_outcome(42, Some(&own))
                .unwrap_err()
                .contains("this session")
        );
        let worker = row(&[Some("autovacuum worker"), Some("f"), None]);
        assert!(
            signal_outcome(42, Some(&worker))
                .unwrap_err()
                .contains("not a client")
        );
        let reused = row(&[Some("client backend"), Some("f"), None]);
        assert!(
            signal_outcome(42, Some(&reused))
                .unwrap_err()
                .contains("another session")
        );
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
