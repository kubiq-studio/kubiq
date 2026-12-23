//! What a session does: each message of the family, turned into a job and run on a connection.
//!
//! **Read-only is enforced here, in three layers.** (1) Before anything reaches a server, every
//! statement of a read-only run passes [`sql::check_read_only`] — fail closed; a refusal is
//! `ReadOnly` naming the rule. (2) The driver is handed [`ExecOptions::read_only`], which makes the
//! engine refuse a write itself. (3) A timeout, a row cap and a statement log. A session is
//! read-only when its connection is or when the message says so.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use kubiq_db::conn::DbKind;
use kubiq_db::dbml::{StructureScope, to_dbml};
use kubiq_db::driver::{Connection, MsBatchError, MsSql, MsStep};
use kubiq_db::mssql::{self, MsServer};
use kubiq_db::pg::change::{self, Render};
use kubiq_db::pg::objects;
use kubiq_db::sql::{self, StatementClass};
use kubiq_db::value::Value;
use kubiq_db::{DbError, ExecOptions, ResultSet, TableRef, edit};
use kubiq_proto::db::{
    AdminBatch, AdminFeature, DbEditFailure, DbFailure, DbFailureKind, DbListing, DbNode,
    DbOutcome, DbPage, DbRun, DbRunOptions, PgActivity, PgChange, Principals, RowEdit, TableProps,
};
use kubiq_proto::db::{PgObjectProps, PgObjectRef, PgSetting, PgTablespaces};
use kubiq_proto::ids::{DbExportId, DbQueryId, DbSessionId};
use kubiq_proto::messages::Message;

use super::agent::{Panel, StmtResult};
use super::kept::Walk;
use super::session::Origin;
use super::store;

/// A page and a tree listing give up after this.
const META_TIMEOUT: Duration = Duration::from_secs(30);
/// Each statement of a window's advanced-mode batch gives up after this. `CREATE INDEX` and
/// `ALTER TABLE … TYPE` on a large table take minutes. The window's Cancel stops it sooner.
const ADMIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// The SQL editor's, unless the tab sets another.
const EDITOR_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Rows a run returns when the tab does not say.
const DEFAULT_ROWS: usize = 1_000;
/// The most rows any reply carries, whatever was asked for.
const MAX_ROWS: usize = 10_000;
/// The most cell data any reply carries, so none comes near `MAX_FRAME`.
const MAX_CELL_BYTES: usize = 16 * 1024 * 1024;
/// A logged statement is cut here.
const LOG_CUT: usize = 2_000;

pub enum Job {
    /// Dial, and say where the connection stands. Answers only through `DbConnectionState`.
    Connect,
    Tree {
        node: DbNode,
    },
    Page {
        session: DbSessionId,
        query: DbQueryId,
        table: TableRef,
        filter: String,
        order_by: String,
        limit: u32,
        offset: u64,
        count: bool,
        read_only: bool,
    },
    Query {
        session: DbSessionId,
        query: DbQueryId,
        database: Option<String>,
        statements: Vec<String>,
        run: DbRun,
        opts: DbRunOptions,
    },
    Edits {
        session: DbSessionId,
        query: DbQueryId,
        table: TableRef,
        edits: Vec<RowEdit>,
    },
    /// An agent's statements, answered on `reply` rather than to a window; `panel` also shows each
    /// result, to every window, in a shared editor's session.
    Agent {
        query: DbQueryId,
        database: Option<String>,
        statements: Vec<String>,
        read_only: bool,
        timeout: Duration,
        row_limit: usize,
        panel: Option<Panel>,
        reply: flume::Sender<Vec<StmtResult>>,
    },
    /// An agent's plan of one statement (the `explain` tool). `read_only` gates an analyze through
    /// layer 1, as a window's read-only run is.
    AgentExplain {
        query: DbQueryId,
        database: Option<String>,
        sql: String,
        explain: kubiq_db::ExplainOptions,
        /// A `CREATE INDEX` to plan with as a hypothetical index (the `try_index` tool).
        hypothetical: Option<String>,
        read_only: bool,
        reply: flume::Sender<Result<kubiq_db::Plan, DbFailure>>,
    },
    /// An agent's look at the structure tree.
    AgentTree {
        node: DbNode,
        reply: flume::Sender<Result<DbListing, DbFailure>>,
    },
    /// The structure as DBML, for a window. Catalog reads only.
    Dbml {
        request: DbExportId,
        database: Option<String>,
        scope: StructureScope,
    },
    /// A table's property tabs, for a window. Advanced mode (PostgreSQL, SQL Server); catalog
    /// reads.
    TableProps {
        request: DbQueryId,
        table: TableRef,
    },
    /// An object's properties (a database, a schema, a view, a sequence, a function), for a
    /// window. PostgreSQL advanced mode only; catalog reads.
    ObjectProps {
        request: DbQueryId,
        object: PgObjectRef,
    },
    /// The same, for an agent.
    AgentObjectProps {
        object: PgObjectRef,
        reply: flume::Sender<Result<Box<PgObjectProps>, DbFailure>>,
    },
    /// A batch of advanced-mode changes, for a window. Advanced mode, on the batch's engine.
    AdminApply {
        request: DbQueryId,
        database: Option<String>,
        changes: AdminBatch,
    },
    /// The principals, for a window. Advanced mode; catalog reads. `database` names the database
    /// of SQL Server's users and roles (`None`: the session's current one). PostgreSQL ignores it.
    Roles {
        request: DbQueryId,
        database: Option<String>,
    },
    /// Every tablespace, for a window. PostgreSQL advanced mode only; catalog reads.
    Tablespaces {
        request: DbQueryId,
    },
    /// Every server setting, for a window. PostgreSQL advanced mode only; catalog reads.
    Settings {
        request: DbQueryId,
    },
    /// One round of the Activity panel, for a window. PostgreSQL and SQL Server advanced mode;
    /// catalog reads. `top` reads SQL Server's heaviest statements too.
    Activity {
        request: DbQueryId,
        database: Option<String>,
        top: Option<kubiq_proto::db::TopSort>,
    },
    /// Cancel a backend's query or end its session, for a window. PostgreSQL and SQL Server
    /// advanced mode.
    Signal {
        request: DbQueryId,
        pid: i32,
        terminate: bool,
        /// The target's start as the panel read it: a pid used again is refused.
        backend_start: Option<String>,
        /// The backend pid of the window's tree session, which reads the Activity panel: refused
        /// like the signal session's own.
        reader: Option<i32>,
        /// The database the target must still be on, when the window names one.
        database: Option<String>,
    },
    /// One round of the Activity panel, for an agent.
    AgentActivity {
        database: Option<String>,
        reply: flume::Sender<Result<Box<PgActivity>, DbFailure>>,
    },
    /// Cancel a backend's query or end its session, for an agent the user confirmed. Runs only
    /// if it wins `claim` before the caller gives up.
    AgentSignal {
        pid: i32,
        terminate: bool,
        backend_start: Option<String>,
        claim: Claim,
        reply: flume::Sender<Result<bool, DbFailure>>,
    },
    /// A batch of advanced-mode changes, for an agent. The whole batch ends by `deadline`: each
    /// statement may take what is left of it.
    AgentApply {
        query: DbQueryId,
        database: Option<String>,
        changes: AdminBatch,
        deadline: Instant,
        reply: flume::Sender<Result<u32, DbEditFailure>>,
    },
    /// A batch of row edits, for an agent: the window's `Edits`, answered on `reply`.
    AgentEdits {
        query: DbQueryId,
        table: TableRef,
        edits: Vec<RowEdit>,
        reply: flume::Sender<Result<u64, DbEditFailure>>,
    },
    /// The principals, for an agent. `database` as for `Roles`.
    AgentRoles {
        database: Option<String>,
        reply: flume::Sender<Result<Principals, DbFailure>>,
    },
    /// Every tablespace, for an agent.
    AgentTablespaces {
        reply: flume::Sender<Result<PgTablespaces, DbFailure>>,
    },
    /// Every server setting, for an agent.
    AgentSettings {
        reply: flume::Sender<Result<Vec<PgSetting>, DbFailure>>,
    },
    /// A table's property tabs, for an agent.
    AgentTableProps {
        table: TableRef,
        reply: flume::Sender<Result<Box<TableProps>, DbFailure>>,
    },
    /// The same, for an agent.
    AgentDbml {
        database: Option<String>,
        scope: StructureScope,
        reply: flume::Sender<Result<String, DbFailure>>,
    },
    /// One maintenance statement, on the admin session, for a window or an agent. PostgreSQL
    /// advanced mode only.
    Maintenance(super::maintenance::Maintenance),
    /// An import or an export over `COPY`, on the connection's admin session.
    Copy(super::copy::Copy),
    /// A backup or a restore through an external tool, on the connection's admin session.
    Utility(super::utility::Utility),
    /// A document connection's job ([`super::docs`]). A relational session refuses it.
    Doc(super::docs::DocJob),
}

