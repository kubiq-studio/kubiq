//! SQL Server through `tiberius` (rustls), on a private current-thread tokio runtime that every
//! call blocks on. Nothing async leaves this file.
//!
//! - Auth is SQL login only; `integrated_auth` answers [`DbError::Unsupported`].
//! - `host\instance` goes through the SQL Browser service (UDP 1434) unless a port is given.
//! - TLS: `Disable` → no encryption, `Prefer` → encrypt if the server can (certificate not
//!   verified), `Require` → must encrypt (not verified, i.e. `TrustServerCertificate=true`),
//!   `VerifyFull` → must encrypt and verify against the system roots.
//! - Every database is reachable from the one session by three-part names, so `schemas`,
//!   `objects` and `columns` never switch databases.
//! - A `limit` stops reading, but the rest of the result is drained before the next call.
//! - Read-only is a **backstop**: SQL Server has no read-only transaction, so the statement runs
//!   inside `BEGIN TRAN` … `ROLLBACK` — it really executes, a `COMMIT` in the batch escapes the
//!   wrapper, and nothing stops a second statement (T-SQL needs no `;`). The parser
//!   ([`crate::sql`]) is the main guard on this engine. A call is refused when a transaction is
//!   already open. A read-only config also logs in with `ApplicationIntent=ReadOnly` (an
//!   availability group then routes to a readable secondary).
//! - Cancel and timeout send a TDS Attention (tiberius `cancel_query`), which stops the batch and
//!   keeps the connection usable; if the attention fails the call answers `Disconnected`.
//! - `approx_rows` is `sys.partitions.rows` of the heap or clustered index, summed over
//!   partitions.
//! - The advanced mode's reads and its apply are methods of [`MsSql`] only, not of
//!   [`Connection`] (proposal §6.2): [`MsSql::server`], [`MsSql::table_props`] (`props.rs`),
//!   [`MsSql::principals`] (`principals.rs`) and [`MsSql::run_batch`]. A caller holding a
//!   `Box<dyn Connection>` reaches them through [`Connection::as_mssql`].
//! - The Activity panel is the exception: [`Connection::activity`] and
//!   [`Connection::signal_backend`] read the DMVs and run `KILL` (`activity.rs`), into the model
//!   PostgreSQL fills.

mod activity;
mod principals;
mod props;

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveTime, TimeDelta, Timelike};
use futures_util::TryStreamExt;
use futures_util::future::{Either, select};
use tiberius::{
    AuthMethod, Client, ColumnData, ColumnType, Config, EncryptionLevel, Row, SqlBrowser,
};
use tiberius::{QueryItem, error::Error as TdsError};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use super::{
    CancelHandle, ColumnMeta, Connection, DbError, DbObject, ExecOptions, ExecOutcome, ObjectKind,
    Plan, PlanFormat, Result, ResultSet, Structure, StructureScope, TablePart, TableRef,
    database_or_current, log_statement, loggable, parts, plan, structure,
};
use crate::conn::{ConnectionConfig, DbKind, ParseError, SslMode};
use crate::mssql::{MsPrincipals, MsServer};
use crate::value::Value;

type Tds = Client<Compat<TcpStream>>;

pub(super) fn open(cfg: &ConnectionConfig) -> Result<Box<dyn Connection>> {
    if cfg.integrated_auth {
        return Err(DbError::Unsupported(
            "SQL Server integrated (Windows) authentication is not supported; use a SQL login"
                .into(),
        ));
    }
    let user = cfg
        .user
        .as_deref()
        .filter(|u| !u.is_empty())
        .ok_or(DbError::Config(ParseError::Missing("user")))?;
    let mut config = Config::new();
    config.host(cfg.effective_host());
    if let Some(port) = cfg.effective_port() {
        config.port(port);
    }
    if let Some(instance) = &cfg.instance {
        config.instance_name(instance);
    }
    if let Some(db) = cfg.database.as_deref().filter(|d| !d.is_empty()) {
        config.database(db);
    }
    config.application_name("kubiq");
    config.readonly(cfg.read_only);
    config.authentication(AuthMethod::sql_server(
        user,
        cfg.password.as_deref().unwrap_or(""),
    ));
    match cfg.ssl {
        SslMode::Disable => config.encryption(EncryptionLevel::NotSupported),
        SslMode::Prefer => {
            config.encryption(EncryptionLevel::On);
            config.trust_cert();
        }
        SslMode::Require => {
            config.encryption(EncryptionLevel::Required);
            config.trust_cert();
        }
        SslMode::VerifyFull => config.encryption(EncryptionLevel::Required),
    }
    let secs = cfg
        .params
        .get("connect_timeout")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(10);
    let named = cfg.instance.is_some() && cfg.port.is_none();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| DbError::Connect(format!("cannot start the async runtime: {e}")))?;
    let client = rt
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(secs), async {
                let tcp = if named {
                    TcpStream::connect_named(&config).await?
                } else {
                    TcpStream::connect(config.get_addr()).await?
                };
                tcp.set_nodelay(true)?;
                Client::connect(config, tcp.compat_write()).await
            })
            .await
        })
        .map_err(|_| DbError::Connect(format!("timed out after {secs}s")))?
        .map_err(|e| DbError::Connect(message(&e)))?;
    Ok(Box::new(MsSql {
        client,
        rt,
        current: cfg.database.clone().filter(|d| !d.is_empty()),
        read_only: cfg.read_only,
        cancel: Arc::new(Attention(Notify::new())),
    }))
}

/// A SQL Server session. Its advanced-mode methods are not on [`Connection`].
pub struct MsSql {
    // the client first: it must drop while its runtime is still alive
    client: Tds,
    rt: Runtime,
    /// The database last selected (`connect`'s or `use_database`'s); `None` if neither named one
    /// (the login's default database is then in effect).
    current: Option<String>,
    read_only: bool,
    cancel: Arc<Attention>,
}

/// Wakes the running call, which then sends the TDS Attention itself (the client is borrowed by
/// the call, so nothing else can).
struct Attention(Notify);

impl CancelHandle for Attention {
    fn cancel(&self) -> Result<()> {
        // only a call already waiting is woken: no permit is left for the next one
        self.0.notify_waiters();
        Ok(())
    }
}

/// Resolves when the call should stop: `Cancelled` on the handle, `Timeout` past `timeout`.
async fn stop_signal(notify: &Notify, timeout: Option<Duration>) -> DbError {
    let woken = notify.notified();
    match timeout {
        Some(t) => match tokio::time::timeout(t, woken).await {
            Ok(()) => DbError::Cancelled,
            Err(_) => DbError::Timeout,
        },
        None => {
            woken.await;
            DbError::Cancelled
        }
    }
}

/// `interruptible!(client, notify, timeout, work)` — inside an async block: await `work` (a
/// future borrowing `client`) until it ends, or until a cancel / the timeout; then drop it and
/// send a TDS Attention so the server stops and the session stays usable. A macro, not a
/// function: `work` must release its borrow of the client before the attention can use it.
macro_rules! interruptible {
    ($client:expr, $notify:expr, $timeout:expr, $work:expr) => {{
        let outcome = {
            let work = std::pin::pin!($work);
            let stop = std::pin::pin!(stop_signal($notify, $timeout));
            match select(work, stop).await {
                Either::Left((done, _)) => Ok(done),
                Either::Right((why, _)) => Err(why),
            }
        };
        match outcome {
            Ok(done) => done.map_err(err),
            Err(why) => match $client.cancel_query().await {
                Ok(()) => Err(why),
                Err(e) => Err(DbError::Disconnected(format!(
                    "the cancel request failed: {}",
                    message(&e)
                ))),
            },
        }
    }};
}

