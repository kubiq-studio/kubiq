//! What capture needs before a statement reaches the server: the `EXPLAIN` options by version
//! (pgAdmin's `explain_plan.sql` gates), and the class of a statement an `ANALYZE` would execute.

use serde::{Deserialize, Serialize};

use crate::pg::version::PgVersion;
use crate::plan::ExplainOptions;
use crate::sql::{self, Dialect, ReadOnlyRule, ReadOnlyVerdict};

/// `EXPLAIN (SETTINGS)`.
pub const EXPLAIN_SETTINGS: PgVersion = PgVersion::major(12);
/// `EXPLAIN (WAL)`, and `BUFFERS` without `ANALYZE`.
pub const EXPLAIN_WAL: PgVersion = PgVersion::major(13);
/// `EXPLAIN (GENERIC_PLAN)`.
pub const EXPLAIN_GENERIC_PLAN: PgVersion = PgVersion::major(16);
/// `EXPLAIN (MEMORY)` and `EXPLAIN (SERIALIZE)`.
pub const EXPLAIN_MEMORY: PgVersion = PgVersion::major(17);

/// The option toggles a server of `version` takes (`None` gates like the oldest server), and
/// with `analyze` or without it: `GENERIC_PLAN` without it from 16, `MEMORY` from 17,
/// `SERIALIZE` with it from 17, and `TIMING` with it on every version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExplainGates {
    pub generic_plan: bool,
    pub memory: bool,
    pub serialize: bool,
    pub timing: bool,
}

impl ExplainGates {
    pub fn of(version: Option<PgVersion>, analyze: bool) -> Self {
        let v = version.unwrap_or(PgVersion::MIN);
        Self {
            generic_plan: !analyze && v.has(EXPLAIN_GENERIC_PLAN),
            memory: v.has(EXPLAIN_MEMORY),
            serialize: analyze && v.has(EXPLAIN_MEMORY),
            timing: analyze,
        }
    }
}

/// Whether `sql` has a `$n` parameter, so that only a generic plan (`GENERIC_PLAN`, 16 and later)
/// can plan it. A rough test: a `$` and a digit, wherever they are. A `$1` inside a literal
/// gives a generic plan where a plain one would do, which plans the same statement.
pub fn has_parameters(sql: &str) -> bool {
    sql.split('$')
        .skip(1)
        .any(|s| s.starts_with(|c: char| c.is_ascii_digit()))
}

/// The option list of `EXPLAIN (…)` for a server of `version` (`None` when unknown, which gates
/// like the oldest server).
///
/// - Always `FORMAT JSON` and `VERBOSE`.
/// - `ANALYZE` when asked. `WAL` with it, from 13.
/// - `BUFFERS` when asked: with `ANALYZE` on every version, without it from 13 (planning buffers).
/// - `SETTINGS` from 12.
/// - `GENERIC_PLAN`, `MEMORY`, `SERIALIZE` and `TIMING OFF` when asked and [`ExplainGates`]
///   allows them. An option the server does not take is left out, never sent.
pub fn explain_options(version: Option<PgVersion>, opts: ExplainOptions) -> String {
    let v = version.unwrap_or(PgVersion::MIN);
    let gates = ExplainGates::of(version, opts.analyze);
    let mut parts = vec!["FORMAT JSON"];
    if opts.analyze {
        parts.push("ANALYZE");
    }
    if opts.buffers && (opts.analyze || v.has(EXPLAIN_WAL)) {
        parts.push("BUFFERS");
    }
    parts.push("VERBOSE");
    if v.has(EXPLAIN_SETTINGS) {
        parts.push("SETTINGS");
    }
    if opts.analyze && v.has(EXPLAIN_WAL) {
        parts.push("WAL");
    }
    if opts.generic_plan && gates.generic_plan {
        parts.push("GENERIC_PLAN");
    }
    if opts.memory && gates.memory {
        parts.push("MEMORY");
    }
    if opts.serialize && gates.serialize {
        parts.push("SERIALIZE");
    }
    if opts.timing_off && gates.timing {
        parts.push("TIMING OFF");
    }
    format!("({})", parts.join(", "))
}

/// What an `EXPLAIN ANALYZE` of a statement would do to the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteClass {
    /// The read-only check allows it. It runs in a read-only transaction.
    ReadOnly,
    /// It writes or changes the schema.
    Write,
    /// A read that calls a function the check does not know, or takes row locks.
    MayWrite,
    /// It does not parse. Never treated as read-only.
    Unknown,
}

impl WriteClass {
    pub fn label(self) -> &'static str {
        match self {
            WriteClass::ReadOnly => "read-only",
            WriteClass::Write => "write",
            WriteClass::MayWrite => "may write",
            WriteClass::Unknown => "unknown",
        }
    }
}

