//! The `kubiq-sql-read` and `kubiq-sql-write` servers: an agent's way into a project's databases.
//!
//! The two answer the same reading tools. `execute`, `apply_changes`, `edit_rows`,
//! `cancel_backend` and `terminate_backend` are the write server's alone ([`write_only`]). What an agent may touch is the user's choice per connection
//! (`DbAgentAccess`, set in the connection form): the read server sees every `ro` and `rw`
//! connection and always runs under the read-only guard; the write server sees `rw` connections
//! only. The host enforces both again in [`crate::db::AgentDb`], so a mistake here cannot turn a
//! read into a write.
//!
//! **No write runs before the user applies it** (`D262`). A write tool checks its arguments,
//! renders its SQL and files it in [`confirm::Writes`], which arms a confirm dialog for the end of
//! the turn. The outcome is the agent's next prompt. `confirm` holds the rest of that path.
//!
//! The advanced mode's tools need a connection with the advanced mode on
//! ([`AgentConn::advanced`]) of an engine that serves the tool ([`AdminFeature::served_by`]).
//! `table_properties`, `list_roles` and `apply_changes` serve PostgreSQL and SQL Server: each
//! answers in the engine's own shape, and the change JSON is the engine's own (`PgChange` or
//! `MsChange`). Every other advanced tool (`object_properties`, `object_ddl`, `list_tablespaces`,
//! `list_settings`, `list_activity`, `cancel_backend`, `terminate_backend`, `run_maintenance`,
//! `export_table`, `import_table`, `backup_database`, `restore_database`) serves PostgreSQL
//! only, and refuses a SQL Server connection by name. `preview_changes` is a pure rendering and
//! needs no connection: its required `engine` argument names the change JSON.
//!
//! - `docs`: a document connection's tools (MongoDB, Cosmos DB): `collections`, `find`,
//!   `aggregate`, `sample_schema` (both servers), `query` on Cosmos DB, and `edit_documents`
//!   (the write server, confirmed)
//! - `copy`: `export_table` (both servers, a file inside the project) and `import_table` (the
//!   write server, confirmed), over `COPY`
//! - `utility`: `backup_database` and `restore_database` (the write server, confirmed), through
//!   `pg_dump` or `pg_restore`, on a file inside the project
//! - `encode`: a result as TOON, with the cell rules and the output cap
//! - `blobs`: what a cut or binary cell was, kept for `get_blob`
//! - `confirm`: the writes waiting for the user, and the report of how they went
//! - `plans`: the plans agents name by id, per project, in memory; `plan_tools`: the tools that
//!   read, save, compare, show, annotate and propose on them (both servers)
//!
//! **Each call runs on a thread of its own** ([`super::server::handle`]), at most [`MAX_CALLS`] at
//! once, because a query waits on a server for as long as the user allowed. The slot is claimed
//! before the thread is spawned and released when the call ends.
//!
//! **Answers are text.** A tool returns `Value::String` holding TOON, which the listener sends as
//! it is. `get_blob` is the exception — JSON, because what it returns is an arbitrary text — and
//! `export_dbml`, whose answer is the DBML itself.

pub mod blobs;
pub mod confirm;
mod copy;
mod docs;
pub mod encode;
pub mod plan_tools;
pub mod plans;
pub(crate) mod space;
mod utility;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kubiq_db::admin::{AdminBatch, Principals, Render, TableProps};
use kubiq_db::conn::DbKind;
use kubiq_db::mssql::change::MsChange;
use kubiq_db::pg::change::PgChange;
use kubiq_proto::db::{
    AdminFeature, DbAgentAccess, DbFailure, DbFailureKind, DbListing, DbNode, DbOutcome, RowEdit,
};
use kubiq_proto::db::{MaintenanceAction, MaintenanceTarget};
use kubiq_proto::ids::{DbConnId, ProjectId};
use kubiq_proto::work::AgentId;
use serde_json::{Map, Value, json};

use super::registry::AgentFacts;
use super::space_user::SpaceUser;
use crate::armed::Armed;
use crate::db::agent::{AgentConn, AgentDb, AgentRun, StmtResult, split};
use crate::db::editors::{EditMode, EditedBy, EditorReport};
use blobs::Blobs;
use confirm::{Caller, PendingWrite, Write, Writes};
use encode::{Header, Outcome, Statement};

/// The most SQL calls served at once; the next is refused as busy.
pub const MAX_CALLS: usize = 8;
/// The most statements an `execute` or an editor run may carry.
pub const MAX_STATEMENTS: usize = 20;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_BLOB_LENGTH: usize = 20_000;
const MAX_BLOB_LENGTH: usize = 100_000;
const MAX_NAME: usize = 64;

/// The most row edits one `edit_rows` call may carry.
pub const MAX_ROW_EDITS: usize = 200;
/// The most changes one `apply_changes` or `preview_changes` call may carry.
pub const MAX_CHANGES: usize = 50;

/// How the SQL tools reach the databases. Cheap to clone; every clone shares one blob cache, one
/// count of calls in flight, and one table of writes waiting for the user.
#[derive(Clone)]
pub struct SqlReach {
    pub db: AgentDb,
    blobs: Arc<Blobs>,
    inflight: Arc<AtomicUsize>,
    /// Where a write's confirm dialog is armed (`D210`, `D262`).
    armed: Arc<Armed>,
    /// The writes waiting for the user. The coordinator decides and takes them.
    pub writes: Arc<Writes>,
    /// The plans agents can name (§12 of the PostgreSQL plan): `explain`'s, `analyze_plan`'s and
    /// the window's "Ask agent".
    pub plans: Arc<plans::Plans>,
    /// The user of the space that calls. `db` then holds only what this user selected.
    space: Option<SpaceUser>,
}

/// A claimed place among the [`MAX_CALLS`]; released on drop.
pub struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SqlReach {
    pub fn new(db: AgentDb, armed: Arc<Armed>) -> Self {
        Self {
            db,
            blobs: Arc::new(Blobs::default()),
            inflight: Arc::new(AtomicUsize::new(0)),
            armed,
            writes: Arc::new(Writes::default()),
            plans: Arc::new(plans::Plans::default()),
            space: None,
        }
    }

    /// A place for one more call, or `None` when [`MAX_CALLS`] are running.
    pub fn claim(&self) -> Option<Slot> {
        let taken = self.inflight.fetch_add(1, Ordering::SeqCst);
        if taken >= MAX_CALLS {
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot(Arc::clone(&self.inflight)))
    }
}

/// Call one tool. `write` is whether this is the write server.
pub fn call(
    write: bool,
    tool: &str,
    arguments: &Value,
    facts: &AgentFacts,
    reach: &SqlReach,
) -> Result<Value, String> {
    if !write && write_only(tool) {
        return Err(format!("unknown tool: {tool}"));
    }
    let who = Who::new(facts)?;
    let scoped = space::scoped(facts, &who, reach, tool)?;
    let reach = scoped.as_ref().unwrap_or(reach);
    let bound = space::on_its_database(write, tool, &who, arguments, reach)?;
    let args = Args(bound.as_ref().unwrap_or(arguments));
    match tool {
        "list_connections" => list_connections(write, &who, reach),
        "list_objects" => list_objects(write, &who, &args, reach),
        "describe_table" => describe_table(write, &who, &args, reach),
        "table_properties" => table_properties(write, &who, &args, reach),
        "object_properties" => object_properties(write, &who, &args, reach, false),
        "object_ddl" => object_properties(write, &who, &args, reach, true),
        "list_roles" => list_roles(write, &who, &args, reach),
        "list_tablespaces" => list_tablespaces(write, &who, &args, reach),
        "list_settings" => list_settings(write, &who, &args, reach),
        "preview_changes" => preview_changes(&args),
        "export_dbml" => export_dbml(write, &who, &args, reach),
        "query" => query(write, &who, &args, reach),
        "execute" => execute(&who, &args, reach),
        "apply_changes" => apply_changes(&who, &args, reach),
        "edit_rows" => edit_rows(&who, &args, reach),
        "list_activity" => list_activity(write, &who, &args, reach),
        "explain" => explain(write, &who, &args, reach),
        "analyze_plan" => plan_tools::analyze_plan(&who, &args, reach),
        "save_plan" => plan_tools::save_plan(&who, &args, reach),
        "read_plan" => plan_tools::read_plan(&who, &args, reach),
        "compare_plans" => plan_tools::compare_plans(&who, &args, reach),
        "show_plan" => plan_tools::show_plan(&who, &args, reach),
        "annotate_plan" => plan_tools::annotate_plan(&who, &args, reach),
        "propose" => plan_tools::propose(&who, &args, reach),
        "try_index" => plan_tools::try_index(&who, &args, reach),
        "cancel_backend" => signal_backend(&who, &args, reach, false),
        "terminate_backend" => signal_backend(&who, &args, reach, true),
        "run_maintenance" => run_maintenance(&who, &args, reach),
        "export_table" => copy::export_table(write, &who, &args, reach),
        "import_table" => copy::import_table(&who, &args, reach),
        "backup_database" => utility::backup_database(&who, &args, reach),
        "restore_database" => utility::restore_database(&who, &args, reach),
        "get_blob" => get_blob(&who, &args, reach),
        "collections" => docs::collections(write, &who, &args, reach),
        "find" => docs::find(write, &who, &args, reach),
        "aggregate" => docs::aggregate(write, &who, &args, reach),
        "sample_schema" => docs::sample_schema(write, &who, &args, reach),
        "edit_documents" => docs::edit_documents(&who, &args, reach),
        "open_editor" => open_editor(write, &who, &args, reach),
        "read_editor" => read_editor(&who, &args, reach),
        "edit_editor" => edit_editor(&who, &args, reach),
        "run_editor" => run_editor(write, &who, &args, reach),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// The tools only the write server answers. The read server refuses them by name, before
/// anything is read.
pub fn write_only(tool: &str) -> bool {
    matches!(
        tool,
        "execute"
            | "apply_changes"
            | "edit_rows"
            | "edit_documents"
            | "cancel_backend"
            | "terminate_backend"
            | "run_maintenance"
            | "import_table"
            | "backup_database"
            | "restore_database"
    )
}

// ── who is asking ─────────────────────────────────────────────────────────────────────────────

struct Who<'a> {
    key: &'a str,
    title: &'a str,
    project: ProjectId,
    path: std::path::PathBuf,
    visits: Option<String>,
    space: bool,
}

impl<'a> Who<'a> {
    fn new(facts: &'a AgentFacts) -> Result<Self, String> {
        let project = facts
            .project
            .id
            .parse::<ProjectId>()
            .map_err(|_| "this agent's project is not one the host knows".to_string())?;
        Ok(Self {
            key: &facts.key,
            title: &facts.name,
            project,
            path: std::path::PathBuf::from(&facts.project.path),
            visits: facts.visits.then(|| facts.project.name.clone()),
            space: facts.space_user.is_some(),
        })
    }

    /// The caller as a write keeps it. A write is confirmed in the calling conversation's own
    /// dialog, so a terminal pane, which has none, cannot write. A space asks in its window, and its
    /// write is never filed for an agent.
    fn caller(&self) -> Result<Caller, String> {
        let agent: AgentId = match self.space {
            true => AgentId::generate(),
            false => self.key.parse().map_err(|_| {
                "a database write needs the user's confirmation in the calling conversation, and \
                 this agent is a terminal pane with no conversation to ask in"
                    .to_string()
            })?,
        };
        Ok(Caller {
            agent,
            key: self.key.to_string(),
            title: self.title.to_string(),
            project: self.project,
            path: self.path.clone(),
            visits: self.visits.clone(),
        })
    }

    /// Whose blobs the results of `conn` are. What a space reads is bound to the connection, so it is
    /// gone when the user takes the connection away.
    fn blobs(&self, conn: DbConnId) -> String {
        match self.space {
            true => format!("{}#{conn}", self.key),
            false => self.key.to_string(),
        }
    }

    fn of(caller: &'a Caller) -> Self {
        Self {
            key: &caller.key,
            title: &caller.title,
            project: caller.project,
            path: caller.path.clone(),
            visits: caller.visits.clone(),
            space: caller.key.parse::<AgentId>().is_err(),
        }
    }
}

// ── arguments ─────────────────────────────────────────────────────────────────────────────────

struct Args<'a>(&'a Value);