/// Whether `sql` opens, commits or rolls back a transaction (`BEGIN TRAN`, `COMMIT`, `SAVE TRAN`…).
fn is_transaction_control(sql: &str) -> bool {
    let mut words = sql
        .split_whitespace()
        .map(|w| w.trim_end_matches(';').to_ascii_uppercase());
    match words.next().as_deref() {
        Some("COMMIT" | "ROLLBACK" | "SAVE") => true,
        Some("BEGIN") => matches!(
            words.next().as_deref(),
            None | Some("TRAN" | "TRANSACTION" | "DISTRIBUTED")
        ),
        _ => false,
    }
}

/// The first result set of `sql`, at most `limit` rows.
async fn read_first(
    client: &mut Tds,
    sql: &str,
    limit: Option<usize>,
) -> std::result::Result<ResultSet, TdsError> {
    let mut stream = client.simple_query(sql).await?;
    let mut out = ResultSet::default();
    let mut have_columns = false;
    while let Some(item) = stream.try_next().await? {
        match item {
            QueryItem::Metadata(m) => {
                if have_columns {
                    break; // only the first result set
                }
                have_columns = true;
                out.columns = m.columns().iter().map(column_meta).collect();
            }
            QueryItem::Row(row) => {
                if limit.is_some_and(|l| out.rows.len() >= l) {
                    out.truncated = true;
                    break;
                }
                out.rows.push(row.into_iter().map(cell).collect());
            }
        }
    }
    Ok(out)
}

/// Every showplan document `sql` produces: rows of the result sets whose column is the
/// `Microsoft SQL Server 2005 XML Showplan` one. Other result sets are read and dropped.
async fn showplans(client: &mut Tds, sql: &str) -> std::result::Result<Vec<String>, TdsError> {
    let mut stream = client.simple_query(sql).await?;
    let mut out = Vec::new();
    let mut take = false;
    while let Some(item) = stream.try_next().await? {
        match item {
            QueryItem::Metadata(m) => {
                take = m
                    .columns()
                    .first()
                    .is_some_and(|c| c.name().contains("Showplan"));
            }
            QueryItem::Row(row) if take => {
                if let Some(Value::Text(x)) = row.into_iter().next().map(cell) {
                    out.push(x);
                }
            }
            QueryItem::Row(_) => {}
        }
    }
    Ok(out)
}

fn message(e: &TdsError) -> String {
    match e {
        TdsError::Server(t) => t.message().to_string(),
        e => e.to_string(),
    }
}

fn err(e: TdsError) -> DbError {
    match &e {
        // 911: Database '%.*ls' does not exist
        TdsError::Server(t) if t.code() == 911 => DbError::NotFound(t.message().to_string()),
        TdsError::Server(t) => DbError::Query(t.message().to_string()),
        TdsError::Io { .. } | TdsError::Tls(_) | TdsError::Protocol(_) => {
            DbError::Disconnected(e.to_string())
        }
        _ => DbError::Query(e.to_string()),
    }
}

/// `[name]` as an identifier.
fn br(s: &str) -> String {
    format!("[{}]", s.replace(']', "]]"))
}

/// `N'text'` as a string literal.
fn lit(s: &str) -> String {
    format!("N'{}'", s.replace('\'', "''"))
}

/// A column's declared type with its arguments (`nvarchar(40)`, `decimal(10,2)`), over `c`
/// (`sys.columns`) and `ty` (`sys.types`).
pub(super) const NATIVE_TYPE: &str = "CAST(CASE \
   WHEN ty.name IN (N'varchar', N'char', N'varbinary', N'binary') THEN ty.name + N'(' \
    + CASE WHEN c.max_length = -1 THEN N'max' ELSE CAST(c.max_length AS nvarchar(10)) END + N')' \
   WHEN ty.name IN (N'nvarchar', N'nchar') THEN ty.name + N'(' \
    + CASE WHEN c.max_length = -1 THEN N'max' ELSE CAST(c.max_length / 2 AS nvarchar(10)) END + N')' \
   WHEN ty.name IN (N'decimal', N'numeric') THEN ty.name + N'(' \
    + CAST(c.precision AS nvarchar(5)) + N',' + CAST(c.scale AS nvarchar(5)) + N')' \
   WHEN ty.name IN (N'datetime2', N'datetimeoffset', N'time') THEN ty.name + N'(' \
    + CAST(c.scale AS nvarchar(5)) + N')' \
   ELSE ty.name END AS nvarchar(200))";

/// The server facts of [`MsSql::server`], every cell as text.
const SERVER_QUERY: &str = "SELECT CAST(SERVERPROPERTY('ProductMajorVersion') AS nvarchar(20)), \
       CAST(SERVERPROPERTY('ProductVersion') AS nvarchar(40)), \
       CAST(SERVERPROPERTY('Edition') AS nvarchar(200)), \
       CAST(SERVERPROPERTY('EngineEdition') AS nvarchar(10)), \
       CAST((SELECT compatibility_level FROM sys.databases WHERE name = DB_NAME()) AS nvarchar(10))";

/// [`MsServer`] from the one row of [`SERVER_QUERY`].
fn server_facts(rows: &[Vec<Option<String>>]) -> Result<MsServer> {
    let r = rows
        .first()
        .ok_or_else(|| DbError::Query("the server did not answer its properties".into()))?;
    let cell = |i: usize| r.get(i).and_then(|c| c.as_deref());
    MsServer::parse(cell(0), cell(1), cell(2), cell(3), cell(4)).map_err(DbError::Query)
}

fn text(row: &Row, i: usize) -> Option<String> {
    row.try_get::<&str, _>(i).ok().flatten().map(str::to_string)
}

fn flag(row: &Row, i: usize) -> bool {
    row.try_get::<bool, _>(i).ok().flatten().unwrap_or(false)
}

impl MsSql {
    /// A catalog query: the first result set, rows as-is.
    fn rows(&mut self, sql: &str) -> Result<Vec<Row>> {
        let Self { client, rt, .. } = self;
        rt.block_on(async { client.simple_query(sql).await?.into_first_result().await })
            .map_err(err)
    }

    /// The synonym's base object, when `name` is one: `[db].[schema].[name]` of the target.
    fn synonym_target(&mut self, t: &TableRef, db: &str, schema: &str) -> Result<Option<TableRef>> {
        let rows = self.rows(&format!(
            "SELECT CAST(sy.base_object_name AS nvarchar(1035)) FROM {db}.sys.synonyms sy \
             JOIN {db}.sys.schemas s ON s.schema_id = sy.schema_id \
             WHERE s.name = {} AND sy.name = {}",
            lit(schema),
            lit(&t.name),
            db = br(db)
        ))?;
        Ok(rows
            .first()
            .and_then(|r| text(r, 0))
            .and_then(|base| parse_base_name(&base, db, schema)))
    }
}

impl Connection for MsSql {
    fn kind(&self) -> DbKind {
        DbKind::MsSql
    }

    fn as_mssql(&mut self) -> Option<&mut MsSql> {
        Some(self)
    }

    fn ping(&mut self) -> Result<()> {
        self.rows("SELECT 1").map(|_| ())
    }

    fn databases(&mut self) -> Result<Vec<String>> {
        Ok(self
            .rows(
                "SELECT CAST(name AS nvarchar(128)) FROM sys.databases \
                 WHERE state = 0 AND HAS_DBACCESS(name) = 1 ORDER BY name",
            )?
            .iter()
            .filter_map(|r| text(r, 0))
            .collect())
    }