/// Who goes first on an agent's signal: the job starting it, or the caller giving up. Exactly one
/// of [`Claim::start`] and [`Claim::abandon`] answers `true`.
#[derive(Clone, Default)]
pub struct Claim(Arc<AtomicU8>);

const WAITING: u8 = 0;
const STARTED: u8 = 1;
const ABANDONED: u8 = 2;

impl Claim {
    /// The job may run: the caller still waits.
    pub fn start(&self) -> bool {
        self.0
            .compare_exchange(WAITING, STARTED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// The caller gives up. `false`: the job has started already.
    pub fn abandon(&self) -> bool {
        self.0
            .compare_exchange(WAITING, ABANDONED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

impl Job {
    /// The reply for a job that could not even start — no connection, no session. `Connect` has
    /// none: the connection state already said.
    pub fn refuse(&self, o: &Origin, failure: DbFailure) -> Option<Message> {
        let project_id = o.project;
        Some(match self {
            Job::Connect => return None,
            Job::Tree { node } => Message::DbTreeListing {
                kept: None,
                project_id,
                conn: o.conn,
                node: node.clone(),
                result: Err(failure),
            },
            Job::Page { session, query, .. } => Message::DbTablePageResult {
                project_id,
                session: *session,
                query: *query,
                result: Err(failure),
                elapsed_ms: 0,
            },
            Job::Query { session, query, .. } => Message::DbQueryResult {
                project_id,
                session: *session,
                query: *query,
                index: 0,
                last: true,
                result: Err(failure),
                elapsed_ms: 0,
            },
            Job::Edits { session, query, .. } => Message::DbEditsApplied {
                project_id,
                session: *session,
                query: *query,
                result: Err(DbEditFailure {
                    index: 0,
                    statement: String::new(),
                    failure,
                }),
            },
            Job::Agent {
                query,
                statements,
                panel,
                reply,
                ..
            } => {
                if let Some(panel) = panel {
                    panel.show(o, *query, 0, true, 0, &Err(failure.clone()));
                }
                let _ = reply.send(vec![StmtResult {
                    sql: statements.first().cloned().unwrap_or_default(),
                    kind: String::new(),
                    elapsed_ms: 0,
                    outcome: Err(failure),
                }]);
                o.runs.end(*query);
                return None;
            }
            Job::AgentTree { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::Dbml { request, .. } => Message::DbDbmlReady {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::TableProps { request, .. } => Message::DbTablePropsResult {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::ObjectProps { request, .. } => Message::DbObjectPropsResult {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::AdminApply { request, .. } => Message::DbAdminApplied {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(DbEditFailure {
                    index: 0,
                    statement: String::new(),
                    failure,
                }),
            },
            Job::Roles { request, .. } => Message::DbRolesResult {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::Tablespaces { request } => Message::DbTablespacesResult {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::Settings { request } => Message::DbSettingsResult {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::Activity { request, .. } => Message::DbActivityResult {
                project_id,
                conn: o.conn,
                request: *request,
                result: Err(failure),
            },
            Job::Signal {
                request,
                pid,
                terminate,
                ..
            } => Message::DbBackendSignaled {
                project_id,
                conn: o.conn,
                request: *request,
                pid: *pid,
                terminate: *terminate,
                result: Err(failure),
            },
            Job::AgentActivity { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentExplain { query, reply, .. } => {
                let _ = reply.send(Err(failure));
                o.runs.end(*query);
                return None;
            }
            Job::AgentSignal { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentApply { query, reply, .. } => {
                let _ = reply.send(Err(DbEditFailure {
                    index: 0,
                    statement: String::new(),
                    failure,
                }));
                o.runs.end(*query);
                return None;
            }
            Job::AgentEdits { query, reply, .. } => {
                let _ = reply.send(Err(DbEditFailure {
                    index: 0,
                    statement: String::new(),
                    failure,
                }));
                o.runs.end(*query);
                return None;
            }
            Job::AgentRoles { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentTablespaces { reply } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentSettings { reply } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentTableProps { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentObjectProps { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::AgentDbml { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            Job::Maintenance(m) => return m.refuse(o, failure),
            Job::Copy(c) => return c.refuse(o, failure),
            Job::Utility(u) => return u.refuse(o, failure),
            Job::Doc(d) => return d.refuse(o, failure),
        })
    }
}

/// A driver error as the contract tells it.
pub fn failure(error: &DbError) -> DbFailure {
    let kind = match error {
        DbError::Config(_) => DbFailureKind::Config,
        DbError::Unsupported(_) => DbFailureKind::Unsupported,
        DbError::Connect(_) => DbFailureKind::Connect,
        DbError::Query(_) => DbFailureKind::Query,
        DbError::NotFound(_) => DbFailureKind::NotFound,
        DbError::Disconnected(_) => DbFailureKind::Disconnected,
        DbError::Cancelled => DbFailureKind::Cancelled,
        DbError::Timeout => DbFailureKind::Timeout,
        DbError::ReadOnly(_) => DbFailureKind::ReadOnly,
        DbError::NeedsConfirm(_) => DbFailureKind::NeedsConfirm,
    };
    DbFailure::new(kind, error.to_string())
}

/// Run one job. A tree listing tells `walk` what to read next. Answers whether the connection is still good: a `Disconnected` drops it.
pub fn run(o: &Origin, conn: &mut Box<dyn Connection>, walk: &mut Walk, job: Job) -> bool {
    match job {
        Job::Connect => true,
        Job::Tree { node } => {
            let result = tree(conn, &node);
            let keep = keeps(&result);
            if let Ok(listing) = &result {
                walk.follow(o, conn.kind(), &node, listing, true);
                o.keep(&node, listing);
            }
            o.say(Message::DbTreeListing {
                kept: None,
                project_id: o.project,
                conn: o.conn,
                node,
                result,
            });
            keep
        }
        Job::Page {
            session,
            query,
            table,
            filter,
            order_by,
            limit,
            offset,
            count,
            read_only,
        } => {
            let _end = EndRun::new(o, query);
            let started = Instant::now();
            let result = page(
                o, conn, query, &table, &filter, &order_by, limit, offset, count, read_only,
            );
            let keep = keeps(&result);
            o.say(Message::DbTablePageResult {
                project_id: o.project,
                session,
                query,
                result: result.map(Box::new),
                elapsed_ms: ms(started),
            });
            keep
        }
        Job::Query {
            session,
            query,
            database,
            statements,
            run,
            opts,
        } => {
            let _end = EndRun::new(o, query);
            statements_run(
                o,
                conn,
                session,
                query,
                database.as_deref(),
                &statements,
                run,
                opts,
            )
        }
        Job::Edits {
            session,
            query,
            table,
            edits,
        } => {
            let _end = EndRun::new(o, query);
            let result = apply_edits(o, conn, query, &table, &edits);
            let keep = result
                .as_ref()
                .map_or_else(|e| e.failure.kind != DbFailureKind::Disconnected, |_| true);
            o.say(Message::DbEditsApplied {
                project_id: o.project,
                session,
                query,
                result,
            });
            keep
        }
        Job::Agent {
            query,
            database,
            statements,
            read_only,
            timeout,
            row_limit,
            panel,
            reply,
        } => {
            let _end = EndRun::new(o, query);
            let exec = ExecOptions {
                read_only: read_only || conn.is_read_only(),
                timeout: Some(timeout),
                row_limit: Some(row_limit.clamp(1, MAX_ROWS)),
                secret: false,
            };
            let (results, keep) = agent_run(
                o,
                conn,
                query,
                database.as_deref(),
                &statements,
                &exec,
                panel.as_ref(),
            );
            let _ = reply.send(results);
            keep
        }
        Job::AgentTree { node, reply } => {
            let result = tree(conn, &node);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::Dbml {
            request,
            database,
            scope,
        } => {
            let result = dbml(conn, database.as_deref(), &scope);
            let keep = keeps(&result);
            o.say(Message::DbDbmlReady {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::TableProps { request, table } => {
            let result = table_props(o, conn, &table);
            let keep = keeps(&result);
            o.say(Message::DbTablePropsResult {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::AdminApply {
            request,
            database,
            changes,
        } => {
            let _end = EndRun::new(o, request);
            let limit = Limit::Each(ADMIN_TIMEOUT);
            let result = apply_changes(o, conn, request, database.as_deref(), &changes, limit);
            let keep = result
                .as_ref()
                .map_or_else(|e| e.failure.kind != DbFailureKind::Disconnected, |_| true);
            o.say(Message::DbAdminApplied {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::Roles { request, database } => {
            let result = roles(o, conn, database.as_deref());
            let keep = keeps(&result);
            o.say(Message::DbRolesResult {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::Tablespaces { request } => {
            let result = tablespaces(o, conn);
            let keep = keeps(&result);
            o.say(Message::DbTablespacesResult {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::Settings { request } => {
            let result = settings(o, conn);
            let keep = keeps(&result);
            o.say(Message::DbSettingsResult {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::Activity {
            request,
            database,
            top,
        } => {
            let result = activity(o, conn, database.as_deref(), top);
            let own = result
                .as_ref()
                .ok()
                .and_then(|a| a.sessions.iter().find(|s| s.own));
            if let Some(own) = own {
                o.activity_pid.store(own.pid, Ordering::Release);
            }
            let keep = keeps(&result);
            o.say(Message::DbActivityResult {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::Signal {
            request,
            pid,
            terminate,
            backend_start,
            reader,
            database,
        } => {
            let (start, database) = (backend_start.as_deref(), database.as_deref());
            let result = signal(o, conn, pid, terminate, start, reader, database);
            let keep = keeps(&result);
            o.say(Message::DbBackendSignaled {
                project_id: o.project,
                conn: o.conn,
                request,
                pid,
                terminate,
                result,
            });
            keep
        }
        Job::AgentActivity { database, reply } => {
            let result = activity(o, conn, database.as_deref(), None);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentExplain {
            query,
            database,
            sql: text,
            explain,
            hypothetical,
            read_only,
            reply,
        } => {
            let _end = EndRun::new(o, query);
            let exec = ExecOptions {
                read_only: read_only || conn.is_read_only(),
                timeout: None,
                row_limit: Some(1),
                secret: false,
            };
            let run = match hypothetical {
                Some(index) => DbRun::WhatIf {
                    index,
                    buffers: explain.buffers,
                    generic_plan: explain.generic_plan,
                },
                None => DbRun::Explain {
                    analyze: explain.analyze,
                    buffers: explain.buffers,
                    confirmed: explain.confirmed,
                    generic_plan: explain.generic_plan,
                    memory: explain.memory,
                    serialize: explain.serialize,
                    timing_off: explain.timing_off,
                },
            };
            let result = select_database(conn, database.as_deref())
                .and_then(|()| statement(o, conn, query, &text, &run, &exec))
                .and_then(|outcome| match outcome {
                    DbOutcome::Plan(plan) => Ok(plan),
                    _ => Err(DbFailure::new(
                        DbFailureKind::Query,
                        "no plan in the answer",
                    )),
                });
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentSignal {
            pid,
            terminate,
            backend_start,
            claim,
            reply,
        } => {
            if !claim.start() {
                // The agent was told it timed out; nothing runs late.
                let _ = reply.send(Err(DbFailure::new(
                    DbFailureKind::Cancelled,
                    "the agent stopped waiting; nothing was signalled",
                )));
                return true;
            }
            // The agent's activity and signal share its session: the driver refuses that one.
            let start = backend_start.as_deref();
            let result = signal(o, conn, pid, terminate, start, None, None);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentApply {
            query,
            database,
            changes,
            deadline,
            reply,
        } => {
            let _end = EndRun::new(o, query);
            let limit = Limit::Until(deadline);
            let result = apply_changes(o, conn, query, database.as_deref(), &changes, limit);
            let keep = result
                .as_ref()
                .map_or_else(|e| e.failure.kind != DbFailureKind::Disconnected, |_| true);
            let _ = reply.send(result);
            keep
        }
        Job::AgentEdits {
            query,
            table,
            edits,
            reply,
        } => {
            let _end = EndRun::new(o, query);
            let result = apply_edits(o, conn, query, &table, &edits);
            let keep = result
                .as_ref()
                .map_or_else(|e| e.failure.kind != DbFailureKind::Disconnected, |_| true);
            let _ = reply.send(result);
            keep
        }
        Job::AgentRoles { database, reply } => {
            let result = roles(o, conn, database.as_deref());
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentTablespaces { reply } => {
            let result = tablespaces(o, conn);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentSettings { reply } => {
            let result = settings(o, conn);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentTableProps { table, reply } => {
            let result = table_props(o, conn, &table);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::ObjectProps { request, object } => {
            let result = object_props(o, conn, &object);
            let keep = keeps(&result);
            o.say(Message::DbObjectPropsResult {
                project_id: o.project,
                conn: o.conn,
                request,
                result,
            });
            keep
        }
        Job::AgentObjectProps { object, reply } => {
            let result = object_props(o, conn, &object);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::AgentDbml {
            database,
            scope,
            reply,
        } => {
            let result = dbml(conn, database.as_deref(), &scope);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::Maintenance(m) => super::maintenance::run(o, conn, m),
        Job::Copy(c) => super::copy::run(o, conn, c),
        Job::Utility(u) => super::utility::run(o, conn, u),
        Job::Doc(d) => {
            if let Some(message) = d.refuse(o, super::docs::not_document(conn.kind())) {
                o.say(message);
            }
            true
        }
    }
}

/// The advanced mode's gate: the switch is read from the stored record each time, so it cannot be
/// bypassed from a window or by an agent. The connection's engine must serve `feature`
/// ([`AdminFeature::served_by`]): a SQL Server connection asking for a PostgreSQL-only feature
/// is refused here, before any statement.
pub(super) fn require_advanced(
    o: &Origin,
    conn: &dyn Connection,
    feature: AdminFeature,
) -> Result<(), DbFailure> {
    let root = Some(o.project_path.as_path()).filter(|p| !p.as_os_str().is_empty());
    let on = store::load(&o.files, root)
        .is_ok_and(|list| list.iter().any(|c| c.id == o.conn && c.advanced));
    if !on {
        return Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "The advanced mode is not on for this connection.",
        ));
    }
    serves(conn.kind(), feature)
}

/// Whether an advanced connection of `kind` serves `feature`, as a refusal that names both.
pub(super) fn serves(kind: DbKind, feature: AdminFeature) -> Result<(), DbFailure> {
    if feature.served_by(kind) {
        return Ok(());
    }
    Err(unserved(kind, feature))
}

/// Why an engine does not serve an advanced-mode feature.
fn unserved(kind: DbKind, feature: AdminFeature) -> DbFailure {
    let why = match kind {
        DbKind::Postgres | DbKind::MsSql => {
            format!("The {kind} advanced mode has no {}.", feature.label())
        }
        DbKind::MySql | DbKind::Sqlite | DbKind::Databricks | DbKind::MongoDb | DbKind::Cosmos => {
            "This engine has no advanced mode.".to_string()
        }
    };
    DbFailure::new(DbFailureKind::Unsupported, why)
}

/// A batch runs only on its own engine: another engine's SQL never reaches this server.
pub(super) fn same_engine(batch: DbKind, conn: DbKind) -> Result<(), DbFailure> {
    if batch == conn {
        return Ok(());
    }
    match conn {
        DbKind::MySql | DbKind::Sqlite | DbKind::Databricks | DbKind::MongoDb | DbKind::Cosmos => {
            Err(unserved(conn, AdminFeature::Apply))
        }
        DbKind::Postgres | DbKind::MsSql => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            format!("These changes are for {batch}, and this connection is {conn}."),
        )),
    }
}

/// The SQL Server advanced mode's version gate: SQL Server 2017 or later, or Azure
/// ([`mssql::version::is_advanced`]).
pub(super) fn ms_gate(server: &MsServer) -> Result<(), DbFailure> {
    if mssql::version::is_advanced(server) {
        return Ok(());
    }
    Err(DbFailure::new(
        DbFailureKind::Unsupported,
        format!(
            "The advanced mode needs SQL Server 2017 or later. This server is version {}.",
            server.major
        ),
    ))
}

/// The SQL Server session behind `conn`, with its server facts, past [`ms_gate`]. The facts are
/// read once per dial and kept on the session's [`Origin`].
fn ms_session<'c>(
    o: &Origin,
    conn: &'c mut Box<dyn Connection>,
    feature: AdminFeature,
) -> Result<(&'c mut MsSql, MsServer), DbFailure> {
    let kind = conn.kind();
    let ms = conn.as_mssql().ok_or_else(|| unserved(kind, feature))?;
    let mut cached = o.ms_server.lock().unwrap_or_else(|e| e.into_inner());
    let server = match &*cached {
        Some(server) => server.clone(),
        None => {
            let server = ms.server().map_err(|e| failure(&e))?;
            *cached = Some(server.clone());
            server
        }
    };
    drop(cached);
    ms_gate(&server)?;
    Ok((ms, server))
}

/// The property read of `table`, the connection's engine's. Needs the advanced mode on.
fn table_props(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    table: &TableRef,
) -> Result<Box<TableProps>, DbFailure> {
    let feature = AdminFeature::TableProps;
    require_advanced(o, &**conn, feature)?;
    let read = match conn.kind() {
        DbKind::Postgres => conn.table_props(table).map(|p| p.map(TableProps::Pg)),
        DbKind::MsSql => {
            let (ms, _) = ms_session(o, conn, feature)?;
            ms.table_props(
                table.database.as_deref().unwrap_or_default(),
                table.schema.as_deref().unwrap_or("dbo"),
                &table.name,
            )
            .map(|p| Some(TableProps::Ms(p)))
        }
        kind @ (DbKind::MySql
        | DbKind::Sqlite
        | DbKind::Databricks
        | DbKind::MongoDb
        | DbKind::Cosmos) => {
            return Err(unserved(kind, feature));
        }
    };
    match read {
        Ok(Some(props)) => Ok(Box::new(props)),
        Ok(None) => Err(unserved(conn.kind(), feature)),
        Err(e) => Err(failure(&e)),
    }
}

/// The property read of a database, a schema, a view, a sequence or a function. Same gate as
/// [`table_props`].
fn object_props(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    object: &PgObjectRef,
) -> Result<Box<PgObjectProps>, DbFailure> {
    require_advanced(o, &**conn, AdminFeature::ObjectProps)?;
    match conn.object_props(object) {
        Ok(Some(props)) => Ok(Box::new(props)),
        Ok(None) => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "This engine has no advanced mode.",
        )),
        Err(e) => Err(failure(&e)),
    }
}

/// The principals, for the principals panel. Same gate as [`table_props`]. SQL Server reads the
/// users and roles of `database` (`None` or empty: the session's current one).
fn roles(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    database: Option<&str>,
) -> Result<Principals, DbFailure> {
    let feature = AdminFeature::Principals;
    require_advanced(o, &**conn, feature)?;
    let read = match conn.kind() {
        DbKind::Postgres => conn.roles().map(|r| r.map(Principals::Pg)),
        DbKind::MsSql => {
            let (ms, _) = ms_session(o, conn, feature)?;
            ms.principals(database.unwrap_or_default())
                .map(|p| Some(Principals::Ms(p)))
        }
        kind @ (DbKind::MySql
        | DbKind::Sqlite
        | DbKind::Databricks
        | DbKind::MongoDb
        | DbKind::Cosmos) => {
            return Err(unserved(kind, feature));
        }
    };
    match read {
        Ok(Some(principals)) => Ok(principals),
        Ok(None) => Err(unserved(conn.kind(), feature)),
        Err(e) => Err(failure(&e)),
    }
}

/// Every tablespace, for the Tablespaces panel. Same gate as [`table_props`].
fn tablespaces(o: &Origin, conn: &mut Box<dyn Connection>) -> Result<PgTablespaces, DbFailure> {
    require_advanced(o, &**conn, AdminFeature::Tablespaces)?;
    match conn.tablespaces() {
        Ok(Some(list)) => Ok(list),
        Ok(None) => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "This engine has no advanced mode.",
        )),
        Err(e) => Err(failure(&e)),
    }
}

/// Every server setting, for the Settings panel. Same gate as [`table_props`].
fn settings(o: &Origin, conn: &mut Box<dyn Connection>) -> Result<Vec<PgSetting>, DbFailure> {
    require_advanced(o, &**conn, AdminFeature::Settings)?;
    match conn.settings() {
        Ok(Some(list)) => Ok(list),
        Ok(None) => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "This engine has no advanced mode.",
        )),
        Err(e) => Err(failure(&e)),
    }
}

/// One round of the Activity panel. Same gate as [`table_props`].
fn activity(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    database: Option<&str>,
    top: Option<kubiq_proto::db::TopSort>,
) -> Result<Box<PgActivity>, DbFailure> {
    require_advanced(o, &**conn, AdminFeature::Activity)?;
    match conn.activity(database.filter(|d| !d.is_empty()), top) {
        Ok(Some(activity)) => Ok(Box::new(activity)),
        Ok(None) => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "This engine has no advanced mode.",
        )),
        Err(e) => Err(failure(&e)),
    }
}

/// Cancel the query of `pid`, or end its session. Same gate as [`table_props`], plus the
/// read-only refusal: a read-only connection signals nothing. The driver signals only a client
/// backend that is not this session and not `reader`, started at `backend_start` and connected to
/// `database` when given.
fn signal(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    pid: i32,
    terminate: bool,
    backend_start: Option<&str>,
    reader: Option<i32>,
    database: Option<&str>,
) -> Result<bool, DbFailure> {
    require_advanced(o, &**conn, AdminFeature::Activity)?;
    if conn.is_read_only() {
        return Err(DbFailure::new(
            DbFailureKind::ReadOnly,
            "read-only: this connection is read-only",
        ));
    }
    match conn.signal_backend(pid, terminate, backend_start, reader, database) {
        Ok(Some(sent)) => Ok(sent),
        Ok(None) => Err(DbFailure::new(
            DbFailureKind::Unsupported,
            "This engine has no advanced mode.",
        )),
        Err(e) => Err(failure(&e)),
    }
}

/// Render the changes with [`Render::Run`] and run them: as one transaction when
/// [`AdminBatch::is_transactional`] allows it, else statement by statement in autocommit, within
/// `limit`. Gate as [`table_props`], plus a batch of the connection's own engine only
/// ([`same_engine`]), the read-only refusal and [`AdminBatch::validate`]. A failure carries the
/// index of the failing change. A change that [`AdminBatch::item_carries_secret`] is logged and
/// reported as its [`Render::Preview`] text, and the driver withholds it from its own log.
/// PostgreSQL runs through [`run_statements`] ([`apply_pg`]), SQL Server through the driver's own
/// batch ([`apply_ms`]). Answers the statements run.
fn apply_changes(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    database: Option<&str>,
    changes: &AdminBatch,
    limit: Limit,
) -> Result<u32, DbEditFailure> {
    require_advanced(o, &**conn, AdminFeature::Apply).map_err(|f| at(0, "", f))?;
    same_engine(changes.engine(), conn.kind()).map_err(|f| at(0, "", f))?;
    if conn.is_read_only() {
        return Err(at(
            0,
            "",
            DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: this connection is read-only",
            ),
        ));
    }
    changes
        .validate()
        .map_err(|(index, e)| at(index, "", DbFailure::new(DbFailureKind::Query, e)))?;
    match changes {
        AdminBatch::Pg(pg) => apply_pg(o, conn, query, database, pg, limit),
        AdminBatch::Ms(ms) => apply_ms(o, conn, query, database, changes, ms, limit),
    }
}

/// A failure of the change at `index`, with the text reported for it.
fn at(index: usize, statement: &str, failure: DbFailure) -> DbEditFailure {
    DbEditFailure {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        statement: statement.to_string(),
        failure,
    }
}

/// The index of a SQL Server failure that names no change: the batch failed before any step ran,
/// or at its `COMMIT`. [`DbEditFailure::index`] is then `u32::MAX`, and its `statement` is empty
/// or `COMMIT`.
pub(super) const NO_CHANGE: usize = usize::MAX;

/// The failure of a `COMMIT` with no answer in time, or on a lost connection: the server may have
/// committed, or not. The same words as [`run_statements`].
const COMMIT_UNKNOWN: &str =
    "COMMIT did not answer. The batch may or may not be committed. Read the data to know";

/// A SQL Server batch: past [`ms_gate`], [`mssql::change::check_server`] and
/// [`mssql::change::batch_database`], its steps in [`AdminBatch::run_order`] ([`batch_steps`]),
/// run by [`run_ms_batch`]. When the batch's fragments need another database than the session's
/// ([`mssql::change::batch_database`]), the batch runs there, and the session goes back to
/// `database` (or the database it had) afterwards.
fn apply_ms(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    database: Option<&str>,
    batch: &AdminBatch,
    changes: &[mssql::change::MsChange],
    limit: Limit,
) -> Result<u32, DbEditFailure> {
    let (_, server) = ms_session(o, conn, AdminFeature::Apply).map_err(|f| at(NO_CHANGE, "", f))?;
    let previous = conn.current_database();
    let current = database
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .or_else(|| previous.clone());
    let refused =
        |(index, e): (usize, String)| at(index, "", DbFailure::new(DbFailureKind::Query, e));
    mssql::change::check_server(changes, &server, current.as_deref()).map_err(refused)?;
    let target = mssql::change::batch_database(changes, current.as_deref()).map_err(refused)?;
    let steps = batch_steps(batch)?;
    if steps.is_empty() {
        return Ok(0);
    }
    let aborts: Vec<Option<String>> = steps
        .iter()
        .map(|s| changes.get(s.item).and_then(mssql::change::abort_statement))
        .collect();
    let result = run_ms_batch(
        o,
        conn,
        query,
        target.as_deref().or(database),
        &steps,
        &aborts,
        batch.is_transactional(),
        limit,
    );
    if target.is_some()
        && let Err(f) = select_database(conn, current.as_deref())
    {
        tracing::warn!(
            "SQL Server: the session did not go back to its database: {}",
            f.message
        );
    }
    result?;
    Ok(u32::try_from(steps.len()).unwrap_or(u32::MAX))
}

/// The statements of a batch, in [`AdminBatch::run_order`], each with the index of its change. A
/// change that [`AdminBatch::item_carries_secret`] shows its [`Render::Preview`] text. A change
/// that does not render is an error carrying its index.
pub(super) fn batch_steps(changes: &AdminBatch) -> Result<Vec<Step>, DbEditFailure> {
    let mut steps = Vec::new();
    for item in changes.run_order() {
        let render = |mode| {
            changes
                .render_item(item, mode)
                .map_err(|e| at(item, "", DbFailure::new(DbFailureKind::Query, e)))
        };
        let run = render(Render::Run)?;
        let secret = changes.item_carries_secret(item);
        let shown = if secret {
            render(Render::Preview)?
        } else {
            run.clone()
        };
        steps.extend(run.into_iter().zip(shown).map(|(run, shown)| Step {
            run,
            shown,
            item,
            secret,
            one: false,
        }));
    }
    Ok(steps)
}

/// Run a SQL Server batch on `database` through [`MsSql::run_batch`]: one transaction under
/// `XACT_ABORT ON` when `transactional`, else statement by statement. The statements name their
/// database. `database` only makes the session's current one the batch's default, as for
/// [`run_statements`]. The whole batch takes at most what `limit` leaves when it starts: one
/// deadline, each statement capped at the time left. A failure maps as [`ms_failure`] says.
/// `aborts` holds, for each step, the statement that undoes it when a timeout or a cancel
/// interrupts it ([`mssql::change::abort_statement`]). Answers the rows affected.
#[allow(clippy::too_many_arguments)]
fn run_ms_batch(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    database: Option<&str>,
    steps: &[Step],
    aborts: &[Option<String>],
    transactional: bool,
    limit: Limit,
) -> Result<u64, DbEditFailure> {
    let before = |f: DbFailure| at(NO_CHANGE, "", f);
    select_database(conn, database).map_err(before)?;
    let Some(timeout) = limit.next() else {
        let spent = DbFailure::new(DbFailureKind::Timeout, DbError::Timeout.to_string());
        return Err(before(spent));
    };
    let deadline = Instant::now() + timeout;
    arm(o, &**conn, query).map_err(before)?;
    let kind = conn.kind();
    let ms = conn
        .as_mssql()
        .ok_or_else(|| before(unserved(kind, AdminFeature::Apply)))?;
    let ms_steps: Vec<MsStep<'_>> = steps
        .iter()
        .map(|s| MsStep {
            run: &s.run,
            shown: &s.shown,
        })
        .collect();
    let started = Instant::now();
    let outcome = ms.run_batch(&ms_steps, transactional, Some(deadline));
    // Layer 3's log, one line per statement that ran: the batch's time beside each.
    let ran = match &outcome {
        Ok(_) | Err(MsBatchError::Commit(_)) => steps.len(),
        Err(MsBatchError::Step(step, _)) => (*step).min(steps.len()),
        Err(MsBatchError::BeforeAny(_)) => 0,
    };
    for step in &steps[..ran] {
        log(o, &step.shown, started, None, None);
    }
    let error = match outcome {
        Ok(affected) => return Ok(affected),
        Err(error) => error,
    };
    let abort = match &error {
        MsBatchError::Step(step, DbError::Timeout | DbError::Cancelled) => {
            aborts.get(*step).cloned().flatten()
        }
        _ => None,
    };
    let mut failed = ms_failure(steps, error);
    if let Some(abort) = abort {
        failed.failure.message = abort_resumable(conn, &abort, &failed.failure.message);
    }
    log(o, &failed.statement, started, None, Some(&failed.failure));
    Err(failed)
}

/// The failure a [`MsBatchError`] reports. `BeforeAny`: no change and no statement
/// ([`NO_CHANGE`]), nothing ran. `Step`: the failing step's change and `shown` text
/// ([`failed_step`]). `Commit`: no change and the statement `COMMIT`; on a timeout, a cancel or
/// a lost connection the outcome is unknown ([`COMMIT_UNKNOWN`]), else the batch was rolled back.
pub(super) fn ms_failure(steps: &[Step], error: MsBatchError) -> DbEditFailure {
    match error {
        MsBatchError::BeforeAny(e) => at(NO_CHANGE, "", failure(&e)),
        MsBatchError::Step(step, e) => {
            let (item, shown) = failed_step(steps, step);
            at(item, shown, failure(&e))
        }
        MsBatchError::Commit(DbError::Timeout | DbError::Cancelled | DbError::Disconnected(_)) => {
            at(
                NO_CHANGE,
                "COMMIT",
                DbFailure::new(DbFailureKind::Timeout, COMMIT_UNKNOWN),
            )
        }
        MsBatchError::Commit(e) => {
            let f = failure(&e);
            let message = format!(
                "COMMIT failed, and the batch was rolled back: {}",
                f.message
            );
            at(NO_CHANGE, "COMMIT", DbFailure::new(f.kind, message))
        }
    }
}

/// Abort the resumable index operation that a timeout or a cancel paused, best effort: a paused
/// operation keeps its partial index and blocks some DDL on the table. Answers `why` with the
/// outcome added.
fn abort_resumable(conn: &mut Box<dyn Connection>, abort: &str, why: &str) -> String {
    let opts = ExecOptions {
        read_only: false,
        timeout: Some(ABORT_TIMEOUT),
        row_limit: None,
        secret: false,
    };
    match conn.execute_with(abort, &opts) {
        Ok(_) => format!("{why}. The paused index operation was aborted ({abort})"),
        Err(e) => format!(
            "{why}. The index operation may be paused, because the abort failed ({e}). Run \
             {abort}, or RESUME it"
        ),
    }
}

/// The time `ALTER INDEX … ABORT` gets after an interrupted resumable index.
const ABORT_TIMEOUT: Duration = Duration::from_secs(30);

/// The change and the reported text of the step at `step`, the index [`MsSql::run_batch`] answers
/// for a failure. A step past the end is the last step.
pub(super) fn failed_step(steps: &[Step], step: usize) -> (usize, &str) {
    steps
        .get(step)
        .or_else(|| steps.last())
        .map_or((0, ""), |s| (s.item, s.shown.as_str()))
}

/// A PostgreSQL batch: past the version gate ([`objects::gate_batch`]), rendered in the given
/// order and run by [`run_statements`].
fn apply_pg(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    database: Option<&str>,
    changes: &[PgChange],
    limit: Limit,
) -> Result<u32, DbEditFailure> {
    let version = super::maintenance::server_version(conn).map_err(|f| at(0, "", f))?;
    kubiq_db::pg::objects::gate_batch(changes, version)
        .map_err(|(index, e)| at(index, "", DbFailure::new(DbFailureKind::Unsupported, e)))?;
    let mut steps = Vec::new();
    for (item, c) in changes.iter().enumerate() {
        let render = |mode| {
            change::render(c, mode)
                .map_err(|e| at(item, "", DbFailure::new(DbFailureKind::Query, e)))
        };
        let run = render(Render::Run)?;
        let secret = change::carries_secret(c);
        let one = change::runs_user_text(c);
        let shown = if secret {
            render(Render::Preview)?
        } else {
            run.clone()
        };
        steps.extend(run.into_iter().zip(shown).map(|(run, shown)| Step {
            run,
            shown,
            item,
            secret,
            one,
        }));
    }
    if steps.is_empty() {
        return Ok(0);
    }
    // A database-level batch: the connection's own pooled sessions must not hold a database it
    // renames, moves or drops. After it, the session on the maintenance database closes too: a
    // session on `template1` blocks a later CREATE DATABASE. When `postgres` is missing or
    // refuses the connection, the batch runs from `template1` ([`objects::fallback_database`]).
    let database_batch = changes.iter().any(|c| objects::database_of(c).is_some());
    let before = conn.current_database();
    let mut database = database;
    if database_batch {
        let picked = match select_database(conn, database) {
            Ok(()) => Ok(database),
            Err(f) => match database.and_then(|d| objects::fallback_database(changes, d)) {
                Some(other) if select_database(conn, Some(other)).is_ok() => Ok(Some(other)),
                _ => Err(f),
            },
        };
        database = picked.map_err(|mut f| {
            f.message = format!(
                "{} A database change runs from the database {}. Kubiq cannot connect to it: \
                 make it exist and allow your connection, or run the change in a SQL tab.",
                f.message,
                database.unwrap_or("of the connection")
            );
            at(0, "", f)
        })?;
        for name in changes.iter().filter_map(objects::database_left) {
            conn.close_database(name);
        }
    }
    let ran = run_statements(
        o,
        conn,
        query,
        database,
        &steps,
        change::batch_is_transactional(changes),
        limit,
    );
    // `pg_stat_activity` shows a session's last statement to its peers: a harmless one replaces
    // the statement that carried the password.
    if steps.iter().any(|s| s.secret) {
        let _ = conn.query("SELECT 1", Some(1));
    }
    if database_batch
        && let Some(maintenance) = database
        && let Some(before) = before.filter(|b| conn.current_database().as_deref() != Some(b))
    {
        // back to the database the connection was on, or its home if the batch took that away
        let home = conn.home_database();
        if conn.use_database(&before).is_ok() || home.is_some_and(|h| conn.use_database(&h).is_ok())
        {
            conn.close_database(maintenance);
        }
    }
    ran.map_err(|mut e| {
        let hint = changes
            .get(e.index as usize)
            .and_then(|c| kubiq_db::pg::objects::failure_hint(c, &e.failure.message));
        if let Some(hint) = hint {
            e.failure.message = format!("{} {hint}", e.failure.message);
        }
        e
    })?;
    Ok(u32::try_from(steps.len()).unwrap_or(u32::MAX))
}

/// `database` (`None` or empty: the session's current one) within `scope`, as DBML. Reads the
/// catalog only, so it needs no read-only guard; it never moves the session's current database.
fn dbml(
    conn: &mut Box<dyn Connection>,
    database: Option<&str>,
    scope: &StructureScope,
) -> Result<String, DbFailure> {
    conn.structure(database.unwrap_or_default(), scope)
        .map(|s| to_dbml(&s))
        .map_err(|e| failure(&e))
}

pub(super) fn keeps<T>(result: &Result<T, DbFailure>) -> bool {
    result
        .as_ref()
        .map_or_else(|e| e.kind != DbFailureKind::Disconnected, |_| true)
}

/// Ends a run's cancel registration when the job is over, however it ends.
struct EndRun<'a>(&'a Origin, DbQueryId);

impl<'a> EndRun<'a> {
    fn new(o: &'a Origin, query: DbQueryId) -> Self {
        Self(o, query)
    }
}

impl Drop for EndRun<'_> {
    fn drop(&mut self) {
        self.0.runs.end(self.1);
    }
}

fn ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// ---- the tree -----------------------------------------------------------------------------------

pub(super) fn tree(conn: &mut Box<dyn Connection>, node: &DbNode) -> Result<DbListing, DbFailure> {
    let listing = match node {
        DbNode::Databases => conn.databases().map(DbListing::Names),
        DbNode::Schemas { database } => conn.schemas(database).map(DbListing::Names),
        DbNode::Objects { database, schema } => conn
            .objects(database, schema.as_deref())
            .map(DbListing::Objects),
        DbNode::Columns { table } => conn.columns(table).map(DbListing::Columns),
        DbNode::Table { table } => conn.columns(table).and_then(|columns| {
            let (database, schema) = (table.database.as_deref(), table.schema.as_deref());
            let parts = conn.parts(database.unwrap_or_default(), schema, Some(&table.name))?;
            Ok(DbListing::Table {
                columns,
                parts: parts.into_iter().map(|(_, part)| part).collect(),
            })
        }),
        DbNode::Collections { .. } | DbNode::Indexes { .. } => {
            return Err(super::docs::not_document(conn.kind()));
        }
    };
    listing.map_err(|e| failure(&e))
}

// ---- statements ---------------------------------------------------------------------------------

/// Make `database` the one statements run against, if it is not already. A session is one tab's, so
/// this happens once, not before every run.
fn select_database(
    conn: &mut Box<dyn Connection>,
    database: Option<&str>,
) -> Result<(), DbFailure> {
    match database.filter(|d| !d.is_empty()) {
        Some(db) if conn.current_database().as_deref() != Some(db) => {
            conn.use_database(db).map_err(|e| failure(&e))
        }
        _ => Ok(()),
    }
}

/// Layer 1: the AST check. Fails closed, naming the first rule broken.
fn gate(sql_text: &str, kind: DbKind) -> Result<(), DbFailure> {
    match sql::check_read_only(sql_text, kind.into()) {
        sql::ReadOnlyVerdict::Allowed => Ok(()),
        sql::ReadOnlyVerdict::Denied(violations) => {
            let why = violations
                .first()
                .map_or_else(|| "refused".to_string(), |v| v.message.clone());
            Err(DbFailure::new(
                DbFailureKind::ReadOnly,
                format!("read-only: {why}"),
            ))
        }
    }
}

/// Tell the driver which handle stops this run, or that it has been stopped already.
fn arm(o: &Origin, conn: &dyn Connection, query: DbQueryId) -> Result<(), DbFailure> {
    if o.runs.arm(query, conn.cancel_handle()) {
        Err(DbFailure::new(
            DbFailureKind::Cancelled,
            DbError::Cancelled.to_string(),
        ))
    } else {
        Ok(())
    }
}

/// Layer 3's log: one line per executed statement, project and connection and session and time and
/// rows beside it, the SQL cut. No connection string and no password ever reaches here.
pub(super) fn log(
    o: &Origin,
    text: &str,
    started: Instant,
    rows: Option<u64>,
    error: Option<&DbFailure>,
) {
    let cut: String = text.chars().take(LOG_CUT).collect();
    let session = o
        .session
        .map_or_else(|| "meta".to_string(), |s| s.to_string());
    tracing::info!(
        target: "kubiq_db::sql",
        project = %o.project,
        conn = %o.conn,
        session = %session,
        elapsed_ms = ms(started),
        rows = rows,
        failed = error.map(|e| e.message.as_str()),
        "{cut}"
    );
}

/// Run a row-returning statement under the three layers.
fn read(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    text: &str,
    opts: &ExecOptions,
) -> Result<ResultSet, DbFailure> {
    if opts.read_only {
        gate(text, conn.kind())?;
    }
    arm(o, &**conn, query)?;
    let started = Instant::now();
    let mut result = conn.query_with(text, opts).map_err(|e| failure(&e));
    if let (Ok(rows), Some(limit)) = (&mut result, opts.row_limit) {
        cap(rows, limit);
    }
    log(
        o,
        text,
        started,
        result.as_ref().ok().map(|r| r.rows.len() as u64),
        result.as_ref().err(),
    );
    result
}

/// Cut a result to `rows` rows and [`MAX_CELL_BYTES`] of cells, setting `truncated`.
fn cap(set: &mut ResultSet, rows: usize) {
    if set.rows.len() > rows {
        set.rows.truncate(rows);
        set.truncated = true;
    }
    let mut bytes = 0usize;
    let mut cut = None;
    for (index, row) in set.rows.iter().enumerate() {
        bytes += row.iter().map(size).sum::<usize>();
        if bytes > MAX_CELL_BYTES {
            cut = Some(index);
            break;
        }
    }
    if let Some(index) = cut {
        set.rows.truncate(index);
        set.truncated = true;
    }
}

fn size(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 1,
        Value::Int(_) | Value::Float(_) => 8,
        Value::Bytes(bytes) => bytes.len(),
        Value::Decimal(s)
        | Value::Text(s)
        | Value::Uuid(s)
        | Value::Date(s)
        | Value::Time(s)
        | Value::DateTime(s)
        | Value::DateTimeTz(s)
        | Value::Json(s) => s.len(),
    }
}

// ---- a table page -------------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn page(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    table: &TableRef,
    filter: &str,
    order_by: &str,
    limit: u32,
    offset: u64,
    count: bool,
    read_only: bool,
) -> Result<DbPage, DbFailure> {
    let kind = conn.kind();
    edit::validate_fragment(kind, filter, order_by)
        .map_err(|e| DbFailure::new(DbFailureKind::Query, e.message))?;
    select_database(conn, table.database.as_deref())?;
    let limit = (limit as usize).clamp(1, MAX_ROWS);
    let opts = ExecOptions {
        read_only: read_only || conn.is_read_only(),
        timeout: Some(META_TIMEOUT),
        row_limit: Some(limit),
        secret: false,
    };
    let columns = conn.columns(table).map_err(|e| failure(&e))?;
    let select = edit::select_table(
        kind,
        table,
        None,
        filter,
        order_by,
        limit,
        usize::try_from(offset).unwrap_or(usize::MAX),
    );
    let rows = read(o, conn, query, &select, &opts)?;
    let exact_count = if count {
        let counted = read(
            o,
            conn,
            query,
            &edit::count_table(kind, table, filter),
            &ExecOptions {
                row_limit: Some(1),
                ..opts
            },
        )?;
        counted
            .rows
            .first()
            .and_then(|row| row.first())
            .and_then(count_of)
    } else {
        None
    };
    Ok(DbPage {
        columns,
        rows,
        exact_count,
    })
}

fn count_of(value: &Value) -> Option<u64> {
    match value {
        Value::Int(n) => u64::try_from(*n).ok(),
        Value::Decimal(s) | Value::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

// ---- the SQL editor -----------------------------------------------------------------------------

/// Run a tab's statements in order, one reply each, stopping at the first failure.
#[allow(clippy::too_many_arguments)]
fn statements_run(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    session: DbSessionId,
    query: DbQueryId,
    database: Option<&str>,
    statements: &[String],
    run: DbRun,
    opts: DbRunOptions,
) -> bool {
    let read_only = opts.read_only || conn.is_read_only();
    let exec = ExecOptions {
        read_only,
        timeout: Some(
            opts.timeout_ms
                .map_or(EDITOR_TIMEOUT, Duration::from_millis),
        ),
        row_limit: Some(
            opts.row_limit
                .map_or(DEFAULT_ROWS, |n| n as usize)
                .clamp(1, MAX_ROWS),
        ),
        secret: false,
    };
    let reply =
        |index: usize, last: bool, started: Instant, result: Result<DbOutcome, DbFailure>| {
            o.say(Message::DbQueryResult {
                project_id: o.project,
                session,
                query,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                last,
                result: result.map(Box::new),
                elapsed_ms: ms(started),
            });
        };
    if statements.is_empty() {
        reply(
            0,
            true,
            Instant::now(),
            Err(DbFailure::new(DbFailureKind::Query, "no statement to run")),
        );
        return true;
    }
    let setup = select_database(conn, database);
    for (index, text) in statements.iter().enumerate() {
        let started = Instant::now();
        let result = match &setup {
            Err(failure) => Err(failure.clone()),
            Ok(()) => statement(o, conn, query, text, &run, &exec),
        };
        let failed = result.is_err();
        let lost = result
            .as_ref()
            .err()
            .is_some_and(|e| e.kind == DbFailureKind::Disconnected);
        reply(
            index,
            failed || index + 1 == statements.len(),
            started,
            result,
        );
        if lost {
            return false;
        }
        if failed {
            break;
        }
    }
    true
}

fn statement(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    text: &str,
    run: &DbRun,
    opts: &ExecOptions,
) -> Result<DbOutcome, DbFailure> {
    match run.clone() {
        DbRun::Query => {
            let class = sql::analyze(text, conn.kind().into())
                .statements
                .first()
                .map(|s| s.class);
            // The proof's rule: a read-only run goes down the query path, where the guard is; a
            // writing statement on a read-write run is executed and counted.
            let rows = matches!(
                class,
                None | Some(StatementClass::Read) | Some(StatementClass::Other)
            ) || opts.read_only;
            if rows {
                return read(o, conn, query, text, opts).map(DbOutcome::Rows);
            }
            arm(o, &**conn, query)?;
            let started = Instant::now();
            let outcome = conn.execute_with(text, opts).map_err(|e| failure(&e));
            log(
                o,
                text,
                started,
                outcome.as_ref().ok().map(|r| r.rows_affected),
                outcome.as_ref().err(),
            );
            outcome.map(|r| DbOutcome::Affected(r.rows_affected))
        }
        DbRun::Explain {
            analyze,
            buffers,
            confirmed,
            generic_plan,
            memory,
            serialize,
            timing_off,
        } => {
            // `analyze` executes the statement; a plain plan does not.
            if analyze && opts.read_only {
                gate(text, conn.kind())?;
            }
            arm(o, &**conn, query)?;
            let started = Instant::now();
            let explain = kubiq_db::ExplainOptions {
                analyze,
                buffers,
                read_only: opts.read_only,
                confirmed,
                generic_plan,
                memory,
                serialize,
                timing_off,
            };
            let plan = conn.explain_with(text, &explain).map_err(|e| failure(&e));
            log(o, text, started, None, plan.as_ref().err());
            plan.map(DbOutcome::Plan)
        }
        // A plain plan with a hypothetical index: read-only whatever the lock says, so no gate.
        DbRun::WhatIf {
            index,
            buffers,
            generic_plan,
        } => {
            arm(o, &**conn, query)?;
            let started = Instant::now();
            let explain = kubiq_db::ExplainOptions {
                buffers,
                read_only: true,
                generic_plan,
                ..Default::default()
            };
            let plan = conn
                .explain_hypothetical(text, &index, &explain)
                .map_err(|e| failure(&e));
            log(o, text, started, None, plan.as_ref().err());
            plan.map(DbOutcome::Plan)
        }
    }
}

// ---- an agent's statements ----------------------------------------------------------------------

/// Run an agent's statements in order, stopping at the first failure. The database is selected on
/// every run: the session is shared by every call the agent makes on the connection, and
/// `use_database` is sticky. Answers the results and whether the connection is still good.
fn agent_run(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    database: Option<&str>,
    statements: &[String],
    exec: &ExecOptions,
    panel: Option<&Panel>,
) -> (Vec<StmtResult>, bool) {
    if statements.is_empty() {
        let failure = DbFailure::new(DbFailureKind::Query, "no statement to run");
        if let Some(panel) = panel {
            panel.show(o, query, 0, true, 0, &Err(failure.clone()));
        }
        let result = StmtResult {
            sql: String::new(),
            kind: String::new(),
            elapsed_ms: 0,
            outcome: Err(failure),
        };
        return (vec![result], true);
    }
    let setup = select_database(conn, database);
    let mut results = Vec::with_capacity(statements.len());
    for (index, text) in statements.iter().enumerate() {
        let started = Instant::now();
        let kind = sql::analyze(text, conn.kind().into())
            .statements
            .first()
            .map(|s| s.kind.clone())
            .unwrap_or_default();
        let outcome = match &setup {
            Err(failure) => Err(failure.clone()),
            Ok(()) => statement(o, conn, query, text, &DbRun::Query, exec),
        };
        let elapsed_ms = ms(started);
        let failed = outcome.is_err();
        let lost = outcome
            .as_ref()
            .err()
            .is_some_and(|e| e.kind == DbFailureKind::Disconnected);
        if let Some(panel) = panel {
            let last = failed || index + 1 == statements.len();
            panel.show(o, query, index, last, elapsed_ms, &outcome);
        }
        results.push(StmtResult {
            sql: text.clone(),
            kind,
            elapsed_ms,
            outcome,
        });
        if lost {
            return (results, false);
        }
        if failed {
            break;
        }
    }
    (results, true)
}

// ---- row edits ----------------------------------------------------------------------------------

/// Render the batch and run it between `BEGIN` and `COMMIT`; the first error rolls the whole of it
/// back and names the statement.
fn apply_edits(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    table: &TableRef,
    edits: &[RowEdit],
) -> Result<u64, DbEditFailure> {
    let at = |index: usize, statement: &str, failure: DbFailure| DbEditFailure {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        statement: statement.to_string(),
        failure,
    };
    if conn.is_read_only() {
        return Err(at(
            0,
            "",
            DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: this connection is read-only",
            ),
        ));
    }
    let kind = conn.kind();
    let statements = edit::render_batch(kind, table, edits).map_err(|e| {
        let index = edits
            .iter()
            .position(|edit| edit::render(kind, table, edit).is_err())
            .unwrap_or(0);
        at(
            index,
            "",
            DbFailure::new(DbFailureKind::Query, e.to_string()),
        )
    })?;
    // one statement per edit, so a step's item is its edit
    let steps: Vec<Step> = statements
        .into_iter()
        .enumerate()
        .map(|(item, run)| Step {
            shown: run.clone(),
            run,
            item,
            secret: false,
            one: false,
        })
        .collect();
    if steps.is_empty() {
        return Ok(0);
    }
    let limit = Limit::Each(META_TIMEOUT);
    run_statements(
        o,
        conn,
        query,
        table.database.as_deref(),
        &steps,
        true,
        limit,
    )
}

/// How long the statements of a batch may take.
#[derive(Clone, Copy, Debug)]
enum Limit {
    /// Each statement this long: a window's batch, which its Cancel stops sooner.
    Each(Duration),
    /// The whole batch by this instant: an agent's, whose caller waits until it and a grace.
    Until(Instant),
}

impl Limit {
    /// The next statement's timeout. `None`: the batch's time is spent.
    fn next(self) -> Option<Duration> {
        match self {
            Limit::Each(each) => Some(each),
            Limit::Until(deadline) => {
                Some(deadline.saturating_duration_since(Instant::now())).filter(|d| !d.is_zero())
            }
        }
    }
}

/// One statement of a batch.
pub(super) struct Step {
    /// The text sent to the server.
    pub(super) run: String,
    /// The text logged and reported: `run`, or the masked text when `secret`.
    pub(super) shown: String,
    /// The index of the change or row edit it was rendered from.
    pub(super) item: usize,
    /// `run` carries a secret: the driver must not log it.
    pub(super) secret: bool,
    /// `run` is a definition the user wrote ([`change::runs_user_text`]): it goes through
    /// `execute_one`, which refuses a second command.
    pub(super) one: bool,
}

/// Run rendered statements on `database`: between `BEGIN` and `COMMIT` when `transactional` (the
/// first error rolls the whole batch back), else one by one in autocommit (the first error stops
/// the rest, and what ran stays). Each statement may take what `limit` leaves it; a batch whose
/// time is spent fails with `Timeout` at the next statement. `BEGIN` and `COMMIT` get what the
/// batch has left, and at least [`CONTROL_FLOOR`]. A `COMMIT` that times out or loses the
/// connection has an unknown outcome, and its failure says so. A failure carries the failing
/// step's `item` and `shown` text, never its `run` text. Answers the rows affected.
fn run_statements(
    o: &Origin,
    conn: &mut Box<dyn Connection>,
    query: DbQueryId,
    database: Option<&str>,
    steps: &[Step],
    transactional: bool,
    limit: Limit,
) -> Result<u64, DbEditFailure> {
    let at = |index: usize, statement: &str, failure: DbFailure| DbEditFailure {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        statement: statement.to_string(),
        failure,
    };
    let kind = conn.kind();
    select_database(conn, database).map_err(|f| at(0, "", f))?;

    // Databricks has no multi-statement transaction: its batch runs in autocommit.
    let transactional = transactional && kind != DbKind::Databricks;
    let begin = match kind {
        DbKind::MsSql => "BEGIN TRANSACTION",
        DbKind::MySql => "START TRANSACTION",
        // A document store never reaches a SQL batch: `connect` refuses it.
        DbKind::Postgres
        | DbKind::Sqlite
        | DbKind::Databricks
        | DbKind::MongoDb
        | DbKind::Cosmos => "BEGIN",
    };
    if transactional && let Err(error) = control(conn, begin, limit.control()) {
        rollback(conn);
        return Err(at(0, begin, failure(&error)));
    }

    let mut affected = 0u64;
    for step in steps {
        let Some(timeout) = limit.next() else {
            if transactional {
                rollback(conn);
            }
            let spent = DbFailure::new(DbFailureKind::Timeout, DbError::Timeout.to_string());
            return Err(at(step.item, &step.shown, spent));
        };
        let opts = ExecOptions {
            read_only: false,
            timeout: Some(timeout),
            row_limit: None,
            secret: step.secret,
        };
        let started = Instant::now();
        let outcome = arm(o, &**conn, query).and_then(|()| {
            let done = if step.one {
                conn.execute_one(&step.run, &opts)
            } else {
                conn.execute_with(&step.run, &opts)
            };
            done.map_err(|e| failure(&e))
        });
        log(
            o,
            &step.shown,
            started,
            outcome.as_ref().ok().map(|r| r.rows_affected),
            outcome.as_ref().err(),
        );
        match outcome {
            Ok(done) => affected += done.rows_affected,
            Err(error) => {
                if transactional {
                    rollback(conn);
                }
                return Err(at(step.item, &step.shown, error));
            }
        }
    }
    if transactional && let Err(error) = control(conn, "COMMIT", limit.control()) {
        let last = steps.last().map_or(0, |s| s.item);
        // A COMMIT with no answer in time, or on a lost connection, may have committed on the
        // server, or not: the outcome is unknown, and the failure says so.
        if matches!(
            error,
            DbError::Timeout | DbError::Cancelled | DbError::Disconnected(_)
        ) {
            rollback(conn);
            let unknown = DbFailure::new(
                DbFailureKind::Timeout,
                "COMMIT did not answer. The batch may or may not be committed. Read the data to \
                 know",
            );
            return Err(at(last, "COMMIT", unknown));
        }
        rollback(conn);
        return Err(at(last, "COMMIT", failure(&error)));
    }
    Ok(affected)
}

/// The least time `BEGIN` and `COMMIT` get, even when the batch's time is spent.
const CONTROL_FLOOR: Duration = Duration::from_secs(5);

impl Limit {
    /// The timeout of `BEGIN` or `COMMIT`: what the batch has left, and at least
    /// [`CONTROL_FLOOR`].
    fn control(self) -> Duration {
        self.next().unwrap_or_default().max(CONTROL_FLOOR)
    }
}

/// `BEGIN` or `COMMIT`, with a timeout. `ROLLBACK` takes none: a driver can set its timeout with
/// a statement of its own, which an aborted transaction refuses.
fn control(conn: &mut Box<dyn Connection>, sql: &str, timeout: Duration) -> Result<(), DbError> {
    let opts = ExecOptions {
        read_only: false,
        timeout: Some(timeout),
        row_limit: None,
        secret: false,
    };
    conn.execute_with(sql, &opts).map(|_| ())
}

fn rollback(conn: &mut Box<dyn Connection>) {
    if let Err(error) = conn.execute("ROLLBACK") {
        tracing::warn!("a rollback failed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::conn::ConnectionConfig;
    use kubiq_db::driver;

    fn file_db() -> (tempfile::TempDir, Box<dyn Connection>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.sqlite");
        driver::create_sqlite_database(&path).unwrap();
        let mut config = ConnectionConfig::new(DbKind::Sqlite);
        config.path = Some(path);
        let mut conn = driver::connect(&config).unwrap();
        conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)")
            .unwrap();
        (dir, conn)
    }

    /// Layer 2 on its own: the driver is handed `read_only`, so a write that got past layer 1 is
    /// refused by the engine.
    #[test]
    fn the_engine_refuses_a_write_that_got_past_the_parser() {
        let (_dir, mut conn) = file_db();
        let refused = conn
            .query_with("INSERT INTO t VALUES (1)", &ExecOptions::read_only())
            .unwrap_err();
        assert!(matches!(refused, DbError::ReadOnly(_) | DbError::Query(_)));
        assert_eq!(conn.query("SELECT * FROM t", None).unwrap().rows.len(), 0);
    }

    #[test]
    fn a_result_is_cut_to_its_row_cap() {
        let mut set = ResultSet {
            columns: Vec::new(),
            rows: vec![vec![Value::Int(1)]; 5],
            truncated: false,
        };
        cap(&mut set, 3);
        assert_eq!((set.rows.len(), set.truncated), (3, true));
    }

    #[test]
    fn the_parser_gate_names_the_rule() {
        let refused = gate("DELETE FROM t", DbKind::Sqlite).unwrap_err();
        assert_eq!(refused.kind, DbFailureKind::ReadOnly);
        assert!(gate("SELECT 1", DbKind::Sqlite).is_ok());
    }
}