impl Args<'_> {
    fn text(&self, name: &str) -> Result<Option<&str>, String> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(format!("'{name}' must be a string")),
        }
    }

    fn required_text(&self, name: &str) -> Result<&str, String> {
        self.text(name)?
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| format!("'{name}' is required"))
    }

    /// A non-empty string, or `None`.
    fn optional(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self
            .text(name)?
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string))
    }

    fn name(&self, key: &str) -> Result<String, String> {
        let name = self.required_text(key)?.trim().to_string();
        if name.chars().count() > MAX_NAME {
            return Err(format!("'{key}' is at most {MAX_NAME} characters"));
        }
        Ok(name)
    }

    fn integer(&self, name: &str, min: u64, max: u64) -> Result<Option<u64>, String> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => {
                let n = value
                    .as_u64()
                    .ok_or_else(|| format!("'{name}' must be a whole number"))?;
                if !(min..=max).contains(&n) {
                    return Err(format!("'{name}' must be between {min} and {max}"));
                }
                Ok(Some(n))
            }
        }
    }

    fn flag(&self, name: &str, default: bool) -> Result<bool, String> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("'{name}' must be true or false")),
        }
    }

    fn required_integer(&self, name: &str, min: u64, max: u64) -> Result<u64, String> {
        self.integer(name, min, max)?
            .ok_or_else(|| format!("'{name}' is required (between {min} and {max})"))
    }
}

/// The three sizes every run takes.
struct Limits {
    max_rows: usize,
    max_field_size: usize,
    timeout: Duration,
}

impl Limits {
    fn read(args: &Args) -> Result<Self, String> {
        Ok(Self {
            max_rows: args.required_integer("max_rows", 1, 10_000)? as usize,
            max_field_size: args.required_integer("max_field_size", 0, 100_000)? as usize,
            timeout: Duration::from_millis(
                args.integer("timeout_ms", 100, 300_000)?
                    .unwrap_or(DEFAULT_TIMEOUT_MS),
            ),
        })
    }
}

// ── connections ───────────────────────────────────────────────────────────────────────────────

fn engine(kind: DbKind) -> String {
    format!("{kind:?}").to_lowercase()
}

fn access(conn: &AgentConn) -> &'static str {
    match conn.agent.access {
        DbAgentAccess::Rw => "rw",
        _ => "ro",
    }
}

/// The connections this server shows: `rw` only on the write server.
fn eligible(write: bool, who: &Who, reach: &SqlReach) -> Vec<AgentConn> {
    reach
        .db
        .connections(who.project, &who.path)
        .into_iter()
        .filter(|c| !write || c.agent.access == DbAgentAccess::Rw)
        .collect()
}

/// Which connection a call means: the one named (by name, then id), else the default, else the
/// only one there is. On the write server an `ro` default is an error rather than a quiet fallback
/// to something else.
fn resolve(
    write: bool,
    who: &Who,
    reach: &SqlReach,
    named: Option<String>,
) -> Result<AgentConn, String> {
    let all = reach.db.connections(who.project, &who.path);
    let usable = |c: &AgentConn| !write || c.agent.access == DbAgentAccess::Rw;
    let names = |list: &[&AgentConn]| {
        list.iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(wanted) = named {
        let found = all
            .iter()
            .find(|c| c.name == wanted)
            .or_else(|| all.iter().find(|c| c.id.to_string() == wanted));
        return match found {
            Some(conn) if usable(conn) => Ok(conn.clone()),
            Some(conn) => Err(format!(
                "connection '{}' is read-only for agents; this server writes only to read-write \
                 connections. Use the kubiq-sql-read server to read it",
                conn.name
            )),
            None => {
                let available: Vec<&AgentConn> = all.iter().filter(|c| usable(c)).collect();
                Err(format!(
                    "no connection called '{wanted}'. Available: {}",
                    if available.is_empty() {
                        "none".to_string()
                    } else {
                        names(&available)
                    }
                ))
            }
        };
    }
    if let Some(default) = all.iter().find(|c| c.agent.default) {
        return if usable(default) {
            Ok(default.clone())
        } else {
            Err(format!(
                "the default connection '{}' is read-only for agents; name a read-write \
                 connection with 'connection'",
                default.name
            ))
        };
    }
    let available: Vec<&AgentConn> = all.iter().filter(|c| usable(c)).collect();
    match available.as_slice() {
        [only] => Ok((*only).clone()),
        [] => Err(
            "no database connection is open to agents here; the user enables one in the \
             connection's form"
                .to_string(),
        ),
        many => Err(format!(
            "there is no default connection and several are available; name one with \
             'connection': {}",
            names(many)
        )),
    }
}

/// A failure as the sentence an agent gets, with what to do about it where there is something.
fn failure_text(failure: &DbFailure) -> String {
    let hint = match failure.kind {
        DbFailureKind::NeedsPassword => Some(
            "ask the user to open this connection once in Kubiq's database panel and enter its \
             password, then retry",
        ),
        DbFailureKind::Timeout => Some("raise timeout_ms (at most 300000) or narrow the query"),
        DbFailureKind::ReadOnly => {
            Some("this is a read-only run; writes go through execute on the kubiq-sql-write server")
        }
        DbFailureKind::Connect | DbFailureKind::Disconnected => {
            Some("the connection could not be reached; tell the user rather than retrying at once")
        }
        _ => None,
    };
    match hint {
        Some(hint) => format!("{} ({hint})", failure.message),
        None => failure.message.clone(),
    }
}

// ── tools: structure ──────────────────────────────────────────────────────────────────────────

fn toon_of(value: &Value) -> Result<Value, String> {
    toon_format::encode(value, &toon_format::EncodeOptions::default())
        .map(Value::String)
        .map_err(|error| format!("the answer could not be encoded: {error}"))
}

fn list_connections(write: bool, who: &Who, reach: &SqlReach) -> Result<Value, String> {
    let rows: Vec<Value> = eligible(write, who, reach)
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "engine": engine(c.kind),
                "database": c.database,
                "access": access(c),
                "default": c.agent.default,
                "advanced": c.advanced,
                "description": c.agent.description,
            })
        })
        .collect();
    toon_of(&json!({"connections": rows}))
}

fn has_schemas(kind: DbKind) -> bool {
    matches!(kind, DbKind::Postgres | DbKind::MsSql)
}

fn list_objects(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    let database = args.optional("database")?;
    let schema = args.optional("schema")?;
    let document = conn.kind.is_document();
    let node = match (
        database.or_else(|| schema.as_ref().and(conn.database.clone())),
        schema,
    ) {
        (None, _) => DbNode::Databases,
        (Some(database), _) if document => DbNode::Collections { database },
        (Some(database), None) if has_schemas(conn.kind) => DbNode::Schemas { database },
        (Some(database), schema) => DbNode::Objects {
            database,
            schema: schema.filter(|_| has_schemas(conn.kind)),
        },
    };
    let listing = reach
        .db
        .tree(
            who.key,
            who.project,
            &who.path,
            conn.id,
            node,
            Duration::from_secs(60),
        )
        .map_err(|failure| failure_text(&failure))?;
    let value = match listing {
        DbListing::Names(names) => json!({"connection": conn.name, "names": names}),
        DbListing::Objects(objects) => {
            let rows: Vec<Value> = objects
                .iter()
                .map(|o| {
                    json!({
                        "kind": format!("{:?}", o.kind).to_lowercase(),
                        "schema": o.schema,
                        "name": o.name,
                        "args": o.args,
                        "approx_rows": o.approx_rows,
                        "comment": o.comment,
                    })
                })
                .collect();
            json!({"connection": conn.name, "objects": rows})
        }
        DbListing::Columns(_) | DbListing::Table { .. } => {
            return Err("unexpected listing".to_string());
        }
        listing @ (DbListing::Collections(_) | DbListing::Indexes(_)) => {
            docs::listing_value(&conn, listing)?
        }
    };
    toon_of(&value)
}