    fn schemas(&mut self, database: &str) -> Result<Vec<String>> {
        Ok(self
            .rows(&format!(
                "SELECT CAST(name AS nvarchar(128)) FROM {}.sys.schemas \
                 WHERE schema_id < 16384 AND name NOT IN (N'sys', N'INFORMATION_SCHEMA') \
                 ORDER BY name",
                br(database)
            ))?
            .iter()
            .filter_map(|r| text(r, 0))
            .collect())
    }

    fn objects(&mut self, database: &str, schema: Option<&str>) -> Result<Vec<DbObject>> {
        let db = br(database);
        let only = |alias: &str| match schema {
            Some(s) => format!(" AND {alias}.name = {}", lit(s)),
            None => String::new(),
        };
        let rows = self.rows(&format!(
            "SELECT CAST(o.name AS nvarchar(128)), CAST(CASE WHEN o.type = 'U' THEN N'table' \
                    WHEN o.type = 'V' THEN N'view' WHEN o.type = 'SO' THEN N'sequence' \
                    WHEN o.type IN ('P', 'PC') THEN N'procedure' ELSE N'function' END \
                    AS nvarchar(10)), CAST(s.name AS nvarchar(128)), \
                    CAST(ep.value AS nvarchar(4000)), CAST(NULL AS nvarchar(1035)), \
                    CAST(CASE WHEN o.type = 'U' THEN pr.n END AS bigint) \
             FROM {db}.sys.objects o JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
             LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 1 \
                    AND ep.major_id = o.object_id AND ep.minor_id = 0 \
                    AND ep.name = N'MS_Description' \
             LEFT JOIN (SELECT object_id, SUM(rows) AS n FROM {db}.sys.partitions \
                        WHERE index_id IN (0, 1) GROUP BY object_id) pr \
                    ON pr.object_id = o.object_id \
             WHERE o.type IN ('U', 'V', 'SO', 'P', 'PC', 'FN', 'IF', 'TF', 'FS', 'FT') \
               AND o.is_ms_shipped = 0{} \
             UNION ALL \
             SELECT CAST(sy.name AS nvarchar(128)), N'synonym', CAST(s.name AS nvarchar(128)), \
                    CAST(NULL AS nvarchar(4000)), CAST(sy.base_object_name AS nvarchar(1035)), \
                    CAST(NULL AS bigint) \
             FROM {db}.sys.synonyms sy JOIN {db}.sys.schemas s ON s.schema_id = sy.schema_id \
             WHERE 1 = 1{} \
             UNION ALL \
             SELECT CAST(ty.name AS nvarchar(128)), N'type', CAST(s.name AS nvarchar(128)), \
                    CAST(NULL AS nvarchar(4000)), CAST(NULL AS nvarchar(1035)), \
                    CAST(NULL AS bigint) \
             FROM {db}.sys.types ty JOIN {db}.sys.schemas s ON s.schema_id = ty.schema_id \
             WHERE ty.is_user_defined = 1{} \
             ORDER BY 3, 1",
            only("s"),
            only("s"),
            only("s"),
        ))?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let name = text(r, 0)?;
                let kind = match text(r, 1)?.as_str() {
                    "table" => ObjectKind::Table,
                    "synonym" => ObjectKind::Synonym,
                    "sequence" => ObjectKind::Sequence,
                    "procedure" => ObjectKind::Procedure,
                    "function" => ObjectKind::Function,
                    "type" => ObjectKind::Type,
                    _ => ObjectKind::View,
                };
                let sch = text(r, 2)?;
                let target = text(r, 4).and_then(|b| parse_base_name(&b, database, &sch));
                Some(DbObject {
                    kind,
                    name,
                    schema: Some(sch),
                    database: Some(database.to_string()),
                    target,
                    comment: text(r, 3).filter(|c| !c.is_empty()),
                    approx_rows: r
                        .try_get::<i64, _>(5)
                        .ok()
                        .flatten()
                        .and_then(|n| u64::try_from(n).ok()),
                    args: None,
                })
            })
            .collect())
    }

    fn columns(&mut self, table: &TableRef) -> Result<Vec<ColumnMeta>> {
        let table = self.resolve_synonym(table)?;
        let (db, schema) = (
            table.database.as_deref().unwrap_or(""),
            table.schema.as_deref().unwrap_or("dbo"),
        );
        let qdb = br(db);
        let rows = self.rows(&format!(
            "SELECT CAST(c.name AS nvarchar(128)), {NATIVE_TYPE}, \
              CAST(c.is_nullable AS bit), CAST(c.is_identity AS bit), CAST(c.is_computed AS bit), \
              CAST(dc.definition AS nvarchar(4000)), \
              CAST(CASE WHEN EXISTS (SELECT 1 FROM {qdb}.sys.indexes i \
                 JOIN {qdb}.sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
                 WHERE i.is_primary_key = 1 AND ic.object_id = c.object_id AND ic.column_id = c.column_id) \
                THEN 1 ELSE 0 END AS bit) \
             FROM {qdb}.sys.columns c \
             JOIN {qdb}.sys.types ty ON ty.user_type_id = c.user_type_id \
             LEFT JOIN {qdb}.sys.default_constraints dc ON dc.object_id = c.default_object_id \
             WHERE c.object_id = OBJECT_ID({}) ORDER BY c.column_id",
            lit(&format!("{qdb}.{}.{}", br(schema), br(&table.name)))
        ))?;
        if rows.is_empty() {
            return Err(DbError::NotFound(format!("table {table}")));
        }
        Ok(rows
            .iter()
            .map(|r| {
                let mut c = ColumnMeta::new(
                    DbKind::MsSql,
                    &text(r, 0).unwrap_or_default(),
                    &text(r, 1).unwrap_or_default(),
                );
                c.nullable = flag(r, 2);
                c.auto_increment = flag(r, 3);
                c.computed = flag(r, 4);
                c.default = text(r, 5);
                c.is_pk = flag(r, 6);
                c
            })
            .collect())
    }

    fn use_database(&mut self, db: &str) -> Result<()> {
        self.rows(&format!("USE {}", br(db)))?;
        self.current = Some(db.to_string());
        Ok(())
    }

    fn current_database(&self) -> Option<String> {
        self.current.clone()
    }

    fn query_with(&mut self, sql: &str, opts: &ExecOptions) -> Result<ResultSet> {
        let (limit, timeout) = (opts.row_limit, opts.timeout);
        self.guarded("query", sql, opts, |me| {
            let Self {
                client, rt, cancel, ..
            } = me;
            rt.block_on(async {
                interruptible!(client, &cancel.0, timeout, read_first(client, sql, limit))
            })
        })
    }

    fn execute_with(&mut self, sql: &str, opts: &ExecOptions) -> Result<ExecOutcome> {
        let timeout = opts.timeout;
        self.guarded("execute", sql, opts, |me| {
            let Self {
                client, rt, cancel, ..
            } = me;
            // `execute` runs through `sp_executesql`, where a statement that changes
            // @@TRANCOUNT fails with error 266: transaction control goes as a plain batch
            if is_transaction_control(sql) {
                rt.block_on(async {
                    interruptible!(client, &cancel.0, timeout, async {
                        client.simple_query(sql).await?.into_results().await
                    })
                })?;
                return Ok(ExecOutcome { rows_affected: 0 });
            }
            let done = rt.block_on(async {
                interruptible!(client, &cancel.0, timeout, client.execute(sql, &[]))
            })?;
            Ok(ExecOutcome {
                rows_affected: done.total(),
            })
        })
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
        Some(self.cancel.clone())
    }

    fn explain(&mut self, sql: &str, analyze: bool) -> Result<Plan> {
        let started = Instant::now();
        let result = (|| {
            let xml = if analyze {
                // STATISTICS XML executes the batch: inside a transaction (or, in the caller's
                // open one, a savepoint) that is rolled back
                let open = self.trancount()? > 0;
                self.rows(if open {
                    "SAVE TRANSACTION dbx_explain"
                } else {
                    "BEGIN TRAN"
                })?;
                let r = self
                    .rows("SET STATISTICS XML ON")
                    .and_then(|_| self.plans_of(sql));
                let _ = self.rows("SET STATISTICS XML OFF");
                let _ = self.rows(if open {
                    "ROLLBACK TRANSACTION dbx_explain"
                } else {
                    "IF @@TRANCOUNT > 0 ROLLBACK TRAN"
                });
                r?
            } else {
                // SHOWPLAN_XML must be alone in its batch; the statement is planned, not run
                self.rows("SET SHOWPLAN_XML ON")?;
                let r = self.plans_of(sql);
                let _ = self.rows("SET SHOWPLAN_XML OFF");
                r?
            };
            let raw = xml.join("\n");
            let root = plan::from_mssql_xml(&raw).map_err(DbError::Query)?;
            Ok(Plan {
                root,
                raw,
                format: PlanFormat::Xml,
            })
        })();
        let what = if analyze {
            "explain analyze"
        } else {
            "explain"
        };
        log_statement(DbKind::MsSql, what, sql, self.read_only, started, result)
    }

    fn parts(
        &mut self,
        database: &str,
        schema: Option<&str>,
        table: Option<&str>,
    ) -> Result<Vec<(String, TablePart)>> {
        let db = self.database_or_current(database)?;
        // A synonym has the parts of its target.
        let at = table.map(|t| TableRef::new(Some(&db), schema, t));
        let (db, schema) = match at {
            None => (db, schema.map(str::to_string)),
            Some(at) => {
                let at = self.resolve_synonym(&at)?;
                let named = table.unwrap_or_default().to_string();
                let db = at.database.clone().unwrap_or(db);
                return Ok(parts::read(
                    DbKind::MsSql,
                    &db,
                    at.schema.as_deref(),
                    Some(&at.name),
                    |sql| self.text_rows(sql),
                )?
                .into_iter()
                .map(|(_, part)| (named.clone(), part))
                .collect());
            }
        };
        parts::read(DbKind::MsSql, &db, schema.as_deref(), None, |sql| {
            self.text_rows(sql)
        })
    }

    fn structure(&mut self, database: &str, scope: &StructureScope) -> Result<Structure> {
        let db = match database_or_current(self.current.clone(), database) {
            Ok(db) => db,
            Err(_) => text(&self.rows("SELECT CAST(DB_NAME() AS nvarchar(128))")?[0], 0)
                .ok_or_else(|| DbError::NotFound("no database selected".into()))?,
        };
        structure::introspect(DbKind::MsSql, &db, scope, |sql| {
            Ok(self
                .rows(sql)?
                .iter()
                .map(|r| (0..r.len()).map(|i| text(r, i)).collect())
                .collect())
        })
    }

    fn activity(
        &mut self,
        database: Option<&str>,
        top: Option<crate::pg::activity::TopSort>,
    ) -> Result<Option<crate::pg::activity::PgActivity>> {
        activity::read(database, top, |sql| self.text_rows(sql)).map(Some)
    }

    /// SQL Server has one signal, `KILL`: it ends the session. A cancel of the running query
    /// alone has no statement, and is refused.
    fn signal_backend(
        &mut self,
        pid: i32,
        terminate: bool,
        backend_start: Option<&str>,
        reader: Option<i32>,
        database: Option<&str>,
    ) -> Result<Option<bool>> {
        if !terminate {
            return Err(DbError::Query(
                "SQL Server cannot cancel the query of another session: KILL ends the session"
                    .into(),
            ));
        }
        let sql = activity::kill_sql(pid, backend_start, reader, database);
        let started = Instant::now();
        let result = self.text_rows(&sql).and_then(|rows| {
            activity::kill_outcome(pid, rows.first().map(Vec::as_slice)).map_err(DbError::Query)
        });
        log_statement(DbKind::MsSql, "signal", &sql, false, started, result).map(Some)
    }
}