/// The class of one statement, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalyzeCheck {
    pub class: WriteClass,
    /// `SELECT`, `UPDATE`, … — empty when it does not parse.
    pub kind: String,
    /// What the read-only check refused, one line each.
    pub reasons: Vec<String>,
    /// The statement is T-SQL: the confirm says [`MSSQL_ROLLBACK_LIMITS`].
    #[serde(default)]
    pub sql_server: bool,
}

/// What a rollback does not undo. The confirm of a writing analyze says it.
pub const ROLLBACK_LIMITS: &str = "The transaction is rolled back. A rollback does not undo \
    sequence values, work outside the database (dblink, foreign tables, untrusted functions) or \
    the time locks were held.";

/// The same for SQL Server. Nothing stops a batch from ending the transaction around it.
pub const MSSQL_ROLLBACK_LIMITS: &str = "The batch runs in a transaction that is rolled back at \
    the end. A COMMIT in the batch, or in a procedure it calls, keeps the changes: the rollback \
    cannot undo them. A rollback also does not undo identity and sequence values, work outside \
    the database (linked servers, xp_cmdshell) or the time locks were held.";

/// Why an analyze inside an open read-write transaction asks first, whatever its class.
pub const IN_TRANSACTION: &str = "A read-write transaction is open on this connection. The \
    analyze runs inside it, not in a read-only transaction, so a function it calls can write. It \
    is rolled back to a savepoint, and the open transaction stays open.";

impl AnalyzeCheck {
    /// The check of an analyze that runs inside an open read-write transaction: a read-only
    /// class becomes "may write", and the reasons say why.
    pub fn in_transaction(mut self) -> Self {
        if self.class == WriteClass::ReadOnly {
            self.class = WriteClass::MayWrite;
        }
        self.reasons.push(IN_TRANSACTION.into());
        self
    }

    /// Every class but read-only asks before it runs.
    pub fn needs_confirm(&self) -> bool {
        self.class != WriteClass::ReadOnly
    }

    /// The confirm's sentence: the class, the reasons, and the rollback.
    pub fn question(&self) -> String {
        let what = if self.kind.is_empty() {
            "The statement".to_string()
        } else {
            format!("The {}", self.kind)
        };
        let mut text = format!(
            "Explain analyze executes the statement. {what} is classed \"{}\".",
            self.class.label()
        );
        if !self.reasons.is_empty() {
            text.push(' ');
            text.push_str(&self.reasons.join(" "));
        }
        text.push(' ');
        text.push_str(if self.sql_server {
            MSSQL_ROLLBACK_LIMITS
        } else {
            ROLLBACK_LIMITS
        });
        text
    }
}

/// Classify one statement for `EXPLAIN ANALYZE` with the read-only check (`sql::check_read_only`).
pub fn classify(statement: &str, dialect: Dialect) -> AnalyzeCheck {
    let analysis = sql::analyze(statement, dialect);
    let first = analysis.statements.first();
    let kind = first.map(|s| s.kind.clone()).unwrap_or_default();
    let sql_server = dialect == Dialect::MsSql;
    if analysis.error.is_some() || first.is_none() {
        return AnalyzeCheck {
            class: WriteClass::Unknown,
            kind,
            reasons: vec!["The statement does not parse.".into()],
            sql_server,
        };
    }
    let violations = match sql::check_read_only(statement, dialect) {
        ReadOnlyVerdict::Allowed => {
            return AnalyzeCheck {
                class: WriteClass::ReadOnly,
                kind,
                reasons: Vec::new(),
                sql_server,
            };
        }
        ReadOnlyVerdict::Denied(v) => v,
    };
    let rules: Vec<ReadOnlyRule> = violations.iter().map(|v| v.rule).collect();
    let class = if rules.contains(&ReadOnlyRule::Unparseable) {
        WriteClass::Unknown
    } else if first.is_some_and(|s| s.class.mutates())
        || rules.iter().any(|r| {
            matches!(
                r,
                ReadOnlyRule::NestedDml | ReadOnlyRule::SelectInto | ReadOnlyRule::StatementKind
            )
        })
    {
        WriteClass::Write
    } else {
        WriteClass::MayWrite
    };
    let mut reasons: Vec<String> = Vec::new();
    for v in violations {
        let mut line = v.message.trim().to_string();
        if let Some(first) = line.get(..1) {
            line = first.to_uppercase() + &line[1..];
        }
        if !line.ends_with('.') {
            line.push('.');
        }
        if !reasons.contains(&line) {
            reasons.push(line);
        }
    }
    AnalyzeCheck {
        class,
        kind,
        reasons,
        sql_server,
    }
}