fn describe_table(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    let table = args.required_text("table")?.trim().to_string();
    let table = kubiq_db::TableRef {
        database: args.optional("database")?.or_else(|| conn.database.clone()),
        schema: args.optional("schema")?,
        name: table,
    };
    let listing = reach
        .db
        .tree(
            who.key,
            who.project,
            &who.path,
            conn.id,
            DbNode::Columns { table },
            Duration::from_secs(60),
        )
        .map_err(|failure| failure_text(&failure))?;
    let DbListing::Columns(columns) = listing else {
        return Err("unexpected listing".to_string());
    };
    let rows: Vec<Value> = columns
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "type": c.native_type,
                "nullable": c.nullable,
                "pk": c.is_pk,
                "default": c.default,
                "auto_increment": c.auto_increment,
                "computed": c.computed,
            })
        })
        .collect();
    toon_of(&json!({"connection": conn.name, "columns": rows}))
}

/// The structure as DBML — plain text, not TOON.
fn export_dbml(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    let tables = match args.0.get("tables") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| "'tables' must be a list of table names".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("'tables' must be a list of table names".to_string()),
    };
    let scope = kubiq_db::dbml::StructureScope {
        schema: args.optional("schema")?.filter(|_| has_schemas(conn.kind)),
        tables,
    };
    let timeout = Duration::from_millis(
        args.integer("timeout_ms", 100, 300_000)?
            .unwrap_or(DEFAULT_TIMEOUT_MS),
    );
    reach
        .db
        .dbml(
            who.key,
            who.project,
            &who.path,
            conn.id,
            args.optional("database")?,
            scope,
            timeout,
        )
        .map(Value::String)
        .map_err(|failure| failure_text(&failure))
}

// ── tools: running SQL ────────────────────────────────────────────────────────────────────────

/// A statement's outcome, as the encoder takes it.
fn statement_of(result: StmtResult) -> Statement {
    let outcome = match result.outcome {
        Ok(DbOutcome::Rows(set)) => Outcome::Rows {
            columns: set.columns,
            rows: set.rows,
            more_rows: set.truncated,
        },
        Ok(DbOutcome::Affected(n)) => Outcome::Affected(n),
        Ok(DbOutcome::Plan(plan)) => Outcome::Rows {
            columns: vec![kubiq_db::ColumnMeta::new(DbKind::Postgres, "plan", "text")],
            rows: vec![vec![kubiq_db::value::Value::Text(plan.raw)]],
            more_rows: false,
        },
        Err(failure) => Outcome::Failed(failure_text(&failure)),
    };
    Statement {
        sql: result.sql,
        elapsed_ms: result.elapsed_ms,
        outcome,
    }
}

/// The run as TOON. A failed statement makes the whole thing an in-band error — with everything
/// that did run in it, so a half-applied `execute` is never silent.
fn answer(
    conn: &AgentConn,
    read_only: bool,
    results: Vec<StmtResult>,
    limits: &Limits,
    who: &Who,
    reach: &SqlReach,
) -> Result<Value, String> {
    let statements: Vec<Statement> = results.into_iter().map(statement_of).collect();
    let failed = statements
        .iter()
        .any(|s| matches!(s.outcome, Outcome::Failed(_)));
    let header = Header {
        connection: conn.name.clone(),
        engine: engine(conn.kind),
        read_only,
    };
    let text = encode::encode_run(
        &header,
        &statements,
        limits.max_field_size,
        &reach.blobs,
        &who.blobs(conn.id),
    );
    if failed {
        Err(text)
    } else {
        Ok(Value::String(text))
    }
}

/// The shared editor a `panel` names, created or retargeted and holding `sql`. Its session is where
/// the user sees the results.
fn panel_session(
    who: &Who,
    reach: &SqlReach,
    panel: &str,
    conn: &AgentConn,
    database: Option<String>,
    sql: String,
) -> kubiq_proto::ids::DbSessionId {
    reach
        .db
        .open_editor(
            who.key,
            who.title,
            who.project,
            panel,
            conn.id,
            database,
            Some(sql),
        )
        .editor
        .session
}

fn query(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let sql = args.required_text("sql")?.to_string();
    let limits = Limits::read(args)?;
    let panel = args.optional("panel")?;
    if let Some(panel) = &panel
        && panel.chars().count() > MAX_NAME
    {
        return Err(format!("'panel' is at most {MAX_NAME} characters"));
    }
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    match conn.kind {
        DbKind::Cosmos => return docs::sql_query(who, args, &conn, reach),
        DbKind::MongoDb => {
            return Err(format!(
                "connection '{}' is MongoDB: use find or aggregate",
                conn.name
            ));
        }
        _ => {}
    }
    let database = args.optional("database")?;
    if who.space && conn.kind == DbKind::Sqlite {
        space::sqlite_stays(&sql)?;
    }
    let panel =
        panel.map(|name| panel_session(who, reach, &name, &conn, database.clone(), sql.clone()));
    let results = reach.db.run(
        who.key,
        who.project,
        &who.path,
        AgentRun {
            conn: conn.id,
            database,
            statements: vec![sql],
            read_only: true,
            timeout: limits.timeout,
            row_limit: limits.max_rows,
            panel,
        },
    );
    answer(&conn, true, results, &limits, who, reach)
}

/// `execute`'s `statements`: 1 to [`MAX_STATEMENTS`] non-empty strings.
fn statements_of(args: &Args) -> Result<Vec<String>, String> {
    let statements: Vec<String> = match args.0.get("statements") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) if !s.trim().is_empty() => Ok(s.clone()),
                _ => Err("'statements' must be non-empty strings".to_string()),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err("'statements' is required: a list of SQL statements".to_string()),
    };
    if statements.is_empty() || statements.len() > MAX_STATEMENTS {
        return Err(format!(
            "'statements' takes between 1 and {MAX_STATEMENTS} statements, not {}",
            statements.len()
        ));
    }
    Ok(statements)
}

fn execute(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let statements = statements_of(args)?;
    let limits = Limits::read(args)?;
    let panel = args.optional("panel")?;
    if let Some(panel) = &panel
        && panel.chars().count() > MAX_NAME
    {
        return Err(format!("'panel' is at most {MAX_NAME} characters"));
    }
    let caller = who.caller()?;
    let conn = resolve(true, who, reach, args.optional("connection")?)?;
    let database = args.optional("database")?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "execute",
            conn,
            database,
            preview: statements.clone(),
            write: Write::Statements {
                statements,
                max_rows: limits.max_rows,
                max_field_size: limits.max_field_size,
                timeout: limits.timeout,
                panel,
                editor: None,
            },
            decision: None,
        },
    )
}

/// File a write for the user's confirmation and tell the agent what happens next.
///
/// For a space there is no turn to end: the user answers now, and the call gives the result.
fn file(reach: &SqlReach, write: PendingWrite) -> Result<Value, String> {
    if let Some(user) = &reach.space {
        return space::confirmed(user, reach, &write);
    }
    let statements = write.preview.len();
    let ask_id = reach.writes.file(&reach.armed, write)?;
    toon_of(&json!({
        "status": "awaiting_confirmation",
        "confirmation": ask_id.to_string(),
        "statements": statements,
        "summary": "Nothing has run yet. Every database write needs the user's confirmation. End your turn now and say what you are waiting on: the user is asked to Apply or Reject this write when your turn ends, and the outcome (the result, or the rejection) arrives as your next message.",
    }))
}

// ── for an edition's server (`super::super::ext`, `D268`) ─────────────────────────────────────

/// The connection `named` (`None`: the agent's default) as the agent in `facts` may use it: `ro`
/// or `rw` access to read, `rw` to write (`write`).
pub fn resolve_conn(
    write: bool,
    facts: &AgentFacts,
    reach: &SqlReach,
    named: Option<String>,
) -> Result<AgentConn, String> {
    let who = Who::new(facts)?;
    let scoped = space::scoped(facts, &who, reach, "")?;
    resolve(write, &who, scoped.as_ref().unwrap_or(reach), named)
}

/// File `write` on `conn` for the user's confirmation, as a write tool of the SQL servers does
/// (`D262`). `conn` must come from [`resolve_conn`] with `write` on. `preview` is what the dialog
/// shows, except for a [`Write::File`]: its dialog shows the file's text. The outcome reaches
/// the agent as its next prompt. Answers the tool's TOON reply.
pub fn file_write(
    facts: &AgentFacts,
    reach: &SqlReach,
    tool: &'static str,
    conn: AgentConn,
    database: Option<String>,
    preview: Vec<String>,
    write: Write,
) -> Result<Value, String> {
    if conn.agent.access != DbAgentAccess::Rw || conn.read_only {
        return Err(format!(
            "connection '{}' is read-only for agents: nothing can be written",
            conn.name
        ));
    }
    let who = Who::new(facts)?;
    if who.space {
        space::same_database(&conn, database.as_deref())?;
    }
    let caller = who.caller()?;
    let scoped = space::scoped(facts, &who, reach, tool)?;
    let reach = scoped.as_ref().unwrap_or(reach);
    // A file write shows exactly the text it writes, whatever preview the tool gave.
    let preview = match &write {
        Write::File { text, .. } => vec![text.clone()],
        _ => preview,
    };
    file(
        reach,
        PendingWrite {
            caller,
            tool,
            conn,
            database,
            preview,
            write,
            decision: None,
        },
    )
}

// ── running a confirmed write ─────────────────────────────────────────────────────────────────

/// Run one write the user applied, and say how it went. Called on the coordinator's settling
/// thread ([`confirm::settle`]), never on the coordinator itself: it blocks on the database.
pub fn run_confirmed(reach: &SqlReach, write: &PendingWrite) -> String {
    match run_write(reach, write) {
        Ok(text) | Err(text) => text,
    }
}