/// One statement of [`MsSql::run_batch`]: the T-SQL to run, and the text the statement log
/// shows (a change's [`crate::mssql::change::Render::Preview`] text when it carries a secret).
#[derive(Clone, Copy, Debug)]
pub struct MsStep<'a> {
    pub run: &'a str,
    pub shown: &'a str,
}

/// Where [`MsSql::run_batch`] failed.
#[derive(Debug)]
pub enum MsBatchError {
    /// Before any step ran: the connection is read-only, a transaction is open, or `BEGIN`
    /// failed. Nothing changed.
    BeforeAny(DbError),
    /// The step at this index failed (or found no time left). A transactional batch is rolled
    /// back; else the steps before it stay.
    Step(usize, DbError),
    /// Every step ran and `COMMIT` failed. On `Timeout`, `Cancelled` or `Disconnected` the
    /// outcome is unknown: the server may have committed. Any other error rolled it back.
    Commit(DbError),
}

/// The least time `BEGIN` and `COMMIT` get, even when the batch's time is spent: a `COMMIT`
/// stopped early leaves the outcome unknown.
pub const CONTROL_FLOOR: Duration = Duration::from_secs(5);

/// The time left before `deadline`; `None` when there is no deadline.
fn left(deadline: Option<Instant>) -> Option<Duration> {
    deadline.map(|d| d.saturating_duration_since(Instant::now()))
}

impl MsSql {
    /// The table or view `table` names, with its database and schema filled in. A synonym stands
    /// for its target, and a target may itself be a synonym.
    fn resolve_synonym(&mut self, table: &TableRef) -> Result<TableRef> {
        let mut table = table.clone();
        for _ in 0..4 {
            let db = match table.database.clone() {
                Some(d) => d,
                None => text(&self.rows("SELECT CAST(DB_NAME() AS nvarchar(128))")?[0], 0)
                    .ok_or_else(|| DbError::NotFound("no database selected".into()))?,
            };
            let schema = table.schema.clone().unwrap_or_else(|| "dbo".into());
            table = TableRef::new(Some(&db), Some(&schema), &table.name);
            match self.synonym_target(&table, &db, &schema)? {
                Some(target) => table = target,
                None => break,
            }
        }
        Ok(table)
    }

    /// A catalog query with every cell as text (each cell is cast to `nvarchar` by the query).
    fn text_rows(&mut self, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
        Ok(self
            .rows(sql)?
            .iter()
            .map(|r| (0..r.len()).map(|i| text(r, i)).collect())
            .collect())
    }

    /// `database`, or the current one when it is empty (the login's default when none was
    /// selected).
    fn database_or_current(&mut self, database: &str) -> Result<String> {
        match database_or_current(self.current.clone(), database) {
            Ok(db) => Ok(db),
            Err(_) => text(&self.rows("SELECT CAST(DB_NAME() AS nvarchar(128))")?[0], 0)
                .ok_or_else(|| DbError::NotFound("no database selected".into())),
        }
    }

    /// The server facts of proposal §2.3: `ProductMajorVersion`, `Edition`, `EngineEdition`, and
    /// the `compatibility_level` of the current database. Unlogged.
    pub fn server(&mut self) -> Result<MsServer> {
        let rows = self.text_rows(SERVER_QUERY)?;
        server_facts(&rows)
    }

