//! The database family as an agent reaches it: through the SQL MCP servers, never a window.
//!
//! [`AgentDb`] is a cloneable handle on the same service [`Db`](super::Db) is, for a thread that
//! is not the coordinator's — every method **blocks** until the session answered. Its sessions are
//! keyed by the agent and the connection (`Key::Agent`), reply to [`Mailbox::nowhere`] so a
//! connection state or a password prompt never reaches a window, and are dropped once idle for
//! [`IDLE`]. Only a connection whose agent access is `ro` or `rw` is visible here; a read-only run
//! applies the parser gate *and* the driver's read-only option (`jobs`' layers 1 and 2).
//!
//! The shared editors ([`super::editors`]) are reached through it too: an agent's change is
//! broadcast as `DbEditorChanged`, and a run shown in one is announced as `DbAgentRun` with its
//! results following as `DbQueryResult`, to every window.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kubiq_db::conn::DbKind;
use kubiq_db::sql;
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::{
    AdminBatch, DbAgentAccess, DbAgentSettings, DbEditFailure, DbFailure, DbFailureKind, DbListing,
    DbNode, DbOutcome, PgActivity, Principals, StructureScope, TableProps, TableRef,
};
use kubiq_proto::ids::{DbConnId, DbQueryId, DbSessionId, ProjectId};
use kubiq_proto::messages::Message;

use kubiq_proto::db::{ApplyReport, CollRef, DocEdit, DocPage, DocQuery, FieldStat, Page};

use super::docs::DocJob;
use super::editors::{EditMode, EditorReport};
use super::jobs::{Claim, Job};
use super::session::Origin;
use super::store::StoredConnection;
use super::{Inner, Key};

/// An agent's session is closed after this long without a call.
pub const IDLE: Duration = Duration::from_secs(10 * 60);
/// How much longer than its own timeout a run is waited for before it is cancelled.
const GRACE: Duration = Duration::from_secs(10);
/// A busy agent session with no job queued for this long is closed: the longest timeout an
/// agent's job can have (a backup or restore, 6 hours), plus [`IDLE`].
pub const STUCK: Duration = Duration::from_secs(6 * 60 * 60).saturating_add(IDLE);

/// A connection an agent may use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentConn {
    pub id: DbConnId,
    pub name: String,
    pub kind: DbKind,
    /// The configured database, if the connection names one.
    pub database: Option<String>,
    pub agent: DbAgentSettings,
    /// The connection itself is read-only, whatever its agent access.
    pub read_only: bool,
    /// The advanced mode is in effect (`StoredConnection::advanced`, already forced off for an
    /// engine without one and for a read-only connection). The SQL servers' advanced tools need
    /// it, and each also needs an engine that serves it (`AdminFeature::served_by`).
    pub advanced: bool,
    /// The advanced mode is in effect and serves an edition's agent tools
    /// ([`AdminFeature::Extensions`]): so far, an advanced PostgreSQL connection only. An advanced
    /// SQL Server connection reads `false` here, as it does in [`super::ReachConn::advanced`], so
    /// an edition's PostgreSQL tool never runs on it.
    pub extensions: bool,
}

/// One run an agent asks for.
#[derive(Clone, Debug)]
pub struct AgentRun {
    pub conn: DbConnId,
    /// `None` is the connection's configured database.
    pub database: Option<String>,
    pub statements: Vec<String>,
    /// Refused on a connection the agent may only read when `false`.
    pub read_only: bool,
    pub timeout: Duration,
    /// Capped at the host's own maximum.
    pub row_limit: usize,
    /// A shared editor's session to show the results in, to every window.
    pub panel: Option<DbSessionId>,
}

/// What one statement produced.
#[derive(Clone, Debug, PartialEq)]
pub struct StmtResult {
    pub sql: String,
    /// The statement's label (`"SELECT"`, `"UPDATE"`, …); empty when it did not parse.
    pub kind: String,
    pub elapsed_ms: u64,
    pub outcome: Result<DbOutcome, DbFailure>,
}

/// Where a run shown in a shared editor sends its results.
pub struct Panel {
    pub session: DbSessionId,
    pub everyone: Mailbox,
}

impl Panel {
    pub fn show(
        &self,
        o: &Origin,
        query: DbQueryId,
        index: usize,
        last: bool,
        elapsed_ms: u64,
        result: &Result<DbOutcome, DbFailure>,
    ) {
        self.everyone.send(Message::DbQueryResult {
            project_id: o.project,
            session: self.session,
            query,
            index: u32::try_from(index).unwrap_or(u32::MAX),
            last,
            result: result.clone().map(Box::new),
            elapsed_ms,
        });
    }
}