/// [`run_confirmed`], with a failure as an error.
fn run_write(reach: &SqlReach, write: &PendingWrite) -> Result<String, String> {
    let who = Who::of(&write.caller);
    let conn = &write.conn;
    match &write.write {
        Write::Statements {
            statements,
            max_rows,
            max_field_size,
            timeout,
            panel,
            editor,
        } => {
            let limits = Limits {
                max_rows: *max_rows,
                max_field_size: *max_field_size,
                timeout: *timeout,
            };
            let panel = match (editor, panel) {
                (Some(session), _) => Some(*session),
                (None, Some(name)) => {
                    let text = statements
                        .iter()
                        .map(|s| format!("{s};"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    Some(panel_session(
                        &who,
                        reach,
                        name,
                        conn,
                        write.database.clone(),
                        text,
                    ))
                }
                (None, None) => None,
            };
            let results = reach.db.run(
                who.key,
                who.project,
                &who.path,
                AgentRun {
                    conn: conn.id,
                    database: write.database.clone(),
                    statements: statements.clone(),
                    read_only: false,
                    timeout: limits.timeout,
                    row_limit: limits.max_rows,
                    panel,
                },
            );
            match answer(conn, false, results, &limits, &who, reach) {
                Ok(Value::String(text)) => Ok(text),
                Ok(other) => Ok(other.to_string()),
                // One statement (a DO block, say) either ran or did not, so the
                // partial-apply note is true only for two or more.
                Err(text) if statements.len() == 1 => Err(format!("The statement failed.\n{text}")),
                Err(text) => Err(format!(
                    "A statement failed. What ran before it stays applied.\n{text}"
                )),
            }
        }
        Write::Changes { changes, timeout } => {
            match reach.db.apply_changes(
                who.key,
                who.project,
                &who.path,
                conn.id,
                write.database.clone(),
                changes.clone(),
                *timeout,
            ) {
                Ok(n) => Ok(format!("Done: {n} statements ran.")),
                Err(failure) => Err(confirm::failed_batch(
                    &failure,
                    changes.is_transactional(),
                    "change",
                    &failure_text(&failure.failure),
                )),
            }
        }
        Write::Rows {
            table,
            edits,
            timeout,
        } => match reach.db.apply_edits(
            who.key,
            who.project,
            &who.path,
            conn.id,
            table.clone(),
            edits.clone(),
            *timeout,
        ) {
            Ok(n) => Ok(format!(
                "Done: {} edits ran, {n} rows changed.",
                edits.len()
            )),
            Err(failure) => Err(confirm::failed_batch(
                &failure,
                true,
                "edit",
                &failure_text(&failure.failure),
            )),
        },
        Write::Docs {
            coll,
            edits,
            timeout,
        } => docs::run_confirmed(&who, conn, coll, edits, *timeout, reach),
        Write::Signal {
            pid,
            terminate,
            backend_start,
            timeout,
            ..
        } => match reach.db.signal_backend(
            who.key,
            who.project,
            &who.path,
            conn.id,
            *pid,
            *terminate,
            backend_start.clone(),
            *timeout,
        ) {
            Ok(true) => Ok(format!("Done: the server signalled pid {pid}.")),
            Ok(false) => Err(format!(
                "No signal sent: pid {pid} is not a session of this server now."
            )),
            Err(failure) => Err(format!("The signal failed: {}", failure_text(&failure))),
        },
        Write::Explain {
            sql,
            buffers,
            read_only,
            timeout,
            ..
        } => {
            // the user confirmed it: inside an open transaction it may run under a savepoint
            let opts = kubiq_db::ExplainOptions {
                analyze: true,
                buffers: *buffers,
                confirmed: true,
                ..Default::default()
            };
            let plan = reach.db.explain(
                who.key,
                who.project,
                &who.path,
                conn.id,
                write.database.clone(),
                sql.clone(),
                opts,
                None,
                *read_only,
                *timeout,
            );
            let answer = plan.map_err(|f| failure_text(&f)).and_then(|p| {
                let a = kubiq_db::pg::plan::analyze(&p.raw)?;
                let id =
                    plan_tools::keep(reach, &who, Some(conn), write.database.clone(), sql, p.raw)?;
                plan_tools::digest_answer(&a, id, Some(&conn.name))
            });
            match answer {
                Ok(Value::String(text)) => Ok(format!(
                    "Done: the statement ran and was rolled back.\n{text}"
                )),
                Ok(other) => Ok(other.to_string()),
                Err(text) => Err(format!("The explain failed: {text}")),
            }
        }
        Write::Maintenance {
            target,
            action,
            timeout,
        } => Ok(maintenance_report(&reach.db.maintenance(
            who.project,
            &who.path,
            conn.id,
            write.database.clone(),
            target.clone(),
            action.clone(),
            *timeout,
        ))),
        // The bytes are hashed as they are sent: a file that changed after the confirm fails the
        // `COPY` at its end, and nothing it sent goes in.
        Write::Import {
            spec,
            path,
            digest,
            timeout,
            ..
        } => Ok(copy::import_report(&reach.db.copy(
            who.project,
            &who.path,
            conn.id,
            write.database.clone(),
            spec.clone(),
            path.clone(),
            Some(digest.clone()),
            *timeout,
        ))),
        Write::Utility {
            task,
            file,
            digest,
            timeout,
        } => Ok(utility::run(
            reach,
            &who,
            conn.id,
            write.database.clone(),
            task,
            file,
            digest.as_deref(),
            *timeout,
        )),
        Write::File { file, text } => match crate::files::path::resolve_for_create(&who.path, file)
            .map_err(|e| e.to_string())
            .and_then(|path| std::fs::write(path, text).map_err(|e| e.to_string()))
        {
            Ok(()) => Ok(format!("Wrote '{file}' ({} bytes).", text.len())),
            Err(error) => Err(format!("'{file}' was not written: {error}")),
        },
    }
}

// ── tools: maintenance ────────────────────────────────────────────────────────────────────────

/// `action`, `target`, `schema`, `name` and `options`, read into what the host runs.
fn maintenance_of(
    args: &Args,
    database: Option<&str>,
) -> Result<(MaintenanceTarget, MaintenanceAction), String> {
    let options = args.0.get("options").cloned().unwrap_or_else(|| json!({}));
    if !options.is_object() {
        return Err("'options' is an object of the action's options".to_string());
    }
    let read = |what: &str| format!("'options' could not be read for {what}");
    let action = match args.required_text("action")? {
        "vacuum" => MaintenanceAction::Vacuum(
            serde_json::from_value(options).map_err(|e| format!("{}: {e}", read("vacuum")))?,
        ),
        "analyze" => MaintenanceAction::Analyze(
            serde_json::from_value(options).map_err(|e| format!("{}: {e}", read("analyze")))?,
        ),
        "reindex" => MaintenanceAction::Reindex(
            serde_json::from_value(options).map_err(|e| format!("{}: {e}", read("reindex")))?,
        ),
        "cluster" => MaintenanceAction::Cluster(
            serde_json::from_value(options).map_err(|e| format!("{}: {e}", read("cluster")))?,
        ),
        other => {
            return Err(format!(
                "'action' is vacuum, analyze, reindex or cluster, not '{other}'"
            ));
        }
    };
    let schema = || -> Result<String, String> {
        Ok(args
            .optional("schema")?
            .unwrap_or_else(|| "public".to_string()))
    };
    let name = || -> Result<String, String> { Ok(args.required_text("name")?.trim().to_string()) };
    let target = match args.required_text("target")? {
        "database" => MaintenanceTarget::Database {
            name: database
                .map(str::to_string)
                .ok_or("a database target needs 'database', the database it runs in")?,
        },
        "schema" => MaintenanceTarget::Schema { name: schema()? },
        "table" => MaintenanceTarget::Table {
            schema: schema()?,
            name: name()?,
        },
        "index" => MaintenanceTarget::Index {
            schema: schema()?,
            name: name()?,
        },
        other => {
            return Err(format!(
                "'target' is database, schema, table or index, not '{other}'"
            ));
        }
    };
    Ok((target, action))
}

/// `run_maintenance`: filed for the user's confirm, like every write. The dialog shows the
/// statement as the newest server would take it; the run renders it again for the server's own
/// version, and an option the server lacks fails there, naming the version it needs.
fn run_maintenance(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let timeout = Duration::from_millis(
        args.integer("timeout_ms", 1_000, 3_600_000)?
            .unwrap_or(15 * 60 * 1_000),
    );
    let caller = who.caller()?;
    let conn = advanced(
        true,
        who,
        args,
        reach,
        "run_maintenance",
        AdminFeature::Maintenance,
    )?;
    // Resolved now, so the confirm names the database the job runs in, and the run selects it.
    let database = args.optional("database")?.or_else(|| conn.database.clone());
    let (target, action) = maintenance_of(args, database.as_deref())?;
    let statement = action
        .render(&target, kubiq_db::pg::version::PgVersion::major(99))
        .map_err(|e| format!("invalid maintenance: {e}"))?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "run_maintenance",
            conn,
            database,
            preview: vec![statement],
            write: Write::Maintenance {
                target,
                action,
                timeout,
            },
            decision: None,
        },
    )
}

/// The outcome of a confirmed `run_maintenance`: the statement, how it ended, the notices.
fn maintenance_report(report: &crate::db::maintenance::MaintenanceReport) -> String {
    let mut text = match &report.result {
        Ok(()) => format!("Done in {:.1} s.", report.elapsed_ms as f64 / 1_000.0),
        Err(failure) => format!("The maintenance failed: {}", failure_text(failure)),
    };
    if let Some(statement) = &report.statement {
        text.push_str(&format!("\nStatement: {statement}"));
    }
    if !report.lines.is_empty() {
        text.push_str("\nServer notices:");
        for line in report.notice_lines() {
            text.push('\n');
            text.push_str(&line);
        }
    }
    text
}

// ── tools: the advanced mode ──────────────────────────────────────────────────────────────────

/// The connection a call of `tool` means, which must have the advanced mode on, of an engine
/// that serves `feature`. A refusal names the tool, the connection and the engines it serves.
fn advanced(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
    tool: &str,
    feature: AdminFeature,
) -> Result<AgentConn, String> {
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    if !conn.advanced || !kubiq_proto::db::engine_has_advanced(conn.kind) {
        return Err(format!(
            "connection '{}' does not have the advanced mode on; the user turns it on in the \
             connection's form (PostgreSQL and SQL Server connections that are not read-only only)",
            conn.name
        ));
    }
    refuse_engine(tool, feature, &conn)?;
    Ok(conn)
}

/// The refusal of `tool` on a connection whose engine does not serve `feature`.
fn refuse_engine(tool: &str, feature: AdminFeature, conn: &AgentConn) -> Result<(), String> {
    if feature.served_by(conn.kind) {
        return Ok(());
    }
    let served: Vec<&str> = [
        (DbKind::Postgres, "PostgreSQL"),
        (DbKind::MsSql, "SQL Server"),
    ]
    .into_iter()
    .filter(|(kind, _)| feature.served_by(*kind))
    .map(|(_, name)| name)
    .collect();
    Err(format!(
        "{tool} serves {} connections only; connection '{}' is {}",
        served.join(" and "),
        conn.name,
        engine(conn.kind)
    ))
}