    /// The advanced-mode property read of `[database].[schema].[table]` (empty `database`: the
    /// current one): general facts, columns, constraints, indexes, permissions, statistics and
    /// the scripted DDL. Catalog queries only, three-part names, unlogged.
    pub fn table_props(
        &mut self,
        database: &str,
        schema: &str,
        table: &str,
    ) -> Result<crate::mssql::TableProps> {
        let db = self.database_or_current(database)?;
        props::read(&db, schema, table, |sql| self.text_rows(sql))
    }

    /// The server's logins and server roles, and the users and roles of `database` (empty: the
    /// current one), for the Logins and Users panels. Catalog queries only, unlogged.
    pub fn principals(&mut self, database: &str) -> Result<MsPrincipals> {
        let db = self.database_or_current(database)?;
        let server = self.server()?;
        principals::read(&db, &server, |sql| self.text_rows(sql))
    }

    /// Run a rendered change batch ([`crate::mssql::change::render`], in
    /// [`crate::mssql::change::run_order`]). With `transactional`
    /// ([`crate::mssql::change::batch_is_transactional`]) the batch runs as one transaction with
    /// `XACT_ABORT ON`, and a failure rolls it all back; else statement by statement, stopping at
    /// the first failure. The whole batch must end by `deadline` (`None`: no limit): each
    /// statement may take the time left, a step that finds none left fails with `Timeout`, and
    /// the cancel handle stops the running statement. `BEGIN` and `COMMIT` take the time left
    /// too, and at least [`CONTROL_FLOOR`]. Each statement is logged as its `shown` text. Never
    /// runs `USE`: the statements name their database. Answers the rows affected, or which part
    /// failed ([`MsBatchError`]).
    pub fn run_batch(
        &mut self,
        steps: &[MsStep<'_>],
        transactional: bool,
        deadline: Option<Instant>,
    ) -> std::result::Result<u64, MsBatchError> {
        if self.read_only {
            return Err(MsBatchError::BeforeAny(DbError::ReadOnly(
                "read-only: this connection is read-only".into(),
            )));
        }
        if steps.is_empty() {
            return Ok(0);
        }
        let control = || Some(left(deadline).unwrap_or(CONTROL_FLOOR).max(CONTROL_FLOOR));
        if transactional {
            if self.trancount().map_err(MsBatchError::BeforeAny)? > 0 {
                return Err(MsBatchError::BeforeAny(DbError::Query(
                    "a transaction is open on this connection; commit or roll it back first".into(),
                )));
            }
            // a plain batch: inside `sp_executesql` the SET would end with the call
            if let Err(e) = self.control("SET XACT_ABORT ON; BEGIN TRANSACTION", control()) {
                self.end_batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION");
                return Err(MsBatchError::BeforeAny(e));
            }
        }
        let mut affected = 0u64;
        for (at, step) in steps.iter().enumerate() {
            let outcome = match left(deadline) {
                Some(t) if t.is_zero() => Err(DbError::Timeout),
                timeout => self.run_step(step, timeout),
            };
            match outcome {
                Ok(n) => affected += n,
                Err(e) => {
                    if transactional {
                        self.end_batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION");
                    }
                    return Err(MsBatchError::Step(at, e));
                }
            }
        }
        if transactional {
            if let Err(e) = self.control("COMMIT TRANSACTION", control()) {
                self.end_batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION");
                return Err(MsBatchError::Commit(e));
            }
            self.end_batch("");
        }
        Ok(affected)
    }

    /// `BEGIN` or `COMMIT` as a plain batch, interruptible: the cancel handle or `timeout` stops
    /// it with a TDS Attention.
    fn control(&mut self, sql: &str, timeout: Option<Duration>) -> Result<()> {
        let Self {
            client, rt, cancel, ..
        } = self;
        rt.block_on(async {
            interruptible!(client, &cancel.0, timeout, async {
                client.simple_query(sql).await?.into_results().await
            })
        })
        .map(|_| ())
    }

    /// One statement of a batch, interruptible and logged.
    fn run_step(&mut self, step: &MsStep<'_>, timeout: Option<Duration>) -> Result<u64> {
        let started = Instant::now();
        let Self {
            client, rt, cancel, ..
        } = self;
        let result = rt
            .block_on(async {
                interruptible!(client, &cancel.0, timeout, client.execute(step.run, &[]))
            })
            .map(|done| done.total());
        log_statement(DbKind::MsSql, "execute", step.shown, false, started, result)
    }

    /// Close a transactional batch: run `before` (when not empty), then `SET XACT_ABORT OFF`.
    fn end_batch(&mut self, before: &str) {
        if !before.is_empty()
            && let Err(e) = self.rows(before)
        {
            tracing::warn!("SQL Server: {before} failed: {e}");
        }
        if let Err(e) = self.rows("SET XACT_ABORT OFF") {
            tracing::warn!("SQL Server: SET XACT_ABORT OFF failed: {e}");
        }
    }

    fn trancount(&mut self) -> Result<i32> {
        Ok(self
            .rows("SELECT @@TRANCOUNT")?
            .first()
            .and_then(|r| r.try_get::<i32, _>(0).ok().flatten())
            .unwrap_or(0))
    }

    fn plans_of(&mut self, sql: &str) -> Result<Vec<String>> {
        let Self { client, rt, .. } = self;
        rt.block_on(showplans(client, sql)).map_err(err)
    }

    /// Run `body` under the read-only backstop, and log it.
    fn guarded<T>(
        &mut self,
        what: &str,
        sql: &str,
        opts: &ExecOptions,
        body: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let ro = opts.read_only || self.read_only;
        let started = Instant::now();
        let result = (|| {
            if ro {
                if self.trancount()? > 0 {
                    return Err(DbError::ReadOnly(
                        "a transaction is open on this connection; commit or roll it back first"
                            .into(),
                    ));
                }
                self.rows("BEGIN TRAN")?;
            }
            let r = body(self);
            if ro {
                let _ = self.rows("IF @@TRANCOUNT > 0 ROLLBACK TRAN");
            }
            r
        })();
        log_statement(
            DbKind::MsSql,
            what,
            loggable(sql, opts),
            ro,
            started,
            result,
        )
    }
}

/// `[server].[db].[schema].[name]` (any suffix of it, brackets optional) → the target relation.
/// `None` for a linked-server (four-part) name, which cannot be browsed from here.
fn parse_base_name(base: &str, db: &str, schema: &str) -> Option<TableRef> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = base.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '[' if !quoted => quoted = true,
            ']' if quoted && chars.peek() == Some(&']') => {
                cur.push(']');
                chars.next();
            }
            ']' if quoted => quoted = false,
            '.' if !quoted => parts.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    parts.push(cur);
    let mut it = parts.into_iter().rev();
    let name = it.next()?;
    let sch = it.next();
    let dbn = it.next();
    if it.next().is_some() {
        return None;
    }
    Some(TableRef {
        database: Some(dbn.unwrap_or_else(|| db.to_string())),
        schema: Some(
            sch.filter(|s| !s.is_empty())
                .unwrap_or_else(|| schema.to_string()),
        ),
        name,
    })
}