/// The agent-facing handle. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct AgentDb {
    inner: Arc<Inner>,
    everyone: Mailbox,
    /// The calls of a space: only these connections, and each only as it was when the user selected
    /// it. `None` is an agent.
    only: Option<Arc<Vec<StoredConnection>>>,
    /// The name of a session that serves one write alone ([`AgentDb::once`]).
    once: Option<Arc<str>>,
}

/// A handle whose sessions close when it goes ([`AgentDb::once`]).
pub struct Once(AgentDb);

impl std::ops::Deref for Once {
    type Target = AgentDb;
    fn deref(&self) -> &AgentDb {
        &self.0
    }
}

impl Drop for Once {
    fn drop(&mut self) {
        let end = format!("!{}", self.0.once.as_deref().unwrap_or_default());
        self.0
            .inner
            .drop_where(|key, _| matches!(key, Key::Agent(agent, _) if agent.ends_with(&end)));
    }
}

/// A name for one definition of a connection. The project can hold the list of the connections, so a
/// script can point the id of a selected connection to another server. The name then changes.
pub(crate) fn definition(project: ProjectId, conn: &StoredConnection) -> String {
    use sha2::{Digest, Sha256};
    let all = serde_json::to_vec(&(project, conn.id, &conn.config, conn.ssh)).unwrap_or_default();
    let hash = Sha256::digest(&all);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Is this the same connection to the same place, as the same user?
fn same(a: &StoredConnection, b: &StoredConnection) -> bool {
    a.id == b.id && a.config == b.config && a.ssh == b.ssh
}

impl AgentDb {
    pub(super) fn new(inner: Arc<Inner>, everyone: Mailbox) -> Self {
        Self {
            inner,
            everyone,
            only: None,
            once: None,
        }
    }

    /// The definitions of the connections that agents may use, for the user to select from.
    pub(crate) fn definitions(
        &self,
        project: ProjectId,
        project_path: &Path,
    ) -> Vec<StoredConnection> {
        let mut all = self.inner.load(project, project_path);
        all.retain(|c| c.agent.access != DbAgentAccess::None);
        all
    }

    /// The same handle for a space: it reaches only `these`, and only while each one still has the
    /// definition that it has here. A session is dialled with exactly this definition.
    pub(crate) fn only(&self, these: Vec<StoredConnection>) -> Self {
        Self {
            only: Some(Arc::new(these)),
            ..self.clone()
        }
    }

    /// The same handle with sessions of its own, which close with it. So nothing that ran before
    /// changes what a statement means, and nothing stays of it.
    pub(crate) fn once(&self) -> Once {
        Once(Self {
            once: Some(DbQueryId::generate().to_string().into()),
            ..self.clone()
        })
    }

    /// Does a space hold this handle, and may it use this connection? An agent may use each one.
    fn admits(&self, conn: &StoredConnection) -> bool {
        match &self.only {
            Some(only) => only.iter().any(|one| same(one, conn)),
            None => true,
        }
    }

    /// The project's connections an agent may see: access `ro` or `rw`, in saved order.
    pub fn connections(&self, project: ProjectId, project_path: &Path) -> Vec<AgentConn> {
        self.inner
            .load(project, project_path)
            .into_iter()
            .filter(|c| c.agent.access != DbAgentAccess::None && self.admits(c))
            .map(|c| AgentConn {
                id: c.id,
                name: c.config.name,
                kind: c.config.kind,
                database: c.config.database,
                agent: c.agent,
                read_only: c.config.read_only,
                advanced: c.advanced,
                extensions: super::reach::serves_extensions(c.advanced, c.config.kind),
            })
            .collect()
    }

    /// Run statements on one connection, in order, stopping at the first failure. Blocks for at
    /// most `run.timeout` plus a grace, after which the run is cancelled and reported `Timeout`.
    pub fn run(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        run: AgentRun,
    ) -> Vec<StmtResult> {
        let first = run.statements.first().cloned().unwrap_or_default();
        let fail = |failure: DbFailure| {
            vec![StmtResult {
                sql: first.clone(),
                kind: String::new(),
                elapsed_ms: 0,
                outcome: Err(failure),
            }]
        };
        let stored = match self.eligible(project, project_path, run.conn) {
            Ok(stored) => stored,
            Err(failure) => return fail(failure),
        };
        let may_write = stored.agent.access == DbAgentAccess::Rw && !stored.config.read_only;
        if !run.read_only && !may_write {
            return fail(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        let query = DbQueryId::generate();
        let session = run.panel.unwrap_or_else(DbSessionId::generate);
        self.inner.runs.begin_agent(session, query);
        if let Some(session) = run.panel {
            self.everyone.send(Message::DbAgentRun {
                project_id: project,
                session,
                query,
                statements: run.statements.clone(),
            });
        }
        let (reply, answer) = flume::bounded(1);
        let job = Job::Agent {
            query,
            database: run.database.or(stored.config.database),
            statements: run.statements,
            read_only: run.read_only || !may_write,
            timeout: run.timeout,
            row_limit: run.row_limit,
            panel: run.panel.map(|session| Panel {
                session,
                everyone: self.everyone.clone(),
            }),
            reply,
        };
        self.submit(agent_key, project, project_path, run.conn, run.panel, job);
        match answer.recv_timeout(run.timeout + GRACE) {
            Ok(results) => results,
            Err(_) => {
                self.inner.runs.cancel_agent(query);
                fail(DbFailure::new(
                    DbFailureKind::Timeout,
                    "the run did not answer in time and was cancelled",
                ))
            }
        }
    }

    /// The plan of one statement (the `explain` tool). `read_only` gates an analyze through the
    /// read-only check, and is forced on where the agent may only read. Blocks for at most
    /// `timeout` plus a grace, after which the run is cancelled.
    #[allow(clippy::too_many_arguments)]
    pub fn explain(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        sql: String,
        explain: kubiq_db::ExplainOptions,
        hypothetical: Option<String>,
        read_only: bool,
        timeout: Duration,
    ) -> Result<kubiq_db::Plan, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        let may_write = stored.agent.access == DbAgentAccess::Rw && !stored.config.read_only;
        let query = DbQueryId::generate();
        self.inner.runs.begin_agent(DbSessionId::generate(), query);
        let (reply, answer) = flume::bounded(1);
        let job = Job::AgentExplain {
            query,
            database: database.or(stored.config.database),
            sql,
            explain,
            hypothetical,
            read_only: read_only || !may_write,
            reply,
        };
        self.submit(agent_key, project, project_path, conn, None, job);
        answer.recv_timeout(timeout + GRACE).unwrap_or_else(|_| {
            self.inner.runs.cancel_agent(query);
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the explain did not answer in time and was cancelled",
            ))
        })
    }

    /// One node of a connection's structure tree. Blocks for at most `timeout`.
    pub fn tree(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        node: DbNode,
        timeout: Duration,
    ) -> Result<DbListing, DbFailure> {
        self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentTree { node, reply },
        );
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// A connection's structure as DBML: `database` (`None` is the connection's configured one,
    /// else the session's current one) within `scope`. Catalog reads only, on the agent's session.
    /// Blocks for at most `timeout`.
    #[allow(clippy::too_many_arguments)]
    pub fn dbml(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        scope: StructureScope,
        timeout: Duration,
    ) -> Result<String, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentDbml {
                database: database.or(stored.config.database),
                scope,
                reply,
            },
        );
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// Run a batch of advanced-mode changes on `conn`, as one unit (one transaction unless a
    /// change cannot run in one, see [`AdminBatch::is_transactional`]). The host renders the
    /// changes itself. Needs a connection of the batch's engine with the advanced mode on and
    /// agent access `rw`, and the connection must not be read-only. `timeout` is for the whole
    /// batch, from this call: each statement may take what is left of it, and a statement with
    /// no time left fails with `Timeout`, the batch rolled back when it is one transaction. With
    /// `database` `None`, a batch that holds a database-level change runs in its
    /// maintenance database (`kubiq_db::pg::objects::batch_database`), any other batch in the
    /// connection's own. Answers the statements run, or the failure with the failing change's
    /// index. Blocks for at most `timeout` plus a grace. After that the failure is `Timeout` with
    /// an empty statement, and the batch's outcome is unknown.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_changes(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        changes: AdminBatch,
        timeout: Duration,
    ) -> Result<u32, DbEditFailure> {
        let fail = |failure: DbFailure| DbEditFailure {
            index: 0,
            statement: String::new(),
            failure,
        };
        let stored = self.eligible(project, project_path, conn).map_err(fail)?;
        if stored.agent.access != DbAgentAccess::Rw || stored.config.read_only {
            return Err(fail(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            )));
        }
        let query = DbQueryId::generate();
        self.inner.runs.begin_agent(DbSessionId::generate(), query);
        let (reply, answer) = flume::bounded(1);
        // with no database named, a batch of database changes runs in the maintenance database,
        // as the object panel runs it: a rename or a drop cannot run in the database it acts on
        let pg_database = match &changes {
            AdminBatch::Pg(pg) => kubiq_db::pg::objects::batch_database(pg).map(str::to_string),
            AdminBatch::Ms(_) => None,
        };
        let database = database.or(pg_database).or(stored.config.database);
        let job = Job::AgentApply {
            query,
            database,
            changes,
            deadline: std::time::Instant::now() + timeout,
            reply,
        };
        self.submit(agent_key, project, project_path, conn, None, job);
        match answer.recv_timeout(timeout + GRACE) {
            Ok(result) => result,
            Err(_) => {
                self.inner.runs.cancel_agent(query);
                Err(fail(DbFailure::new(
                    DbFailureKind::Timeout,
                    "the changes did not answer in time. Kubiq cancelled the wait, but the \
                     outcome is unknown: some or all of the changes may have run",
                )))
            }
        }
    }

    /// Run a batch of row edits on one table of `conn`, between `BEGIN` and `COMMIT`: the window's
    /// `DbApplyEdits`, for an agent. `table.database` `None` is the connection's configured one.
    /// Needs agent access `rw` on a connection that is not read-only. Answers the rows changed, or
    /// the failing statement. Blocks for at most `timeout` plus a grace.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_edits(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        mut table: TableRef,
        edits: Vec<kubiq_proto::db::RowEdit>,
        timeout: Duration,
    ) -> Result<u64, DbEditFailure> {
        let fail = |failure: DbFailure| DbEditFailure {
            index: 0,
            statement: String::new(),
            failure,
        };
        let stored = self.eligible(project, project_path, conn).map_err(fail)?;
        if stored.agent.access != DbAgentAccess::Rw || stored.config.read_only {
            return Err(fail(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            )));
        }
        if table.database.is_none() {
            table.database = stored.config.database;
        }
        let query = DbQueryId::generate();
        self.inner.runs.begin_agent(DbSessionId::generate(), query);
        let (reply, answer) = flume::bounded(1);
        let job = Job::AgentEdits {
            query,
            table,
            edits,
            reply,
        };
        self.submit(agent_key, project, project_path, conn, None, job);
        match answer.recv_timeout(timeout + GRACE) {
            Ok(result) => result,
            Err(_) => {
                self.inner.runs.cancel_agent(query);
                Err(fail(DbFailure::new(
                    DbFailureKind::Timeout,
                    "the edits did not answer in time. Kubiq cancelled the wait, but the outcome \
                     is unknown: the edits may have run",
                )))
            }
        }
    }

    /// One page of a document query on a document connection. Runs read-only (the gate refuses a
    /// pipeline that writes) unless `read_only` is false and the agent may write. Blocks for at
    /// most `timeout` plus a grace, after which the run is cancelled.
    #[allow(clippy::too_many_arguments)]
    pub fn doc_query(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        coll: CollRef,
        query: DocQuery,
        page: Page,
        read_only: bool,
        timeout: Duration,
    ) -> Result<DocPage, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        let may_write = stored.agent.access == DbAgentAccess::Rw && !stored.config.read_only;
        let request = DbQueryId::generate();
        self.inner
            .runs
            .begin_agent(DbSessionId::generate(), request);
        let (reply, answer) = flume::bounded(1);
        let job = DocJob::AgentQuery {
            request,
            coll,
            query,
            page,
            read_only: read_only || !may_write,
            reply,
        };
        self.submit(agent_key, project, project_path, conn, None, Job::Doc(job));
        answer.recv_timeout(timeout + GRACE).unwrap_or_else(|_| {
            self.inner.runs.cancel_agent(request);
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the query did not answer in time and was cancelled",
            ))
        })
    }

    /// The field paths of up to `sample` documents of a collection. Blocks for at most
    /// `timeout`.
    #[allow(clippy::too_many_arguments)]
    pub fn doc_schema(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        coll: CollRef,
        sample: u32,
        timeout: Duration,
    ) -> Result<Vec<FieldStat>, DbFailure> {
        self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        let job = DocJob::AgentSchema {
            coll,
            sample,
            reply,
        };
        self.submit(agent_key, project, project_path, conn, None, Job::Doc(job));
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// Insert, replace or delete documents by id. Needs agent access `rw` on a connection that is
    /// not read-only. Blocks for at most `timeout` plus a grace.
    #[allow(clippy::too_many_arguments)]
    pub fn doc_apply(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        coll: CollRef,
        edits: Vec<DocEdit>,
        timeout: Duration,
    ) -> Result<ApplyReport, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        if stored.agent.access != DbAgentAccess::Rw || stored.config.read_only {
            return Err(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        let request = DbQueryId::generate();
        self.inner
            .runs
            .begin_agent(DbSessionId::generate(), request);
        let (reply, answer) = flume::bounded(1);
        let job = DocJob::AgentApply {
            request,
            coll,
            edits,
            reply,
        };
        self.submit(agent_key, project, project_path, conn, None, Job::Doc(job));
        answer.recv_timeout(timeout + GRACE).unwrap_or_else(|_| {
            self.inner.runs.cancel_agent(request);
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the edits did not answer in time. Kubiq cancelled the wait, but the outcome is \
                 unknown: the edits may have run",
            ))
        })
    }

    /// The principals of an advanced connection: PostgreSQL every role, SQL Server the logins and
    /// server roles and the users and roles of `database` (`None`: the connection's own). Blocks
    /// for at most `timeout`.
    pub fn roles(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        timeout: Duration,
    ) -> Result<Principals, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        let database = database.or(stored.config.database);
        let (reply, answer) = flume::bounded(1);
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentRoles { database, reply },
        );
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// Every tablespace of an advanced PostgreSQL connection. Blocks for at most `timeout`.
    pub fn tablespaces(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        timeout: Duration,
    ) -> Result<kubiq_proto::db::PgTablespaces, DbFailure> {
        self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        let job = Job::AgentTablespaces { reply };
        self.submit(agent_key, project, project_path, conn, None, job);
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// Every server setting of an advanced PostgreSQL connection. Blocks for at most `timeout`.
    pub fn settings(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        timeout: Duration,
    ) -> Result<Vec<kubiq_proto::db::PgSetting>, DbFailure> {
        self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        let job = Job::AgentSettings { reply };
        self.submit(agent_key, project, project_path, conn, None, job);
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// One round of the Activity panel of an advanced PostgreSQL connection: sessions, locks,
    /// prepared transactions and counters, narrowed to `database` when given. Blocks for at most
    /// `timeout`.
    pub fn activity(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        timeout: Duration,
    ) -> Result<Box<PgActivity>, DbFailure> {
        self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentActivity { database, reply },
        );
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// Cancel the query of backend `pid`, or end its session when `terminate`. Needs agent access
    /// `rw` on a connection that is not read-only, and the advanced mode. `backend_start`, when
    /// given, must still be the target's start. Answers whether the server sent the signal.
    /// Blocks for at most `timeout`. A signal that has not started by then never runs. One that
    /// has started is waited for once more.
    #[allow(clippy::too_many_arguments)]
    pub fn signal_backend(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        pid: i32,
        terminate: bool,
        backend_start: Option<String>,
        timeout: Duration,
    ) -> Result<bool, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        if stored.agent.access != DbAgentAccess::Rw || stored.config.read_only {
            return Err(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        let (reply, answer) = flume::bounded(1);
        let claim = Claim::default();
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentSignal {
                pid,
                terminate,
                backend_start,
                claim: claim.clone(),
                reply,
            },
        );
        if let Ok(result) = answer.recv_timeout(timeout) {
            return result;
        }
        if claim.abandon() {
            return Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time; nothing was signalled",
            ));
        }
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the signal was sent to the server, but no answer came in time; it may have run",
            ))
        })
    }

    /// One maintenance statement, on the agents' admin session of an advanced PostgreSQL
    /// connection the agent may write. Blocks until it ends. `database` `None` is the connection's
    /// configured one. Past `timeout` the statement is cancelled and the report says so.
    ///
    /// All agents share one admin session per connection, so a job waits behind another agent's.
    /// The wait counts against `timeout`: the statement itself runs under `statement_timeout`,
    /// and the caller stops waiting at `timeout` plus a grace from the call.
    #[allow(clippy::too_many_arguments)]
    pub fn maintenance(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        target: kubiq_proto::db::MaintenanceTarget,
        action: kubiq_proto::db::MaintenanceAction,
        timeout: Duration,
    ) -> super::maintenance::MaintenanceReport {
        let refused = super::maintenance::MaintenanceReport::refused;
        let stored = match self.eligible(project, project_path, conn) {
            Ok(stored) => stored,
            Err(failure) => return refused(failure),
        };
        if stored.agent.access != DbAgentAccess::Rw || stored.config.read_only {
            return refused(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        let database = database.or(stored.config.database);
        let job = kubiq_proto::ids::DbJobId::generate();
        let query = self.inner.runs.begin_job(None, job);
        let (reply, answer) = flume::bounded(1);
        self.reap();
        self.inner.submit_to(
            &Mailbox::nowhere(),
            project_path,
            Key::Admin(None, conn),
            project,
            conn,
            None,
            Job::Maintenance(super::maintenance::Maintenance {
                job,
                query,
                database,
                target,
                action,
                timeout: Some(timeout),
                reply: Some(reply),
            }),
        );
        if let Ok(report) = answer.recv_timeout(timeout + GRACE) {
            return report;
        }
        self.inner.runs.cancel_job(None, job);
        answer.recv_timeout(GRACE).unwrap_or_else(|_| {
            refused(DbFailure::new(
                DbFailureKind::Timeout,
                "the job did not end in time; it was cancelled, and what it did may stay",
            ))
        })
    }

    /// An agent's import or export ([`super::copy`]), on the agents' admin session of an advanced
    /// PostgreSQL connection. `path` is already resolved inside the project. An export needs only
    /// read access, an import `rw`. An import with a `digest` fails unless the bytes it sends hash
    /// to it ([`super::copy::Copy::digest`]). Blocks for at most `timeout` and a grace.
    #[allow(clippy::too_many_arguments)]
    pub fn copy(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: Option<String>,
        spec: kubiq_proto::db::CopySpec,
        path: std::path::PathBuf,
        digest: Option<Vec<u8>>,
        timeout: Duration,
    ) -> super::copy::CopyReport {
        let refused = super::copy::CopyReport::refused;
        let stored = match self.eligible(project, project_path, conn) {
            Ok(stored) => stored,
            Err(failure) => return refused(failure),
        };
        let import = spec.direction == kubiq_proto::db::CopyDirection::Import;
        if import && (stored.agent.access != DbAgentAccess::Rw || stored.config.read_only) {
            return refused(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        let database = database.or(stored.config.database);
        let job = kubiq_proto::ids::DbJobId::generate();
        let query = self.inner.runs.begin_job(None, job);
        let (reply, answer) = flume::bounded(1);
        self.reap();
        self.inner.submit_to(
            &Mailbox::nowhere(),
            project_path,
            Key::Admin(None, conn),
            project,
            conn,
            None,
            Job::Copy(super::copy::Copy {
                job,
                query,
                database,
                spec,
                path,
                timeout: Some(timeout),
                reply: Some(reply),
                digest,
            }),
        );
        if let Ok(report) = answer.recv_timeout(timeout + GRACE) {
            return report;
        }
        self.inner.runs.cancel_job(None, job);
        answer.recv_timeout(GRACE).unwrap_or_else(|_| {
            refused(DbFailure::new(
                DbFailureKind::Timeout,
                "the copy did not end in time; it was stopped",
            ))
        })
    }

    /// Where a backup or restore tool would connect, as the connection is saved: for the confirm's
    /// preview. The run connects through the session's dial, an SSH tunnel's port included.
    pub fn endpoint(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: &str,
    ) -> Result<kubiq_db::pg::dump::Endpoint, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        super::utility::endpoint(&stored.config, database)
    }

    /// A backup or a restore of `database`, on the agents' admin session of an advanced
    /// PostgreSQL connection the agent may write. `file` is relative to the project's folder and
    /// must land inside it ([`crate::files::path`]). A backup's file must not exist yet. A restore's
    /// file must be an archive, not a plain SQL script. Blocks
    /// until the tool ends. Past `timeout` the tool is killed and the report says so.
    #[allow(clippy::too_many_arguments)]
    pub fn utility(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: String,
        file: &str,
        task: super::utility::Task,
        timeout: Duration,
    ) -> super::maintenance::MaintenanceReport {
        self.utility_from(
            project,
            project_path,
            conn,
            database,
            file,
            None,
            task,
            timeout,
        )
    }

    /// [`Self::utility`], the tool reading `copy` in place of `file`: a private copy of the
    /// archive the caller made and checked ([`super::utility::Scratch::copy_of`]), and the folder
    /// it is in. The job owns the folder, so the copy stays until the tool ends, after a timeout
    /// too. `file` is still checked to be inside the project.
    #[allow(clippy::too_many_arguments)]
    pub fn utility_from(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        database: String,
        file: &str,
        copy: Option<(super::utility::Scratch, PathBuf)>,
        task: super::utility::Task,
        timeout: Duration,
    ) -> super::maintenance::MaintenanceReport {
        let refused = super::maintenance::MaintenanceReport::refused;
        let stored = match self.eligible(project, project_path, conn) {
            Ok(stored) => stored,
            Err(failure) => return refused(failure),
        };
        if stored.agent.access != DbAgentAccess::Rw || stored.config.read_only {
            return refused(DbFailure::new(
                DbFailureKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        // Inside the project, every symlink followed. A backup may make its folders there.
        let resolved = match &task {
            super::utility::Task::Backup(_) => {
                crate::files::path::resolve_for_create(project_path, file)
            }
            super::utility::Task::Restore(_) => crate::files::path::resolve(project_path, file),
        };
        let shown = file.to_string();
        let (file, copy) = match resolved {
            Ok(file) => match copy {
                Some((scratch, made)) => (made, Some((scratch, shown))),
                None => (file, None),
            },
            Err(error) => {
                return refused(DbFailure::new(
                    DbFailureKind::Config,
                    format!("the file must be inside the project's folder: {error}"),
                ));
            }
        };
        // An agent's backup never replaces a file: the confirm did not say it would.
        if matches!(task, super::utility::Task::Backup(_)) && file.exists() {
            return refused(DbFailure::new(
                DbFailureKind::Config,
                format!("{} is already there; choose a new file", file.display()),
            ));
        }
        // An agent restores an archive only: a script's statements go through the SQL tools.
        if matches!(task, super::utility::Task::Restore(_))
            && super::utility::what_file(&file).ok() == Some(kubiq_db::pg::dump::Archive::PlainSql)
        {
            return refused(DbFailure::new(
                DbFailureKind::Unsupported,
                "an agent restores an archive only; run a SQL file's statements with execute",
            ));
        }
        let job = kubiq_proto::ids::DbJobId::generate();
        let query = self.inner.runs.begin_job(None, job);
        let (reply, answer) = flume::bounded(1);
        self.reap();
        self.inner.submit_to(
            &Mailbox::nowhere(),
            project_path,
            Key::Utility(None, conn),
            project,
            conn,
            None,
            Job::Utility(super::utility::Utility {
                job,
                query,
                database,
                file,
                task,
                timeout: Some(timeout),
                reply: Some(reply),
                copy,
            }),
        );
        if let Ok(report) = answer.recv_timeout(timeout + GRACE) {
            return report;
        }
        self.inner.runs.cancel_job(None, job);
        answer.recv_timeout(GRACE).unwrap_or_else(|_| {
            refused(DbFailure::new(
                DbFailureKind::Timeout,
                "the job did not end in time; it was stopped",
            ))
        })
    }

    /// The property tabs of one table (`table.database` `None` is the connection's configured
    /// one), for an advanced PostgreSQL connection. Blocks for at most `timeout`.
    pub fn table_props(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        mut table: TableRef,
        timeout: Duration,
    ) -> Result<Box<TableProps>, DbFailure> {
        let stored = self.eligible(project, project_path, conn)?;
        if table.database.is_none() {
            table.database = stored.config.database;
        }
        let (reply, answer) = flume::bounded(1);
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentTableProps { table, reply },
        );
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    /// The properties of a database, a schema, a view, a sequence or a function, for an agent.
    #[allow(clippy::too_many_arguments)]
    pub fn object_props(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        object: kubiq_proto::db::PgObjectRef,
        timeout: Duration,
    ) -> Result<Box<kubiq_proto::db::PgObjectProps>, DbFailure> {
        self.eligible(project, project_path, conn)?;
        let (reply, answer) = flume::bounded(1);
        self.submit(
            agent_key,
            project,
            project_path,
            conn,
            None,
            Job::AgentObjectProps { object, reply },
        );
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            Err(DbFailure::new(
                DbFailureKind::Timeout,
                "the connection did not answer in time",
            ))
        })
    }

    // ---- the shared editors ---------------------------------------------------------------------

    /// Open (or create) the agent's editor `name` on `conn`; `sql`, when given, replaces its text.
    /// Broadcasts `DbEditorChanged` when anything changed, revealing the tab when it is new.
    #[allow(clippy::too_many_arguments)]
    pub fn open_editor(
        &self,
        agent_key: &str,
        agent_title: &str,
        project: ProjectId,
        name: &str,
        conn: DbConnId,
        database: Option<String>,
        sql: Option<String>,
    ) -> EditorReport {
        let (report, touched) =
            self.inner
                .editors
                .open(agent_key, agent_title, project, name, conn, database, sql);
        if touched {
            self.changed(project, &report, report.created);
        }
        report
    }

    /// The agent's editor `name`, if it has one.
    pub fn read_editor(
        &self,
        agent_key: &str,
        project: ProjectId,
        name: &str,
    ) -> Option<EditorReport> {
        self.inner.editors.read(agent_key, project, name)
    }

    /// Replace the text of the agent's editor `name` under `mode`. `NotFound` when it has none.
    pub fn edit_editor(
        &self,
        agent_key: &str,
        agent_title: &str,
        project: ProjectId,
        name: &str,
        sql: String,
        mode: EditMode,
    ) -> Result<EditorReport, DbFailure> {
        let (report, touched) = self
            .inner
            .editors
            .edit(agent_key, agent_title, project, name, sql, mode)
            .ok_or_else(|| no_editor(name))?;
        if touched {
            self.changed(project, &report, false);
        }
        Ok(report)
    }

    /// Run the agent's editor `name` as it now stands, shown in its tab: its text split into
    /// statements, on its connection and database.
    #[allow(clippy::too_many_arguments)]
    pub fn run_editor(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        name: &str,
        read_only: bool,
        timeout: Duration,
        row_limit: usize,
    ) -> Result<Vec<StmtResult>, DbFailure> {
        let editor = self
            .inner
            .editors
            .get(agent_key, project, name)
            .ok_or_else(|| no_editor(name))?;
        let kind = self
            .eligible(project, project_path, editor.conn)?
            .config
            .kind;
        Ok(self.run(
            agent_key,
            project,
            project_path,
            AgentRun {
                conn: editor.conn,
                database: editor.database,
                statements: split(&editor.text, kind),
                read_only,
                timeout,
                row_limit,
                panel: Some(editor.session),
            },
        ))
    }

    /// Broadcast a message to every window: the plan tools' `DbPlanAgent`.
    pub fn announce(&self, message: Message) {
        self.everyone.send(message);
    }

    fn changed(&self, project: ProjectId, report: &EditorReport, reveal: bool) {
        self.everyone.send(Message::DbEditorChanged {
            project_id: project,
            editor: Box::new(report.editor.clone()),
            reveal,
        });
    }

    /// The saved connection, if an agent may use it at all.
    fn eligible(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
    ) -> Result<StoredConnection, DbFailure> {
        self.inner
            .load(project, project_path)
            .into_iter()
            .find(|c| c.id == conn && c.agent.access != DbAgentAccess::None && self.admits(c))
            .ok_or_else(|| {
                DbFailure::new(
                    DbFailureKind::NotFound,
                    "no connection open to agents has that id",
                )
            })
    }

    /// Close the agents' sessions, theirs and the shared admin and utility ones, idle for
    /// [`IDLE`]. A session with a job queued or running is kept: a job that outlives [`IDLE`]
    /// keeps its session, so the next job queues behind it rather than dial a second one. A busy
    /// session with no job queued for [`STUCK`] is closed all the same: its job outlived any
    /// timeout an agent can give, so it is stuck. The close stops a running tool, and the next
    /// job dials a new session.
    fn reap(&self) {
        self.inner.drop_where(|key, held| {
            let quiet = held.used.elapsed();
            matches!(
                key,
                Key::Agent(..) | Key::Admin(None, _) | Key::Utility(None, _)
            ) && (held.idle() && quiet > IDLE || quiet > STUCK)
        });
        self.inner.reap_signals();
    }

    fn submit(
        &self,
        agent_key: &str,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
        panel: Option<DbSessionId>,
        job: Job,
    ) {
        self.reap();
        let only = self.only.as_ref();
        let pin = only.and_then(|all| all.iter().find(|one| one.id == conn).cloned());
        let mut key = agent_key.to_string();
        if let Some(pin) = &pin {
            key = format!("{key}#{}", definition(project, pin));
        }
        if let Some(once) = &self.once {
            key = format!("{key}!{once}");
        }
        self.inner.submit_in(
            &Mailbox::nowhere(),
            project_path,
            None,
            Key::Agent(key, conn),
            project,
            conn,
            panel,
            pin.map(Box::new),
            job,
        );
    }
}

fn no_editor(name: &str) -> DbFailure {
    DbFailure::new(
        DbFailureKind::NotFound,
        format!("no query editor is called {name:?}"),
    )
}

/// A script cut into its statements, as the parser sees them.
pub fn split(text: &str, kind: DbKind) -> Vec<String> {
    sql::analyze(text, kind.into())
        .statements
        .into_iter()
        .map(|s| text[s.byte_range].to_string())
        .filter(|s| !s.trim().is_empty())
        .collect()
}

/// The MCP threads share one handle.
const _: fn() = || {
    fn check<T: Send + Sync>() {}
    check::<AgentDb>();
};