fn timeout_of(args: &Args) -> Result<Duration, String> {
    Ok(Duration::from_millis(
        args.integer("timeout_ms", 100, 300_000)?
            .unwrap_or(DEFAULT_TIMEOUT_MS),
    ))
}

fn table_properties(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
) -> Result<Value, String> {
    let conn = advanced(
        write,
        who,
        args,
        reach,
        "table_properties",
        AdminFeature::TableProps,
    )?;
    let default_schema = match conn.kind {
        DbKind::MsSql => "dbo",
        DbKind::Databricks => "default",
        DbKind::Postgres | DbKind::MySql | DbKind::Sqlite | DbKind::MongoDb | DbKind::Cosmos => {
            "public"
        }
    };
    let table = kubiq_db::TableRef {
        database: args.optional("database")?,
        schema: Some(
            args.optional("schema")?
                .unwrap_or_else(|| default_schema.to_string()),
        ),
        name: args.required_text("table")?.trim().to_string(),
    };
    let props = reach
        .db
        .table_props(
            who.key,
            who.project,
            &who.path,
            conn.id,
            table,
            timeout_of(args)?,
        )
        .map_err(|failure| failure_text(&failure))?;
    // The engine's own shape, untagged: an agent reads the properties of the engine it asked.
    let encoded = match &*props {
        TableProps::Pg(props) => serde_json::to_value(props),
        TableProps::Ms(props) => serde_json::to_value(props),
    };
    let mut value = encoded.map_err(|error| format!("the answer could not be encoded: {error}"))?;
    if let Value::Object(map) = &mut value {
        map.insert("connection".into(), json!(conn.name));
    }
    toon_of(&value)
}

/// The object `kind`, `name`, `schema`, `database` and `args` name.
fn object_ref(args: &Args) -> Result<kubiq_proto::db::PgObjectRef, String> {
    use kubiq_proto::db::PgObjectRef;
    let name = args.required_text("name")?.trim().to_string();
    let database = args.optional("database")?;
    let schema = || -> Result<String, String> {
        Ok(args
            .optional("schema")?
            .unwrap_or_else(|| "public".to_string()))
    };
    Ok(match args.required_text("kind")?.trim() {
        "database" => PgObjectRef::Database { name },
        "schema" => PgObjectRef::Schema { database, name },
        "view" => PgObjectRef::View {
            database,
            schema: schema()?,
            name,
        },
        "sequence" => PgObjectRef::Sequence {
            database,
            schema: schema()?,
            name,
        },
        "function" => PgObjectRef::Function {
            database,
            schema: schema()?,
            name,
            args: args.optional("args")?,
        },
        other => {
            return Err(format!(
                "kind '{other}' is not database, schema, view, sequence or function"
            ));
        }
    })
}

/// `object_properties`, or with `ddl_only` `object_ddl`.
fn object_properties(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
    ddl_only: bool,
) -> Result<Value, String> {
    let tool = if ddl_only {
        "object_ddl"
    } else {
        "object_properties"
    };
    let conn = advanced(write, who, args, reach, tool, AdminFeature::ObjectProps)?;
    let object = object_ref(args)?;
    let props = reach
        .db
        .object_props(
            who.key,
            who.project,
            &who.path,
            conn.id,
            object,
            timeout_of(args)?,
        )
        .map_err(|failure| failure_text(&failure))?;
    if ddl_only {
        return toon_of(&json!({"connection": conn.name, "ddl": props.ddl}));
    }
    let mut value = serde_json::to_value(&*props)
        .map_err(|error| format!("the answer could not be encoded: {error}"))?;
    if let Value::Object(map) = &mut value {
        map.insert("connection".into(), json!(conn.name));
    }
    toon_of(&value)
}

fn list_roles(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let conn = advanced(
        write,
        who,
        args,
        reach,
        "list_roles",
        AdminFeature::Principals,
    )?;
    let principals = reach
        .db
        .roles(
            who.key,
            who.project,
            &who.path,
            conn.id,
            args.optional("database")?,
            timeout_of(args)?,
        )
        .map_err(|failure| failure_text(&failure))?;
    match principals {
        Principals::Pg(roles) => toon_of(&json!({"connection": conn.name, "roles": roles})),
        // The engine's own shape: logins and server roles, one database's users and roles.
        Principals::Ms(principals) => {
            let mut value = serde_json::to_value(principals)
                .map_err(|error| format!("the answer could not be encoded: {error}"))?;
            if let Value::Object(map) = &mut value {
                map.insert("connection".into(), json!(conn.name));
            }
            toon_of(&value)
        }
    }
}

fn list_activity(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let database = args.optional("database")?;
    let timeout = timeout_of(args)?;
    let conn = advanced(
        write,
        who,
        args,
        reach,
        "list_activity",
        AdminFeature::Activity,
    )?;
    let activity = reach
        .db
        .activity(who.key, who.project, &who.path, conn.id, database, timeout)
        .map_err(|failure| failure_text(&failure))?;
    toon_of(&json!({"connection": conn.name, "activity": activity}))
}

// ── tools: the plan analyzer ──────────────────────────────────────────────────────────────────

/// How many of the slowest nodes the plan tools name.
const PLAN_TOP: usize = 5;

/// `explain`: a PostgreSQL connection, one statement, `analyze` and `buffers`. Without `analyze`
/// it runs at once, under `BEGIN READ ONLY`, and answers the digest with a plan id. With
/// `analyze` it runs nothing: it arms the confirm against the calling conversation and answers a
/// request id at once. The plan, or the refusal, is the agent's next prompt (`D262`). A statement
/// that writes or may write needs `rw` access as well, on either server.
fn explain(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    use kubiq_db::pg::plan::classify;
    let sql = args.required_text("sql")?.trim().to_string();
    let analyze = args.flag("analyze", false)?;
    let buffers = args.flag("buffers", true)?;
    let timeout = timeout_of(args)?;
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    if conn.kind != DbKind::Postgres {
        return Err(format!(
            "connection '{}' is not PostgreSQL; explain analyzes PostgreSQL plans only",
            conn.name
        ));
    }
    let database = args.optional("database")?;
    if kubiq_db::sql::analyze(&sql, kubiq_db::sql::Dialect::Postgres)
        .statements
        .len()
        > 1
    {
        return Err("'sql' takes one statement".into());
    }
    let check = classify(&sql, kubiq_db::sql::Dialect::Postgres);
    if analyze {
        if check.needs_confirm() && conn.agent.access != DbAgentAccess::Rw {
            return Err(format!(
                "explain with analyze executes the statement, and this one is classed \"{}\" ({}). \
                 That needs read-write agent access to '{}' as well as the user's confirm. \
                 Explain without analyze, or ask the user for read-write access",
                check.class.label(),
                check.reasons.join(" "),
                conn.name
            ));
        }
        // The consent card of the read server says that it only reads.
        if who.space && !write && check.needs_confirm() {
            return Err(format!(
                "this statement is classed \"{}\", and `analyze` runs it. Use `explain` of `kubiq-sql-write`",
                check.class.label()
            ));
        }
        let caller = who.caller()?;
        let preview = vec![format!(
            "EXPLAIN (ANALYZE{}) {sql}",
            if buffers { ", BUFFERS" } else { "" }
        )];
        let pending = PendingWrite {
            caller,
            tool: "explain",
            conn,
            database,
            preview,
            write: Write::Explain {
                sql,
                buffers,
                class: check.class.label(),
                read_only: !check.needs_confirm(),
                timeout,
            },
            decision: None,
        };
        if let Some(user) = &reach.space {
            return space::confirmed(user, reach, &pending);
        }
        let request = reach.writes.file(&reach.armed, pending)?;
        return toon_of(&json!({
            "status": "awaiting_confirmation",
            "request": request.to_string(),
            "class": check.class.label(),
            "summary": "Nothing has run yet. Explain with analyze executes the statement, so the user confirms it first. End your turn now and say what you are waiting on: the user is asked to run it when your turn ends, and the plan (with its plan id), or the refusal, arrives as your next message.",
        }));
    }
    // read-only (the `true` below): an open transaction refuses it, never a savepoint
    let opts = kubiq_db::ExplainOptions {
        buffers,
        ..Default::default()
    };
    let plan = reach
        .db
        .explain(
            who.key,
            who.project,
            &who.path,
            conn.id,
            database.clone(),
            sql.clone(),
            opts,
            None,
            true,
            timeout,
        )
        .map_err(|failure| failure_text(&failure))?;
    let a = kubiq_db::pg::plan::analyze(&plan.raw)?;
    let id = plan_tools::keep(reach, who, Some(&conn), database, &sql, plan.raw)?;
    plan_tools::digest_answer(&a, id, Some(&conn.name))
}

/// `pid`: a server backend, a positive 32-bit integer.
fn pid_of(args: &Args) -> Result<i32, String> {
    let pid = args.required_integer("pid", 1, i32::MAX as u64)?;
    i32::try_from(pid).map_err(|_| "'pid' is out of range".to_string())
}

/// The target of a signal as the confirm dialog names it.
fn signal_target(s: &kubiq_db::pg::activity::PgSession) -> String {
    const SHOWN: usize = 200;
    let or_unknown = |v: Option<&str>| match v {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => "?".to_string(),
    };
    let line = s.query.split_whitespace().collect::<Vec<_>>().join(" ");
    let query = if line.chars().count() > SHOWN || s.query_truncated {
        format!("{}\u{2026}", line.chars().take(SHOWN).collect::<String>())
    } else {
        line
    };
    format!(
        "user {}, application {}, database {}, {}, query: {}",
        or_unknown(s.user.as_deref()),
        or_unknown(Some(&s.application)),
        or_unknown(s.database.as_deref()),
        or_unknown(s.state.as_deref()),
        if query.is_empty() {
            "?".to_string()
        } else {
            query
        }
    )
}