/// A result column, typed from the TDS type token (no length or precision on the wire here).
fn column_meta(col: &tiberius::Column) -> ColumnMeta {
    use ColumnType::*;
    let native = match col.column_type() {
        Bit | Bitn => "bit",
        Int1 => "tinyint",
        Int2 => "smallint",
        Int4 | Intn => "int",
        Int8 => "bigint",
        Float4 => "real",
        Float8 | Floatn => "float",
        Money => "money",
        Money4 => "smallmoney",
        Decimaln | Numericn => "decimal",
        Datetime | Datetimen => "datetime",
        Datetime4 => "smalldatetime",
        Daten => "date",
        Timen => "time",
        Datetime2 => "datetime2",
        DatetimeOffsetn => "datetimeoffset",
        Guid => "uniqueidentifier",
        BigVarBin | BigBinary => "varbinary",
        Image => "image",
        BigVarChar => "varchar",
        BigChar => "char",
        NVarchar => "nvarchar",
        NChar => "nchar",
        Text => "text",
        NText => "ntext",
        Xml => "xml",
        Udt => "udt",
        SSVariant => "sql_variant",
        Null => "",
    };
    ColumnMeta::new(DbKind::MsSql, col.name(), native)
}

fn cell(d: ColumnData<'static>) -> Value {
    fn opt<T>(v: Option<T>, f: impl FnOnce(T) -> Value) -> Value {
        v.map_or(Value::Null, f)
    }
    match d {
        ColumnData::U8(v) => opt(v, |n| Value::Int(i64::from(n))),
        ColumnData::I16(v) => opt(v, |n| Value::Int(i64::from(n))),
        ColumnData::I32(v) => opt(v, |n| Value::Int(i64::from(n))),
        ColumnData::I64(v) => opt(v, Value::Int),
        ColumnData::F32(v) => opt(v, |x| Value::Float(f64::from(x))),
        ColumnData::F64(v) => opt(v, Value::Float),
        ColumnData::Bit(v) => opt(v, Value::Bool),
        ColumnData::String(v) => opt(v, |s| Value::Text(s.into_owned())),
        ColumnData::Guid(v) => opt(v, |u| Value::Uuid(u.to_string())),
        ColumnData::Binary(v) => opt(v, |b| Value::Bytes(b.into_owned())),
        ColumnData::Numeric(v) => opt(v, |n| Value::Decimal(decimal(n.value(), n.scale()))),
        ColumnData::Xml(v) => opt(v, |x| Value::Text(x.into_owned().into_string())),
        ColumnData::DateTime(v) => opt(v, |t| {
            let date = base_1900().checked_add_signed(TimeDelta::days(i64::from(t.days())));
            let frag = i64::from(t.seconds_fragments()); // 1/300 s
            let (secs, ms) = (frag / 300, (frag % 300 * 1000 + 150) / 300);
            date.map_or_else(
                || Value::Text(format!("{} days, {frag}/300 s", t.days())),
                |d| {
                    Value::DateTime(stamp(
                        d,
                        (secs / 3600) as u32,
                        (secs / 60 % 60) as u32,
                        (secs % 60) as u32,
                        ms as u32 * 1_000_000,
                    ))
                },
            )
        }),
        ColumnData::SmallDateTime(v) => opt(v, |t| {
            let date = base_1900().checked_add_signed(TimeDelta::days(i64::from(t.days())));
            let mins = u32::from(t.seconds_fragments()); // minutes since midnight
            date.map_or_else(
                || Value::Text(format!("{} days, {mins} min", t.days())),
                |d| Value::DateTime(stamp(d, mins / 60, mins % 60, 0, 0)),
            )
        }),
        ColumnData::Date(v) => opt(v, |d| {
            date_of(d.days()).map_or_else(
                || Value::Text(format!("day {}", d.days())),
                |d| Value::Date(d.format("%Y-%m-%d").to_string()),
            )
        }),
        ColumnData::Time(v) => opt(v, |t| Value::Time(time_of(t.increments(), t.scale()))),
        ColumnData::DateTime2(v) => opt(v, |t| {
            date_of(t.date().days()).map_or_else(
                || Value::Text(format!("day {}", t.date().days())),
                |d| {
                    Value::DateTime(format!(
                        "{} {}",
                        d.format("%Y-%m-%d"),
                        time_of(t.time().increments(), t.time().scale())
                    ))
                },
            )
        }),
        ColumnData::DateTimeOffset(v) => opt(v, |t| {
            // the stored date and time are UTC; the offset (minutes) says how to show them
            let dt = t.datetime2();
            let offset = i64::from(t.offset());
            let local = date_of(dt.date().days()).map(|d| {
                let nanos = nanos_of(dt.time().increments(), dt.time().scale());
                d.and_time(NaiveTime::default())
                    + TimeDelta::nanoseconds(nanos)
                    + TimeDelta::minutes(offset)
            });
            local.map_or_else(
                || Value::Text(format!("day {}", dt.date().days())),
                |l| {
                    let sign = if offset < 0 { '-' } else { '+' };
                    Value::DateTimeTz(format!(
                        "{} {}{sign}{:02}:{:02}",
                        l.date().format("%Y-%m-%d"),
                        time_of(
                            nanos_of_day(&l),
                            9 // nanosecond increments
                        ),
                        offset.abs() / 60,
                        offset.abs() % 60
                    ))
                },
            )
        }),
    }
}

fn base_1900() -> NaiveDate {
    NaiveDate::from_ymd_opt(1900, 1, 1).expect("valid date")
}

/// Days since 0001-01-01 → date.
fn date_of(days: u32) -> Option<NaiveDate> {
    NaiveDate::from_num_days_from_ce_opt(i32::try_from(days).ok()? + 1)
}

fn stamp(d: NaiveDate, h: u32, m: u32, s: u32, nanos: u32) -> String {
    let frac = fraction(u64::from(nanos), 9);
    format!("{} {h:02}:{m:02}:{s:02}{frac}", d.format("%Y-%m-%d"))
}

/// `increments` of 10^-`scale` seconds since midnight → nanoseconds.
fn nanos_of(increments: u64, scale: u8) -> i64 {
    (increments * 10u64.pow(9 - u32::from(scale.min(9)))) as i64
}

fn nanos_of_day(t: &chrono::NaiveDateTime) -> u64 {
    u64::from(t.num_seconds_from_midnight()) * 1_000_000_000 + u64::from(t.nanosecond())
}

/// `HH:MM:SS[.fraction]` for `increments` of 10^-`scale` seconds since midnight.
fn time_of(increments: u64, scale: u8) -> String {
    let scale = u32::from(scale.min(9));
    let unit = 10u64.pow(scale);
    let secs = increments / unit;
    let frac = fraction(increments % unit, scale);
    format!(
        "{:02}:{:02}:{:02}{frac}",
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60
    )
}

/// `.123` for `v` of 10^-`digits`, trailing zeros trimmed; empty when zero.
fn fraction(v: u64, digits: u32) -> String {
    if v == 0 {
        return String::new();
    }
    let s = format!("{v:0width$}", width = digits as usize);
    format!(".{}", s.trim_end_matches('0'))
}

/// A scaled integer as plain decimal text (`-1250`, scale 2 → `-12.50`).
fn decimal(value: i128, scale: u8) -> String {
    let neg = value < 0;
    let digits = value.unsigned_abs().to_string();
    let scale = usize::from(scale);
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = padded.split_at(padded.len() - scale);
    let sign = if neg { "-" } else { "" };
    if scale == 0 {
        format!("{sign}{int}")
    } else {
        format!("{sign}{int}.{frac}")
    }
}

#[cfg(test)]
mod tests {
    use chrono::Datelike;

    use super::*;
    use crate::conn::parse_connection_string;
    use crate::driver::connect;

    #[test]
    fn transaction_control() {
        for sql in [
            "BEGIN TRAN",
            "BEGIN TRANSACTION",
            "begin",
            "COMMIT",
            "COMMIT;",
            "ROLLBACK TRAN",
            "SAVE TRANSACTION x",
            "BEGIN DISTRIBUTED TRANSACTION",
        ] {
            assert!(is_transaction_control(sql), "{sql}");
        }
        for sql in ["BEGIN TRY", "SELECT 1", "UPDATE t SET a = 1"] {
            assert!(!is_transaction_control(sql), "{sql}");
        }
    }

    #[test]
    fn decimals() {
        assert_eq!(decimal(-1250, 2), "-12.50");
        assert_eq!(decimal(5, 3), "0.005");
        assert_eq!(decimal(42, 0), "42");
        assert_eq!(decimal(0, 4), "0.0000");
    }

    #[test]
    fn times_and_dates() {
        assert_eq!(time_of(36_000_000_000, 7), "01:00:00");
        assert_eq!(time_of(1_234_567_890, 7), "00:02:03.456789");
        assert_eq!(date_of(0).unwrap().to_string(), "0001-01-01");
        assert_eq!(date_of(738_000).unwrap().year(), 2021);
        let dt = ColumnData::DateTime(Some(tiberius::time::DateTime::new(0, 300 * 3661 + 2)));
        assert_eq!(cell(dt), Value::DateTime("1900-01-01 01:01:01.007".into()));
        let dto = tiberius::time::DateTimeOffset::new(
            tiberius::time::DateTime2::new(
                tiberius::time::Date::new(738_000),
                tiberius::time::Time::new(23 * 3600 * 10_000_000, 7),
            ),
            90,
        );
        // 23:00 UTC at +01:30 is 00:30 the next day
        let Value::DateTimeTz(s) = cell(ColumnData::DateTimeOffset(Some(dto))) else {
            panic!("not a DateTimeTz")
        };
        assert!(s.ends_with("00:30:00+01:30"), "{s}");
    }

    #[test]
    fn base_names() {
        let t = parse_base_name("[srv].[Sales].[dbo].[Orders]", "x", "y");
        assert_eq!(t, None);
        let t = parse_base_name("[Sales].[dbo].[Or]]ders]", "x", "y").unwrap();
        assert_eq!(t, TableRef::new(Some("Sales"), Some("dbo"), "Or]ders"));
        let t = parse_base_name("[dbo].[T]", "Cur", "y").unwrap();
        assert_eq!(t, TableRef::new(Some("Cur"), Some("dbo"), "T"));
        let t = parse_base_name("T", "Cur", "sch").unwrap();
        assert_eq!(t, TableRef::new(Some("Cur"), Some("sch"), "T"));
    }

    #[test]
    fn integrated_auth_is_unsupported() {
        let mut cfg = ConnectionConfig::new(DbKind::MsSql);
        cfg.integrated_auth = true;
        assert!(matches!(connect(&cfg), Err(DbError::Unsupported(_))));
    }

    #[test]
    fn server_facts_from_serverproperty() {
        let cell = |t: &str| Some(t.to_string());
        let rows = vec![vec![
            cell("15"),
            cell("15.0.2000.5"),
            cell("Express Edition"),
            cell("4"),
            None,
        ]];
        let s = server_facts(&rows).unwrap();
        assert_eq!((s.major, s.engine_edition, s.compat), (15, 4, None));
        assert!(crate::mssql::version::is_advanced(&s));
        assert!(server_facts(&[]).is_err());
        assert!(server_facts(&[vec![None, None, None, None, None]]).is_err());
        assert!(SERVER_QUERY.contains("SERVERPROPERTY('EngineEdition')"));
    }

    /// The advanced mode on a live server: facts, a table's properties, principals, and a change
    /// batch that runs in a transaction. Same variable as [`live_server`].
    #[test]
    #[ignore = "needs DBX_TEST_MSSQL_URL"]
    fn live_advanced_mode() {
        use crate::mssql::change::{self, MsChange, Render, TableTarget};
        let url = std::env::var("DBX_TEST_MSSQL_URL").expect("DBX_TEST_MSSQL_URL");
        let cfg = parse_connection_string(&url).unwrap();
        let mut c = connect(&cfg).unwrap();
        let ms = c.as_mssql().expect("a SQL Server session");
        let server = ms.server().unwrap();
        assert!(server.major >= 14 || server.is_azure(), "{server:?}");

        let t = format!("dbx_adv_{}", std::process::id());
        let _ = ms.rows(&format!("DROP TABLE IF EXISTS dbo.{t}"));
        ms.rows(&format!(
            "CREATE TABLE dbo.{t} (id int IDENTITY PRIMARY KEY, qty decimal(10,2) NOT NULL \
             CONSTRAINT DF_{t}_qty DEFAULT 0, CONSTRAINT CK_{t} CHECK (qty >= 0))"
        ))
        .unwrap();
        let target = TableTarget {
            database: "master".into(),
            schema: "dbo".into(),
            name: t.clone(),
        };
        let batch = vec![
            MsChange::SetTableComment {
                table: target.clone(),
                comment: Some("it's".into()),
            },
            MsChange::CreateIndex {
                table: target.clone(),
                index: change::IndexDef {
                    name: format!("IX_{t}"),
                    columns: vec!["qty DESC".into()],
                    ..Default::default()
                },
            },
        ];
        let sql = change::render_batch(&batch, Render::Run).unwrap();
        let steps: Vec<MsStep> = sql.iter().map(|s| MsStep { run: s, shown: s }).collect();
        ms.run_batch(&steps, change::batch_is_transactional(&batch), None)
            .unwrap();
        // a failing batch rolls back the whole transaction
        let bad = ["ALTER TABLE dbo.missing_x ADD y int".to_string()];
        let first = format!("ALTER TABLE dbo.{t} ADD z int NULL");
        let steps = [
            MsStep {
                run: &first,
                shown: &first,
            },
            MsStep {
                run: &bad[0],
                shown: &bad[0],
            },
        ];
        assert!(matches!(
            ms.run_batch(&steps, true, None),
            Err(MsBatchError::Step(1, _))
        ));
        // no time left: the first step times out, and nothing ran
        let gone = Some(Instant::now());
        assert!(matches!(
            ms.run_batch(&steps, true, gone),
            Err(MsBatchError::Step(0, DbError::Timeout))
        ));

        let p = ms.table_props("master", "dbo", &t).unwrap();
        assert_eq!(p.general.comment.as_deref(), Some("it's"));
        assert!(p.columns.iter().all(|c| c.name != "z"), "rolled back");
        assert!(p.columns[0].identity.is_some() && p.columns[0].primary_key);
        assert_eq!(p.columns[1].default_name, Some(format!("DF_{t}_qty")));
        assert!(
            p.indexes
                .iter()
                .any(|i| i.name == format!("IX_{t}") && !i.definition.is_empty())
        );
        assert!(
            p.constraints
                .iter()
                .any(|c| c.definition.starts_with("CHECK"))
        );
        assert!(p.ddl.contains(&format!("CREATE TABLE [dbo].[{t}]")));

        let principals = ms.principals("master").unwrap();
        assert!(
            principals
                .server_roles
                .iter()
                .any(|r| r.name == "sysadmin" && r.fixed)
        );
        assert!(principals.users.iter().any(|u| u.name == "dbo"));

        ms.rows(&format!("DROP TABLE dbo.{t}")).unwrap();
    }