/// `cancel_backend` (`terminate` false) and `terminate_backend`: filed for the user's confirm,
/// like every write. The target is read now: the dialog names it, and the signal runs only while
/// the pid still names the same session.
fn signal_backend(
    who: &Who,
    args: &Args,
    reach: &SqlReach,
    terminate: bool,
) -> Result<Value, String> {
    let pid = pid_of(args)?;
    let timeout = timeout_of(args)?;
    let caller = who.caller()?;
    let tool = if terminate {
        "terminate_backend"
    } else {
        "cancel_backend"
    };
    let conn = advanced(true, who, args, reach, tool, AdminFeature::Activity)?;
    let ms = conn.kind == DbKind::MsSql;
    if ms && !terminate {
        return Err(
            "SQL Server cannot cancel the query of another session; terminate_backend runs KILL"
                .to_string(),
        );
    }
    let activity = reach
        .db
        .activity(who.key, who.project, &who.path, conn.id, None, timeout)
        .map_err(|failure| failure_text(&failure))?;
    let target = activity
        .sessions
        .iter()
        .find(|s| s.pid == pid)
        .ok_or_else(|| {
            format!("pid {pid} is not a client session of this server now; read list_activity")
        })?;
    if target.own {
        return Err(format!(
            "pid {pid} is the session Kubiq reads the activity on; it cannot be signalled"
        ));
    }
    let (backend_start, about) = (target.backend_start.clone(), signal_target(target));
    file(
        reach,
        PendingWrite {
            caller,
            tool: if terminate {
                "terminate_backend"
            } else {
                "cancel_backend"
            },
            conn,
            database: None,
            preview: vec![if ms {
                format!("KILL {pid}")
            } else {
                kubiq_db::pg::activity::signal_sql(pid, terminate)
            }],
            write: Write::Signal {
                pid,
                terminate,
                backend_start,
                about,
                timeout,
            },
            decision: None,
        },
    )
}

fn list_tablespaces(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
) -> Result<Value, String> {
    let conn = advanced(
        write,
        who,
        args,
        reach,
        "list_tablespaces",
        AdminFeature::Tablespaces,
    )?;
    let list = reach
        .db
        .tablespaces(who.key, who.project, &who.path, conn.id, timeout_of(args)?)
        .map_err(|failure| failure_text(&failure))?;
    toon_of(&json!({"connection": conn.name, "tablespaces": list.tablespaces}))
}

/// `filter`: a case-insensitive part of the setting's name. Without it, every setting.
fn list_settings(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let conn = advanced(
        write,
        who,
        args,
        reach,
        "list_settings",
        AdminFeature::Settings,
    )?;
    let needle = args
        .optional("filter")?
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let settings: Vec<_> = reach
        .db
        .settings(who.key, who.project, &who.path, conn.id, timeout_of(args)?)
        .map_err(|failure| failure_text(&failure))?
        .into_iter()
        .filter(|s| s.name.to_lowercase().contains(&needle))
        .collect();
    toon_of(&json!({"connection": conn.name, "settings": settings}))
}

/// Each item of `changes`, read as `T`. An error names the change.
fn change_list<T: serde::de::DeserializeOwned>(items: &[Value]) -> Result<Vec<T>, String> {
    items
        .iter()
        .enumerate()
        .map(|(at, item)| {
            serde_json::from_value::<T>(item.clone())
                .map_err(|error| format!("change {} could not be read: {error}", at + 1))
        })
        .collect()
}

/// `changes`: a JSON list of the engine's own change (`PgChange` for PostgreSQL, `MsChange` for
/// SQL Server), 1 to [`MAX_CHANGES`], each one rendering cleanly, as one batch. An engine with no
/// advanced mode is an error.
fn changes_of(args: &Args, kind: DbKind) -> Result<AdminBatch, String> {
    let items = match args.0.get("changes") {
        Some(Value::Array(items)) => items,
        _ => return Err("'changes' is required: a list of changes".to_string()),
    };
    if items.is_empty() || items.len() > MAX_CHANGES {
        return Err(format!(
            "'changes' takes between 1 and {MAX_CHANGES} changes, not {}",
            items.len()
        ));
    }
    let changes = match kind {
        DbKind::Postgres => AdminBatch::Pg(change_list::<PgChange>(items)?),
        DbKind::MsSql => AdminBatch::Ms(change_list::<MsChange>(items)?),
        DbKind::MySql | DbKind::Sqlite | DbKind::Databricks | DbKind::MongoDb | DbKind::Cosmos => {
            return Err("this engine has no advanced mode".to_string());
        }
    };
    // the preview checks what the run would: a password's verifier is computed only to run it
    changes
        .render(Render::Preview)
        .map_err(|error| format!("invalid change: {error}"))?;
    Ok(changes)
}

/// `engine`: the change JSON `preview_changes` reads. Required: the two engines share change
/// names (`DropRole`, `Grant`), so a guess would render one engine's JSON as the other's SQL.
fn engine_of(args: &Args) -> Result<DbKind, String> {
    match args.text("engine")? {
        None => Err("'engine' is required: postgresql or sqlserver".to_string()),
        Some("postgresql") => Ok(DbKind::Postgres),
        Some("sqlserver") => Ok(DbKind::MsSql),
        Some(other) => Err(format!(
            "'engine' is postgresql or sqlserver, not '{other}'"
        )),
    }
}

fn preview_changes(args: &Args) -> Result<Value, String> {
    let changes = changes_of(args, engine_of(args)?)?;
    let statements = changes
        .render(Render::Preview)
        .map_err(|error| format!("invalid change: {error}"))?;
    toon_of(&json!({
        "statements": statements,
        "transactional": changes.is_transactional(),
    }))
}

fn apply_changes(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let timeout = timeout_of(args)?;
    let caller = who.caller()?;
    let conn = advanced(true, who, args, reach, "apply_changes", AdminFeature::Apply)?;
    // The change JSON is the connection's engine's: another engine's SQL is never put before the
    // user for this connection.
    let changes = changes_of(args, conn.kind)?;
    let preview = changes
        .render(Render::Preview)
        .map_err(|error| format!("invalid change: {error}"))?;
    let database = args.optional("database")?;
    // The dialog names this one ([`PendingWrite::database_label`]), so a batch that has none is
    // refused now.
    let target = changes
        .runs_in(database.as_deref(), conn.database.as_deref())
        .map_err(|error| format!("invalid change: {error}"))?;
    if who.space {
        for name in target.as_deref().into_iter().chain(changes.databases()) {
            space::same_database(&conn, Some(name))?;
        }
    }
    file(
        reach,
        PendingWrite {
            caller,
            tool: "apply_changes",
            conn,
            database,
            preview,
            write: Write::Changes { changes, timeout },
            decision: None,
        },
    )
}

// ── tools: row edits ──────────────────────────────────────────────────────────────────────────

/// A JSON cell as the text [`kubiq_db::value::parse_input`] reads: `null` is NULL, a string is
/// itself, anything else its JSON text.
fn cell_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// `{"column": value, …}` against the table's columns, validated per column type.
fn cells(
    what: &str,
    at: usize,
    value: Option<&Value>,
    columns: &[kubiq_db::ColumnMeta],
) -> Result<Vec<(kubiq_db::ColumnMeta, kubiq_db::value::Value)>, String> {
    let Some(Value::Object(map)) = value else {
        return Err(format!(
            "edit {at}: '{what}' must be an object of column names to values"
        ));
    };
    map.iter()
        .map(|(name, cell)| {
            let column = columns
                .iter()
                .find(|c| &c.name == name)
                .ok_or_else(|| format!("edit {at}: the table has no column '{name}'"))?;
            let value = kubiq_db::value::parse_input(cell_text(cell).as_deref(), column)
                .map_err(|error| format!("edit {at}: {error}"))?;
            Ok((column.clone(), value))
        })
        .collect()
}

/// `edits` as [`RowEdit`]s against the table's columns: `{"op": "insert", "values": {…}}`,
/// `{"op": "update", "key": {…}, "set": {…}}` or `{"op": "delete", "key": {…}}`.
fn row_edits_of(args: &Args, columns: &[kubiq_db::ColumnMeta]) -> Result<Vec<RowEdit>, String> {
    let items = match args.0.get("edits") {
        Some(Value::Array(items)) => items,
        _ => return Err("'edits' is required: a list of row edits".to_string()),
    };
    if items.is_empty() || items.len() > MAX_ROW_EDITS {
        return Err(format!(
            "'edits' takes between 1 and {MAX_ROW_EDITS} edits, not {}",
            items.len()
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(ix, item)| {
            let at = ix + 1;
            let edit = match item.get("op").and_then(Value::as_str) {
                Some("insert") => RowEdit::Insert {
                    values: cells("values", at, item.get("values"), columns)?,
                },
                Some("update") => RowEdit::Update {
                    key: cells("key", at, item.get("key"), columns)?,
                    changes: cells("set", at, item.get("set"), columns)?,
                },
                Some("delete") => RowEdit::Delete {
                    key: cells("key", at, item.get("key"), columns)?,
                },
                _ => {
                    return Err(format!("edit {at}: 'op' must be insert, update or delete"));
                }
            };
            match &edit {
                RowEdit::Update { key, .. } | RowEdit::Delete { key } if key.is_empty() => {
                    Err(format!("edit {at}: 'key' names no column"))
                }
                RowEdit::Update { key, .. } | RowEdit::Delete { key }
                    if !columns
                        .iter()
                        .filter(|c| c.is_pk)
                        .all(|pk| key.iter().any(|(c, _)| c.name == pk.name)) =>
                {
                    Err(format!(
                        "edit {at}: 'key' must include the primary key column(s): {}",
                        columns
                            .iter()
                            .filter(|c| c.is_pk)
                            .map(|c| c.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }
                _ => Ok(edit),
            }
        })
        .collect()
}

fn edit_rows(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let caller = who.caller()?;
    let conn = resolve(true, who, reach, args.optional("connection")?)?;
    let database = args.optional("database")?;
    let table = kubiq_db::TableRef {
        database: database.clone().or_else(|| conn.database.clone()),
        schema: args.optional("schema")?.filter(|_| has_schemas(conn.kind)),
        name: args.required_text("table")?.trim().to_string(),
    };
    let timeout = timeout_of(args)?;
    let listing = reach
        .db
        .tree(
            who.key,
            who.project,
            &who.path,
            conn.id,
            DbNode::Columns {
                table: table.clone(),
            },
            Duration::from_secs(60),
        )
        .map_err(|failure| failure_text(&failure))?;
    let DbListing::Columns(columns) = listing else {
        return Err("unexpected listing".to_string());
    };
    if columns.is_empty() {
        return Err(format!("no table '{}' with columns was found", table.name));
    }
    let edits = row_edits_of(args, &columns)?;
    let preview = kubiq_db::edit::render_batch(conn.kind, &table, &edits)
        .map_err(|error| format!("invalid edit: {error}"))?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "edit_rows",
            conn,
            database,
            preview,
            write: Write::Rows {
                table,
                edits,
                timeout,
            },
            decision: None,
        },
    )
}

fn get_blob(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let id = args.required_text("id")?.trim();
    let offset = args.integer("offset", 0, u64::MAX / 2)?.unwrap_or(0) as usize;
    let length = args
        .integer("length", 1, MAX_BLOB_LENGTH as u64)?
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_BLOB_LENGTH);
    let owners = match who.space {
        true => (eligible(false, who, reach).iter())
            .map(|conn| who.blobs(conn.id))
            .collect(),
        false => vec![who.key.to_string()],
    };
    let mut slices = (owners.iter()).filter_map(|who| reach.blobs.slice(who, id, offset, length));
    let slice = slices.next().ok_or_else(|| {
        format!(
            "no blob '{id}': it expired or never existed. Blobs are kept a few minutes after you \
             last read them; run the query again to get a fresh id"
        )
    })?;
    Ok(json!({
        "id": id,
        "encoding": if slice.binary { "base64" } else { "text" },
        "total": slice.total,
        "offset": slice.offset,
        "returned": slice.returned,
        "more": slice.offset + slice.returned < slice.total,
        "data": slice.data,
    }))
}

// ── tools: the shared editors ─────────────────────────────────────────────────────────────────

fn editor_value(conn_name: &str, report: &EditorReport) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("name".into(), json!(report.editor.name));
    out.insert("connection".into(), json!(conn_name));
    out.insert("database".into(), json!(report.editor.database));
    out.insert("rev".into(), json!(report.editor.rev));
    out.insert("created".into(), json!(report.created));
    out.insert(
        "changed_by_others".into(),
        json!(report.changed_since_last_write),
    );
    out.insert(
        "last_edited_by".into(),
        match &report.last_edited_by {
            None => Value::Null,
            Some(EditedBy::User) => json!("user"),
            Some(EditedBy::Agent(_)) => json!("agent"),
        },
    );
    out.insert("text".into(), json!(report.editor.text));
    out
}

fn conn_name(who: &Who, reach: &SqlReach, id: DbConnId) -> String {
    reach
        .db
        .connections(who.project, &who.path)
        .into_iter()
        .find(|c| c.id == id)
        .map(|c| c.name)
        .unwrap_or_else(|| "(no longer open to agents)".to_string())
}

fn open_editor(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let name = args.name("name")?;
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    let text = args.text("text")?.map(str::to_string);
    let report = reach.db.open_editor(
        who.key,
        who.title,
        who.project,
        &name,
        conn.id,
        args.optional("database")?,
        text,
    );
    toon_of(&Value::Object(editor_value(&conn.name, &report)))
}

fn read_editor(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let name = args.name("name")?;
    let report = reach
        .db
        .read_editor(who.key, who.project, &name)
        .ok_or_else(|| no_editor(&name))?;
    let conn = conn_name(who, reach, report.editor.conn);
    toon_of(&Value::Object(editor_value(&conn, &report)))
}

fn no_editor(name: &str) -> String {
    format!("you have no editor called '{name}'; open_editor creates it")
}

fn edit_editor(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let name = args.name("name")?;
    let text = args
        .text("text")?
        .ok_or_else(|| "'text' is required".to_string())?
        .to_string();
    let mode = match args.required_text("mode")? {
        "force" => EditMode::Force,
        "overwrite_return_previous" => EditMode::OverwriteReturnPrevious,
        "keep_if_user_changed" => EditMode::KeepIfUserChanged,
        other => {
            return Err(format!(
                "unknown mode '{other}': use force, overwrite_return_previous or keep_if_user_changed"
            ));
        }
    };
    let report = reach
        .db
        .edit_editor(who.key, who.title, who.project, &name, text, mode)
        .map_err(|_| no_editor(&name))?;
    let mut out = Map::new();
    out.insert("rev".into(), json!(report.editor.rev));
    match mode {
        EditMode::Force => {
            out.insert(
                "changed_by_others".into(),
                json!(report.changed_since_last_write),
            );
        }
        EditMode::OverwriteReturnPrevious => {
            if let Some(previous) = report.previous_text {
                out.insert("changed_by_others".into(), json!(true));
                out.insert("previous_text".into(), json!(previous));
            }
        }
        EditMode::KeepIfUserChanged => {
            out.insert("kept".into(), json!(report.kept));
            if report.kept {
                out.insert("current_text".into(), json!(report.editor.text));
            }
        }
    }
    toon_of(&Value::Object(out))
}

fn run_editor(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let name = args.name("name")?;
    let limits = Limits::read(args)?;
    let report = reach
        .db
        .read_editor(who.key, who.project, &name)
        .ok_or_else(|| no_editor(&name))?;
    let conn = reach
        .db
        .connections(who.project, &who.path)
        .into_iter()
        .find(|c| c.id == report.editor.conn)
        .ok_or_else(|| "that editor's connection is no longer open to agents".to_string())?;
    let statements = split(&report.editor.text, conn.kind);
    if statements.len() > MAX_STATEMENTS {
        return Err(format!(
            "an editor run takes at most {MAX_STATEMENTS} statements"
        ));
    }
    let may_write = write && conn.agent.access == DbAgentAccess::Rw;
    // A writing run waits for the user (`D262`). One whose every statement passes the read-only
    // gate changes nothing, so it runs at once, under the guard, as on the read server.
    let reads_only = statements
        .iter()
        .all(|s| kubiq_db::sql::check_read_only(s, conn.kind.into()).is_allowed());
    if may_write && !reads_only {
        if statements.is_empty() {
            return Err(format!("the editor '{name}' holds no statement"));
        }
        // The statements as they stand now: a later edit of the editor does not change what the
        // user is asked to apply.
        return file(
            reach,
            PendingWrite {
                caller: who.caller()?,
                tool: "run_editor",
                database: report.editor.database.clone(),
                conn,
                preview: statements.clone(),
                write: Write::Statements {
                    statements,
                    max_rows: limits.max_rows,
                    max_field_size: limits.max_field_size,
                    timeout: limits.timeout,
                    panel: None,
                    editor: Some(report.editor.session),
                },
                decision: None,
            },
        );
    }
    let read_only = true;
    let results = reach
        .db
        .run_editor(
            who.key,
            who.project,
            &who.path,
            &name,
            read_only,
            limits.timeout,
            limits.max_rows,
        )
        .map_err(|failure| failure_text(&failure))?;
    answer(&conn, read_only, results, &limits, who, reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_eight_calls_hold_a_slot_and_a_dropped_slot_frees_one() {
        let inflight = Arc::new(AtomicUsize::new(0));
        let claim = || {
            let taken = inflight.fetch_add(1, Ordering::SeqCst);
            if taken >= MAX_CALLS {
                inflight.fetch_sub(1, Ordering::SeqCst);
                return None;
            }
            Some(Slot(Arc::clone(&inflight)))
        };
        let held: Vec<Slot> = (0..MAX_CALLS).map(|_| claim().unwrap()).collect();
        assert!(claim().is_none());
        drop(held);
        assert!(claim().is_some());
        assert_eq!(inflight.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_read_server_refuses_every_write_tool_by_name() {
        for tool in [
            "execute",
            "apply_changes",
            "edit_rows",
            "cancel_backend",
            "terminate_backend",
        ] {
            assert!(write_only(tool), "{tool}");
        }
        assert!(!write_only("list_activity"));
        for tool in [
            "query",
            "run_editor",
            "table_properties",
            "list_roles",
            "list_tablespaces",
            "list_settings",
            "preview_changes",
        ] {
            assert!(!write_only(tool), "{tool}");
        }
    }

    #[test]
    fn a_signal_target_names_the_session() {
        let s = kubiq_db::pg::activity::PgSession {
            pid: 4133,
            user: Some("app".into()),
            application: String::new(),
            database: Some("shop".into()),
            state: Some("idle in transaction".into()),
            query: format!("SELECT\n  {}", "x".repeat(300)),
            ..Default::default()
        };
        let text = signal_target(&s);
        assert!(text.starts_with(
            "user app, application ?, database shop, idle in transaction, query: SELECT xxx"
        ));
        assert!(
            text.ends_with('\u{2026}') && text.chars().count() < 300,
            "{text}"
        );
    }

    #[test]
    fn a_signal_takes_one_positive_pid() {
        assert_eq!(pid_of(&Args(&json!({"pid": 4121}))).unwrap(), 4121);
        assert!(pid_of(&Args(&json!({}))).is_err());
        assert!(pid_of(&Args(&json!({"pid": 0}))).is_err());
        assert!(pid_of(&Args(&json!({"pid": -3}))).is_err());
        assert!(pid_of(&Args(&json!({"pid": "4121"}))).is_err());
        assert!(pid_of(&Args(&json!({"pid": 5_000_000_000u64}))).is_err());
    }

    #[test]
    fn execute_takes_one_to_twenty_non_empty_statements() {
        assert_eq!(
            statements_of(&Args(&json!({"statements": ["DELETE FROM t"]}))).unwrap(),
            vec!["DELETE FROM t".to_string()]
        );
        assert!(statements_of(&Args(&json!({}))).is_err());
        assert!(statements_of(&Args(&json!({"statements": []}))).is_err());
        assert!(statements_of(&Args(&json!({"statements": ["  "]}))).is_err());
        assert!(statements_of(&Args(&json!({"statements": [1]}))).is_err());
        let many: Vec<String> = (0..=MAX_STATEMENTS)
            .map(|i| format!("SELECT {i}"))
            .collect();
        assert!(statements_of(&Args(&json!({"statements": many}))).is_err());
    }

    #[test]
    fn analyze_plan_answers_the_digest_without_a_server() {
        let plan = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "o",
            "Startup Cost": 0, "Total Cost": 100, "Plan Rows": 98000, "Plan Width": 8,
            "Actual Startup Time": 0.1, "Actual Total Time": 50, "Actual Rows": 10, "Actual Loops": 1,
            "Filter": "(o.customer_id = 4711)", "Rows Removed by Filter": 200000},
            "Execution Time": 51}]"#;
        let a = kubiq_db::pg::plan::analyze(plan).unwrap();
        let id = kubiq_proto::ids::DbPlanId::generate();
        let Value::String(text) = plan_tools::digest_answer(&a, id, Some("main")).unwrap() else {
            panic!("TOON text expected");
        };
        assert!(text.starts_with(&format!("plan: {id}")), "{text}");
        assert!(text.contains("connection: main"), "{text}");
        assert!(text.contains("Rows removed by filter"), "{text}");
        assert!(
            text.contains("CREATE INDEX ON orders (customer_id);"),
            "{text}"
        );
        assert!(kubiq_db::pg::plan::analyze("nope").is_err());
        assert!(
            Args(&json!({"analyze": "yes"}))
                .flag("analyze", false)
                .is_err()
        );
        assert!(Args(&json!({})).flag("buffers", true).unwrap());
    }

    #[test]
    fn changes_read_as_pg_change_json() {
        let pg = DbKind::Postgres;
        let args = json!({"changes": [
            {"AddColumn": {
                "table": {"schema": "public", "name": "orders"},
                "column": {"name": "note", "data_type": "text", "not_null": false}
            }},
            {"DropIndex": {"schema": "public", "name": "orders_idx", "concurrently": false}}
        ]});
        let changes = changes_of(&Args(&args), pg).expect("two valid changes");
        assert_eq!(changes.len(), 2);
        let AdminBatch::Pg(list) = &changes else {
            panic!("a PostgreSQL batch");
        };
        assert!(matches!(list[0], PgChange::AddColumn { .. }));
        assert!(changes.is_transactional());

        // A CONCURRENTLY index change runs alone, outside a transaction.
        let alone = json!({"changes": [
            {"DropIndex": {"schema": "public", "name": "orders_idx", "concurrently": true}}
        ]});
        assert!(!changes_of(&Args(&alone), pg).unwrap().is_transactional());
        let mixed = json!({"changes": [
            {"DropIndex": {"schema": "public", "name": "orders_idx", "concurrently": true}},
            {"DropRole": {"name": "old"}}
        ]});
        assert!(
            changes_of(&Args(&mixed), pg)
                .unwrap_err()
                .contains("on its own")
        );

        assert!(changes_of(&Args(&json!({})), pg).is_err());
        assert!(changes_of(&Args(&json!({"changes": []})), pg).is_err());
        let unknown = changes_of(&Args(&json!({"changes": [{"DropEverything": {}}]})), pg);
        assert!(unknown.unwrap_err().contains("change 1"));
        // A required boolean left out is an error that names the change.
        let missing = json!({"changes": [{"DropColumn": {
            "table": {"schema": "public", "name": "t"}, "name": "c"
        }}]});
        assert!(
            changes_of(&Args(&missing), pg)
                .unwrap_err()
                .contains("change 1")
        );
    }

    #[test]
    fn changes_read_as_ms_change_json_on_sql_server() {
        let table = json!({"database": "", "schema": "dbo", "name": "orders"});
        let args = json!({"changes": [
            {"DropLogin": {"name": "old"}},
            {"Grant": {
                "table": table, "grantee": "reporting", "permissions": ["SELECT"],
                "columns": [], "with_grant": false
            }}
        ]});
        let changes = changes_of(&Args(&args), DbKind::MsSql).expect("two valid changes");
        assert_eq!(changes.engine(), DbKind::MsSql);
        let AdminBatch::Ms(ms) = &changes else {
            panic!("a SQL Server batch");
        };
        assert!(matches!(ms[0], MsChange::DropLogin { .. }));
        assert!(changes.is_transactional());
        // the drop of a login runs first, the grant after the table changes
        let preview = changes.render(Render::Preview).unwrap();
        assert_eq!(preview[0], "DROP LOGIN [old]");
        assert!(preview[1].starts_with("GRANT SELECT"), "{preview:?}");

        // A PostgreSQL change is not a SQL Server change, and the reverse.
        let pg = json!({"changes": [{"DropRole": {"name": "old"}}]});
        assert!(
            changes_of(&Args(&pg), DbKind::MsSql)
                .unwrap_err()
                .contains("change 1")
        );
        let ms = json!({"changes": [{"DropLogin": {"name": "old"}}]});
        assert!(
            changes_of(&Args(&ms), DbKind::Postgres)
                .unwrap_err()
                .contains("change 1")
        );
        assert!(changes_of(&Args(&ms), DbKind::Sqlite).is_err());

        // A resumable index change runs alone.
        let index = json!({"name": "ix", "unique": false, "clustered": false,
            "columns": ["id"], "include": [], "online": true, "resumable": true});
        let mixed = json!({"changes": [
            {"CreateIndex": {"table": table, "index": index}},
            {"DropLogin": {"name": "old"}}
        ]});
        assert!(
            changes_of(&Args(&mixed), DbKind::MsSql)
                .unwrap_err()
                .contains("on its own")
        );
    }

    #[test]
    fn preview_changes_reads_the_engine_it_is_given() {
        let ms = json!({"engine": "sqlserver", "changes": [{"DropLogin": {"name": "old"}}]});
        assert_eq!(engine_of(&Args(&ms)).unwrap(), DbKind::MsSql);
        assert!(preview_changes(&Args(&ms)).is_ok());
        let pg = json!({"engine": "postgresql", "changes": [{"DropRole": {"name": "old"}}]});
        assert_eq!(engine_of(&Args(&pg)).unwrap(), DbKind::Postgres);
        assert!(preview_changes(&Args(&pg)).is_ok());
        // No engine is no guess: SQL Server JSON is never previewed as PostgreSQL.
        let bare = json!({"changes": [{"DropLogin": {"name": "old"}}]});
        let refusal = preview_changes(&Args(&bare)).unwrap_err();
        assert!(refusal.contains("'engine' is required"), "{refusal}");
        assert!(engine_of(&Args(&json!({"engine": "mysql"}))).is_err());
    }

    #[test]
    fn a_postgres_only_tool_refuses_a_sql_server_connection_by_name() {
        let conn = |kind| AgentConn {
            id: DbConnId::generate(),
            name: "main".to_string(),
            kind,
            database: None,
            agent: kubiq_proto::db::DbAgentSettings::default(),
            read_only: false,
            advanced: true,
            extensions: kind == DbKind::Postgres,
        };
        let ms = conn(DbKind::MsSql);
        let refusal = refuse_engine("list_settings", AdminFeature::Settings, &ms).unwrap_err();
        assert!(refusal.contains("list_settings"), "{refusal}");
        assert!(refusal.contains("PostgreSQL connections only"), "{refusal}");
        assert!(refusal.contains("'main' is mssql"), "{refusal}");
        assert!(refuse_engine("list_roles", AdminFeature::Principals, &ms).is_ok());
        assert!(refuse_engine("apply_changes", AdminFeature::Apply, &ms).is_ok());
        assert!(refuse_engine("table_properties", AdminFeature::TableProps, &ms).is_ok());
        assert!(refuse_engine("list_activity", AdminFeature::Activity, &ms).is_ok());
        let pg = conn(DbKind::Postgres);
        assert!(refuse_engine("list_settings", AdminFeature::Settings, &pg).is_ok());
    }

    fn columns() -> Vec<kubiq_db::ColumnMeta> {
        let mut id = kubiq_db::ColumnMeta::new(DbKind::Postgres, "id", "integer");
        id.is_pk = true;
        id.nullable = false;
        let status = kubiq_db::ColumnMeta::new(DbKind::Postgres, "status", "text");
        vec![id, status]
    }

    #[test]
    fn row_edits_read_against_the_tables_columns() {
        let args = json!({"edits": [
            {"op": "insert", "values": {"id": 1, "status": "new"}},
            {"op": "update", "key": {"id": "7"}, "set": {"status": null}},
            {"op": "delete", "key": {"id": 9}}
        ]});
        let edits = row_edits_of(&Args(&args), &columns()).expect("three valid edits");
        assert_eq!(edits.len(), 3);
        match &edits[1] {
            RowEdit::Update { key, changes } => {
                assert_eq!(key[0].1, kubiq_db::value::Value::Int(7));
                assert_eq!(changes[0].1, kubiq_db::value::Value::Null);
            }
            other => panic!("not an update: {other:?}"),
        }
        let table = kubiq_db::TableRef::new(None, Some("public"), "orders");
        let sql = kubiq_db::edit::render_batch(DbKind::Postgres, &table, &edits).unwrap();
        assert!(sql[2].starts_with("DELETE FROM"), "{}", sql[2]);
    }

    #[test]
    fn a_row_edit_must_be_well_formed() {
        let bad = |edit: Value| row_edits_of(&Args(&json!({"edits": [edit]})), &columns());
        assert!(bad(json!({"op": "upsert"})).is_err());
        assert!(
            bad(json!({"op": "insert", "values": {"nope": 1}}))
                .unwrap_err()
                .contains("nope")
        );
        assert!(bad(json!({"op": "insert", "values": {"id": "x"}})).is_err());
        // A key that leaves out the primary key could touch many rows.
        assert!(
            bad(json!({"op": "delete", "key": {"status": "new"}}))
                .unwrap_err()
                .contains("primary key")
        );
        assert!(bad(json!({"op": "delete", "key": {}})).is_err());
        assert!(row_edits_of(&Args(&json!({"edits": []})), &columns()).is_err());
    }

    #[test]
    fn sizes_are_required_and_bounded() {
        let ok = json!({"max_rows": 10, "max_field_size": 100});
        let limits = Limits::read(&Args(&ok)).unwrap();
        assert_eq!(limits.timeout, Duration::from_millis(30_000));
        assert!(Limits::read(&Args(&json!({"max_field_size": 1}))).is_err());
        assert!(Limits::read(&Args(&json!({"max_rows": 1}))).is_err());
        assert!(Limits::read(&Args(&json!({"max_rows": 0, "max_field_size": 1}))).is_err());
        assert!(Limits::read(&Args(&json!({"max_rows": 10_001, "max_field_size": 1}))).is_err());
        assert!(
            Limits::read(&Args(
                &json!({"max_rows": 1, "max_field_size": 1, "timeout_ms": 5})
            ))
            .is_err()
        );
    }
}