    /// Needs a server: `DBX_TEST_MSSQL_URL=sqlserver://sa:pw@localhost/master?trustServerCertificate=true`.
    #[test]
    #[ignore = "needs DBX_TEST_MSSQL_URL"]
    fn live_server() {
        let url = std::env::var("DBX_TEST_MSSQL_URL").expect("DBX_TEST_MSSQL_URL");
        let cfg = parse_connection_string(&url).unwrap();
        let mut c = connect(&cfg).unwrap();
        c.ping().unwrap();
        let dbs = c.databases().unwrap();
        assert!(dbs.iter().any(|d| d == "master"), "{dbs:?}");
        let schemas = c.schemas("master").unwrap();
        assert!(schemas.iter().any(|s| s == "dbo"), "{schemas:?}");

        let t = format!("dbx_t_{}", std::process::id());
        let _ = c.execute(&format!("DROP SYNONYM dbo.{t}_syn"));
        let _ = c.execute(&format!("DROP VIEW dbo.{t}_v"));
        let _ = c.execute(&format!("DROP TABLE dbo.{t}"));
        c.execute(&format!(
            "CREATE TABLE dbo.{t} (id int IDENTITY PRIMARY KEY, name nvarchar(40) NOT NULL, \
             price decimal(10,2) NULL DEFAULT 0, born date NULL, seen datetime2(3) NULL, \
             at datetimeoffset NULL, token uniqueidentifier NULL, flag bit NULL, \
             twice AS (id * 2))"
        ))
        .unwrap();
        c.execute(&format!(
            "CREATE VIEW dbo.{t}_v AS SELECT id, name FROM dbo.{t}"
        ))
        .unwrap();
        c.execute(&format!("CREATE SYNONYM dbo.{t}_syn FOR dbo.{t}"))
            .unwrap();
        let ins = c
            .execute(&format!(
                "INSERT INTO dbo.{t} (name, price, born, seen, at, token, flag) VALUES \
                 (N'Ada', 12.5, '1815-12-10', '2020-01-02 03:04:05.678', \
                 '2020-01-02 03:04:05 +01:30', '6F9619FF-8B86-D011-B42D-00C04FC964FF', 1), \
                 (N'Bob', NULL, NULL, NULL, NULL, NULL, NULL)"
            ))
            .unwrap();
        assert_eq!(ins.rows_affected, 2);

        let objs = c.objects("master", Some("dbo")).unwrap();
        let find = |n: &str| objs.iter().find(|o| o.name == n).cloned();
        assert_eq!(find(&t).unwrap().kind, ObjectKind::Table);
        assert_eq!(find(&format!("{t}_v")).unwrap().kind, ObjectKind::View);
        let syn = find(&format!("{t}_syn")).unwrap();
        assert_eq!(syn.kind, ObjectKind::Synonym);
        assert_eq!(syn.target.unwrap().name, t);

        let cols = c
            .columns(&TableRef::new(
                Some("master"),
                Some("dbo"),
                &format!("{t}_syn"),
            ))
            .unwrap();
        assert_eq!(cols[0].name, "id");
        assert!(cols[0].is_pk && cols[0].auto_increment && !cols[0].nullable);
        assert_eq!(cols[1].native_type, "nvarchar(40)");
        assert!(cols[2].default.is_some());
        assert!(cols.last().unwrap().computed);

        let scope = crate::dbml::StructureScope {
            schema: Some("dbo".into()),
            tables: vec![t.clone()],
        };
        let dbml = crate::dbml::to_dbml(&c.structure("master", &scope).unwrap());
        for want in [
            format!("Table {t} {{"),
            "id int [pk, increment]".to_string(),
            "price decimal(10,2) [default: 0]".to_string(),
        ] {
            assert!(dbml.contains(&want), "{want} in {dbml}");
        }

        let rs = c
            .query(
                &format!(
                    "SELECT id, name, price, born, seen, token, flag FROM dbo.{t} ORDER BY id"
                ),
                None,
            )
            .unwrap();
        assert_eq!(rs.rows.len(), 2);
        assert_eq!(rs.rows[0][1], Value::Text("Ada".into()));
        assert_eq!(rs.rows[0][2], Value::Decimal("12.50".into()));
        assert_eq!(rs.rows[0][3], Value::Date("1815-12-10".into()));
        assert_eq!(
            rs.rows[0][4],
            Value::DateTime("2020-01-02 03:04:05.678".into())
        );
        assert_eq!(
            rs.rows[0][5],
            Value::Uuid("6f9619ff-8b86-d011-b42d-00c04fc964ff".into())
        );
        assert_eq!(rs.rows[0][6], Value::Bool(true));
        assert_eq!(rs.rows[1][2], Value::Null);
        let rs = c
            .query(&format!("SELECT id FROM dbo.{t}"), Some(1))
            .unwrap();
        assert!(rs.truncated && rs.rows.len() == 1);
        // the session survives a half-read result
        c.ping().unwrap();
        assert!(matches!(c.query("SELEC 1", None), Err(DbError::Query(_))));

        // read-only backstop: the write runs and is rolled back
        let count = |c: &mut Box<dyn Connection>| {
            c.query(&format!("SELECT count(*) FROM dbo.{t}"), None)
                .unwrap()
                .rows[0][0]
                .clone()
        };
        let ro = ExecOptions::read_only();
        c.execute_with(&format!("DELETE FROM dbo.{t}"), &ro)
            .unwrap();
        assert_eq!(count(&mut c), Value::Int(2));
        c.execute("BEGIN TRAN").unwrap();
        assert!(matches!(
            c.query_with("SELECT 1", &ro),
            Err(DbError::ReadOnly(_))
        ));
        c.execute("ROLLBACK TRAN").unwrap();

        // timeout and cancel through an Attention; the session stays usable
        let to = ExecOptions {
            timeout: Some(Duration::from_millis(300)),
            ..ExecOptions::default()
        };
        assert_eq!(
            c.execute_with("WAITFOR DELAY '00:00:05'", &to),
            Err(DbError::Timeout)
        );
        c.ping().unwrap();
        let h = c.cancel_handle().unwrap();
        let th = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            h.cancel().unwrap();
        });
        assert_eq!(
            c.query("WAITFOR DELAY '00:00:10'; SELECT 1", None),
            Err(DbError::Cancelled)
        );
        th.join().unwrap();
        c.ping().unwrap();

        // plans
        let p = c
            .explain(&format!("SELECT * FROM dbo.{t} WHERE id > 0"), false)
            .unwrap();
        assert_eq!(p.format, PlanFormat::Xml);
        assert!(p.root.est_rows.is_some(), "{p:?}");
        let p = c.explain(&format!("DELETE FROM dbo.{t}"), true).unwrap();
        assert!(p.root.count() >= 1);
        assert_eq!(count(&mut c), Value::Int(2));

        // approximate counts
        let objs = c.objects("master", Some("dbo")).unwrap();
        let find = |n: &str| objs.iter().find(|o| o.name == n).cloned().unwrap();
        assert_eq!(find(&t).approx_rows, Some(2));
        assert_eq!(find(&format!("{t}_v")).approx_rows, None);

        c.execute(&format!("DROP SYNONYM dbo.{t}_syn")).unwrap();
        c.execute(&format!("DROP VIEW dbo.{t}_v")).unwrap();
        c.execute(&format!("DROP TABLE dbo.{t}")).unwrap();

        c.use_database("master").unwrap();
        assert_eq!(c.current_database().as_deref(), Some("master"));
        let rs = c.query("SELECT DB_NAME()", None).unwrap();
        assert_eq!(rs.rows[0][0], Value::Text("master".into()));
    }
}
