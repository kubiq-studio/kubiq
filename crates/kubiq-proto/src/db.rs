//! A project's databases: the records the database family carries, and the model they are made of.
//!
//! The model — a connection's configuration, a typed cell, a result set, a table reference, a row
//! edit, a plan — is defined once, in `kubiq-db`, and re-exported here; defining it a second time
//! for the wire is the drift this avoids. What is below is the contract's own: how a saved
//! connection is told to the interface, how a password is edited without ever being read back, which
//! node of the structure tree is asked for, how one statement ran, and why one did not.
//!
//! **Nothing here holds a decrypted password towards the interface.** A [`DbConnection`] carries a
//! [`PasswordState`] and its `config.password` is always `None`; plaintext crosses the bus only
//! towards the host, in a [`crate::messages::Secret`].

use serde::{Deserialize, Serialize};

use crate::ids::{DbConnId, DbPlanId, DbSessionId, SshProfileId};
use crate::messages::Secret;

pub use kubiq_db::admin::{AdminBatch, Principals, TableProps};
pub use kubiq_db::conn::{ConnectionConfig, DbKind, SslMode};
pub use kubiq_db::dbml::StructureScope;
pub use kubiq_db::doc::{
    ApplyReport, CollKind, CollRef, CollectionInfo, Doc, DocCaps, DocEdit, DocPage, DocQuery,
    FieldStat, IndexInfo, Page,
};
pub use kubiq_db::edit::RowEdit;
pub use kubiq_db::pg::PgRole;
pub use kubiq_db::pg::activity::{PgActivity, TopSort};
pub use kubiq_db::pg::change::PgChange;
pub use kubiq_db::pg::copy::{
    CopyDirection, CopyFormat, CopyOptions, CopyOutcome, CopySource, CopySpec, ForceColumns,
};
pub use kubiq_db::pg::dump::{
    DumpContent, DumpFormat, DumpOptions, FoundTool, RestoreFile, RestoreOptions, Section,
    Statistics, TocEntry, Tool,
};
pub use kubiq_db::pg::maintenance::{
    AnalyzeOptions, ClusterOptions, IndexCleanup, MaintenanceAction, MaintenanceTarget, PgNotice,
    ReindexOptions, VacuumOptions,
};
pub use kubiq_db::pg::objects::{PgObjectProps, PgObjectRef};
pub use kubiq_db::pg::{PgSetting, PgTablespace, PgTablespaces};
pub use kubiq_db::value::{DataType, Value};
pub use kubiq_db::{
    ColumnMeta, DbObject, ExecOutcome, ObjectKind, PartKind, Plan, PlanFormat, PlanNode, ResultSet,
    TablePart, TableRef,
};

/// Whether the host holds a password for a connection, and where.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PasswordState {
    /// None filed and none needed — a file database, integrated auth, or a server that asks for no
    /// password.
    #[default]
    None,
    /// Filed, sealed under this install's key.
    Saved,
    /// Was filed, and cannot be opened: the key is gone or the ciphertext does not verify. The next
    /// use answers [`DbConnState::NeedsPassword`] — a prompt, never an error.
    Missing,
    /// Held in the host's memory for this run only: the keychain was unusable, or the user chose
    /// not to remember it.
    Session,
}

/// One saved connection as the interface is told about it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DbConnection {
    pub id: DbConnId,
    /// `config.password` is always `None` here, towards the interface.
    pub config: ConnectionConfig,
    pub password: PasswordState,
    /// What an agent may do with this connection. Absent in an older record: no access.
    #[serde(default)]
    pub agent: DbAgentSettings,
    /// The SSH profile (app settings) the host tunnels this connection through — a reference,
    /// never credential material. Absent in an older record: a direct connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshProfileId>,
    /// The advanced mode (`advanced = true` in `db.toml`). Off by default, PostgreSQL and SQL
    /// Server only, and never on a read-only connection: [`DbConnection::is_advanced`] is the test.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advanced: bool,
}

impl DbConnection {
    /// Whether the advanced mode is in effect: switched on, an engine that has one
    /// ([`engine_has_advanced`]), and not read-only. What each engine serves is
    /// [`AdminFeature::served_by`].
    pub fn is_advanced(&self) -> bool {
        self.advanced && engine_has_advanced(self.config.kind) && !self.config.read_only
    }

    /// Whether the advanced mode is in effect and its engine serves `feature`: the one test the
    /// interface asks before it draws, offers or sends an advanced feature.
    pub fn serves(&self, feature: AdminFeature) -> bool {
        self.is_advanced() && feature.served_by(self.config.kind)
    }
}

/// Whether `kind` has an advanced mode at all: PostgreSQL and SQL Server.
pub fn engine_has_advanced(kind: DbKind) -> bool {
    match kind {
        DbKind::Postgres | DbKind::MsSql => true,
        DbKind::MySql | DbKind::Sqlite | DbKind::Databricks | DbKind::MongoDb | DbKind::Cosmos => {
            false
        }
    }
}

/// One feature of the advanced mode. [`AdminFeature::served_by`] says which engines have it: the
/// interface draws, offers and sends a feature only for those, and the host refuses the others
/// with `Unsupported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdminFeature {
    /// The table property tab ([`crate::messages::Message::DbTableProps`]).
    TableProps,
    /// The principals panel ([`crate::messages::Message::DbRoles`]): PostgreSQL roles, SQL
    /// Server logins and users.
    Principals,
    /// A batch of structured changes ([`crate::messages::Message::DbAdminApply`]).
    Apply,
    /// The properties and DDL of a database, a schema, a view, a sequence or a function
    /// ([`crate::messages::Message::DbObjectProps`]), and New database and New schema.
    ObjectProps,
    /// The Activity panel and its signals.
    Activity,
    /// The Settings panel.
    Settings,
    /// The Tablespaces panel.
    Tablespaces,
    /// The Maintenance dialog (`VACUUM`, `ANALYZE`, `REINDEX`, `CLUSTER`).
    Maintenance,
    /// Import and export over `COPY`.
    Copy,
    /// Backup and restore over the client tools.
    Backup,
    /// The rows and entries an edition adds (`ext::db_admin` in the interface, `DbReach` on the
    /// host): every one so far is PostgreSQL's.
    Extensions,
}

impl AdminFeature {
    /// Whether an advanced connection of `kind` has this feature. SQL Server has the table
    /// properties, the principals, the change batch and the Activity panel so far.
    pub fn served_by(self, kind: DbKind) -> bool {
        match kind {
            DbKind::Postgres => true,
            DbKind::MsSql => match self {
                AdminFeature::TableProps
                | AdminFeature::Principals
                | AdminFeature::Apply
                | AdminFeature::Activity => true,
                AdminFeature::ObjectProps
                | AdminFeature::Settings
                | AdminFeature::Tablespaces
                | AdminFeature::Maintenance
                | AdminFeature::Copy
                | AdminFeature::Backup
                | AdminFeature::Extensions => false,
            },
            DbKind::MySql
            | DbKind::Sqlite
            | DbKind::Databricks
            | DbKind::MongoDb
            | DbKind::Cosmos => false,
        }
    }

    /// The feature's name, for a refusal: "The SQL Server advanced mode has no {label}."
    pub fn label(self) -> &'static str {
        match self {
            AdminFeature::TableProps => "table properties",
            AdminFeature::Principals => "principals panel",
            AdminFeature::Apply => "structured changes",
            AdminFeature::ObjectProps => "object properties",
            AdminFeature::Activity => "Activity panel",
            AdminFeature::Settings => "Settings panel",
            AdminFeature::Tablespaces => "tablespaces",
            AdminFeature::Maintenance => "maintenance",
            AdminFeature::Copy => "import and export",
            AdminFeature::Backup => "backup and restore",
            AdminFeature::Extensions => "edition features",
        }
    }
}

/// What an agent may do with a connection, through the SQL MCP servers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbAgentAccess {
    /// Invisible to agents.
    #[default]
    None,
    /// Read-only queries.
    Ro,
    /// Read and write.
    Rw,
}

/// A connection's agent-facing settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbAgentSettings {
    #[serde(default)]
    pub access: DbAgentAccess,
    /// The connection an agent gets when it names none. At most one per project, and never at
    /// [`DbAgentAccess::None`].
    #[serde(default)]
    pub default: bool,
    /// What the connection is for, as an agent reads it.
    #[serde(default)]
    pub description: String,
}

/// A named query editor shared between the user and an agent. Lives in the host's memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbEditor {
    pub name: String,
    /// The session its statements run in.
    pub session: DbSessionId,
    pub conn: DbConnId,
    pub database: Option<String>,
    pub text: String,
    /// Bumped on every change to `text`.
    pub rev: u64,
    /// The agent that controls it, as the host keys agents; `None` for a user's own editor.
    pub agent_key: Option<String>,
    /// That agent's title, for the mark on the tab.
    pub agent_title: Option<String>,
}

/// The longest plan text the host keeps for agents, in bytes.
pub const MAX_SHARED_PLAN: usize = 4 * 1024 * 1024;

/// One PostgreSQL plan the host keeps for agents (`inbox-postgres-advanced.md` §12): the text as
/// it came, in its own format, and what it is of. A redacted plan has `$n` in place of literals.
/// The host refuses a `raw` longer than [`MAX_SHARED_PLAN`]. After the first
/// [`Message::DbPlanAgent`](crate::messages::Message::DbPlanAgent) for a plan, `raw` is empty
/// unless the message reveals the plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbPlanShared {
    pub id: DbPlanId,
    pub title: String,
    /// The statement, empty when it is not known.
    pub sql: String,
    pub raw: String,
    /// The connection it was captured on, `None` for a pasted plan.
    pub conn: Option<DbConnId>,
    pub database: Option<String>,
    pub redacted: bool,
}

/// An agent's note on one node of a plan (`annotate_plan`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbPlanNote {
    /// The node id (pre-order); `None` for the whole plan.
    pub node: Option<u32>,
    pub text: String,
    /// The agent's title.
    pub agent: String,
}

/// What a proposal changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbProposalKind {
    Index,
    Rewrite,
    Analyze,
    Vacuum,
    Setting,
}

impl DbProposalKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Rewrite => "rewrite",
            Self::Analyze => "analyze",
            Self::Vacuum => "vacuum",
            Self::Setting => "setting",
        }
    }
}

/// An agent's proposal on a plan (`propose`). It changes nothing: the user applies it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbPlanProposal {
    /// From 1, per plan.
    pub id: u32,
    pub kind: DbProposalKind,
    pub sql: String,
    pub reason: String,
    /// The ids of the findings it answers (their place in the plan's findings list).
    pub findings: Vec<u32>,
    /// The agent's title.
    pub agent: String,
    /// The proposing agent's conversation: the one told when the user settles it. `None` for a
    /// terminal pane.
    #[serde(default)]
    pub agent_id: Option<crate::work::AgentId>,
}

/// A plan as agents left it: the plan, the agent bound to it, its notes and its open proposals.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbPlanAgentState {
    pub plan: DbPlanShared,
    /// The bound agent's title, empty while no agent has touched the plan.
    pub agent_title: String,
    /// The bound agent's conversation: the window's "Ask agent" prompts it again.
    pub agent: Option<crate::work::AgentId>,
    pub notes: Vec<DbPlanNote>,
    pub proposals: Vec<DbPlanProposal>,
}

/// What a form does to a connection's password. The password field is write-only: it sends
/// `Keep` unless the user typed (`Set`) or pressed *Forget password* (`Clear`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretEdit {
    /// Leave the saved one as it is. In a Test, use the saved one host-side.
    Keep,
    /// Replace it. Material, so a [`Secret`]: never printed.
    Set(Secret),
    /// Forget it.
    Clear,
}

/// Whether this install can seal a password at all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbKeystore {
    Ready,
    /// The OS keychain is unusable; nothing is written to disk and a typed password lives in the
    /// host's memory for the run. The sentence says why.
    Unavailable(String),
}

/// A node of the structure tree the interface asks the children of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbNode {
    /// The top level of the connection.
    Databases,
    Schemas {
        database: String,
    },
    /// Tables, views and the rest of one database; `schema` is `None` exactly when the engine has
    /// no schema level.
    Objects {
        database: String,
        schema: Option<String>,
    },
    Columns {
        table: TableRef,
    },
    /// The columns of a table, a view or a synonym, and what else it has.
    Table {
        table: TableRef,
    },
    /// A document store's collections (MongoDB) or containers (Cosmos DB) of one database. A
    /// document connection's tree is `Databases` → `Collections` → `Indexes`, with no schema
    /// level ([`DbKind::is_document`]).
    Collections {
        database: String,
    },
    /// The indexes of one collection of a document store.
    Indexes {
        coll: CollRef,
    },
}

/// The children of a [`DbNode`], in the shape that node has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DbListing {
    /// Answer to `Databases` and `Schemas`.
    Names(Vec<String>),
    /// Answer to `Objects`.
    Objects(Vec<DbObject>),
    /// Answer to `Columns`.
    Columns(Vec<ColumnMeta>),
    /// Answer to `Table`: the columns, then the constraints, indexes and triggers the engine
    /// lists ([`PartKind`] order).
    Table {
        columns: Vec<ColumnMeta>,
        parts: Vec<TablePart>,
    },
    /// Answer to `Collections`.
    Collections(Vec<CollectionInfo>),
    /// Answer to `Indexes`.
    Indexes(Vec<IndexInfo>),
}

/// What a SQL run does with its statements.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbRun {
    Query,
    /// `analyze` executes the statement in a transaction that is rolled back. `buffers` asks
    /// PostgreSQL for block counts. A PostgreSQL plan is always `FORMAT JSON` with the options
    /// its version accepts (`kubiq_db::pg::plan::explain_options`).
    Explain {
        analyze: bool,
        #[serde(default)]
        buffers: bool,
        /// The user confirmed that the analyze may write. An analyze inside an open read-write
        /// transaction without it fails with [`DbFailureKind::NeedsConfirm`].
        #[serde(default)]
        confirmed: bool,
        /// The plan analyzer's version-gated options (`kubiq_db::pg::plan::capture::ExplainGates`):
        /// `GENERIC_PLAN`, `MEMORY`, `SERIALIZE` and `TIMING OFF`. The host leaves out an option
        /// the server does not take.
        #[serde(default)]
        generic_plan: bool,
        #[serde(default)]
        memory: bool,
        #[serde(default)]
        serialize: bool,
        #[serde(default)]
        timing_off: bool,
    },
    /// PostgreSQL with HypoPG: the plain plan of each statement as if `index` (one
    /// `CREATE INDEX`) existed, without building it (`kubiq_db::pg::plan::hypo`). It runs
    /// read-only whatever the lock says, and the answer is [`DbOutcome::Plan`].
    WhatIf {
        index: String,
        #[serde(default)]
        buffers: bool,
        #[serde(default)]
        generic_plan: bool,
    },
}

/// How one run is limited. The host caps `row_limit` and fills the rest in when absent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbRunOptions {
    /// The tab's lock; a read-only connection is read-only whatever this says.
    pub read_only: bool,
    pub timeout_ms: Option<u64>,
    pub row_limit: Option<u32>,
}

/// What one statement produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DbOutcome {
    Rows(ResultSet),
    /// Rows affected by a statement that returns none.
    Affected(u64),
    Plan(Plan),
}

/// One page of a table, with the table's own columns (primary key and defaults filled, which a
/// result's columns do not carry).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DbPage {
    pub columns: Vec<ColumnMeta>,
    pub rows: ResultSet,
    /// `count(*)`, only when the page was asked with `count: true` and it finished.
    pub exact_count: Option<u64>,
}

/// Why a database act did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbFailureKind {
    Config,
    Connect,
    Query,
    ReadOnly,
    Cancelled,
    Timeout,
    /// The connection needs a password the host does not hold. Answered with `DbPassword`.
    NeedsPassword,
    NotFound,
    Disconnected,
    Unsupported,
    /// This host was built without the drivers.
    Unavailable,
    /// Nothing ran: the call needs the user's confirm first (an `EXPLAIN ANALYZE` inside an open
    /// read-write transaction). The caller asks, then sends it again confirmed.
    NeedsConfirm,
}

/// A failure, with the sentence to print.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbFailure {
    pub kind: DbFailureKind,
    pub message: String,
    /// Where in the statement the server pointed, as a character offset, when it did.
    #[serde(default)]
    pub position: Option<u32>,
}

impl DbFailure {
    pub fn new(kind: DbFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            position: None,
        }
    }
}

/// A batch of edits or changes that failed: which item failed, at which statement, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbEditFailure {
    /// The failing item's place in the batch: the change of a `DbAdminApply`, the row edit of a
    /// `DbApplyEdits`. A change can render to several statements, so this is never a statement
    /// index.
    pub index: u32,
    /// The failing statement as the host logged it: a statement that carries a secret is its
    /// masked preview. Empty when the batch failed before a statement ran.
    pub statement: String,
    pub failure: DbFailure,
}

/// Where a connection stands, as the host keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbConnState {
    Idle,
    Connecting,
    /// `server` is the server's version string.
    Connected {
        server: String,
    },
    NeedsPassword,
    Failed(DbFailure),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{DbExportId, DbProbeId, DbQueryId, DbSessionId, ProjectId};
    use crate::messages::Message;
    use crate::wire::{decode, encode};

    fn rows() -> ResultSet {
        ResultSet {
            columns: vec![ColumnMeta::new(DbKind::Sqlite, "id", "INTEGER")],
            rows: vec![vec![Value::Int(1)], vec![Value::Null]],
            truncated: true,
        }
    }

    fn failure() -> DbFailure {
        DbFailure {
            kind: DbFailureKind::Query,
            message: "no such table: t".into(),
            position: Some(14),
        }
    }

    fn plan_shared() -> DbPlanShared {
        DbPlanShared {
            id: DbPlanId::generate(),
            title: "orders".into(),
            sql: "SELECT * FROM orders WHERE id = $1".into(),
            raw: "[{\"Plan\": {}}]".into(),
            conn: Some(DbConnId::generate()),
            database: None,
            redacted: true,
        }
    }

    /// One of every variant of the family, request and reply, with `Ok` and `Err` where a reply
    /// carries a `Result`.
    fn family() -> Vec<Message> {
        let project_id = ProjectId::generate();
        let conn = DbConnId::generate();
        let session = DbSessionId::generate();
        let query = DbQueryId::generate();
        let table = Box::new(TableRef::new(Some("main"), None, "person"));
        let mut config = ConnectionConfig::new(DbKind::Sqlite);
        config.name = "local".into();
        config.path = Some("data/cache.sqlite".into());
        let editor = DbEditor {
            name: "scratch".into(),
            session,
            conn,
            database: Some("main".into()),
            text: "select 1".into(),
            rev: 4,
            agent_key: Some("agent-1".into()),
            agent_title: Some("Claude".into()),
        };
        vec![
            Message::DbConnections { project_id },
            Message::SaveDbConnection {
                project_id,
                id: None,
                config: Box::new(config.clone()),
                password: SecretEdit::Set(Secret::new("hunter2")),
                remember: true,
                agent: Some(DbAgentSettings {
                    access: DbAgentAccess::Ro,
                    default: true,
                    description: "the cache".into(),
                }),
                ssh: None,
                advanced: true,
            },
            Message::DeleteDbConnection {
                project_id,
                id: conn,
            },
            Message::TestDbConnection {
                project_id,
                probe: DbProbeId::generate(),
                id: Some(conn),
                config: Box::new(config.clone()),
                password: SecretEdit::Keep,
                ssh: Some(SshProfileId::generate()),
            },
            Message::DbPassword {
                project_id,
                conn,
                password: Secret::new("hunter2"),
                remember: false,
            },
            Message::DbTree {
                project_id,
                conn,
                node: DbNode::Objects {
                    database: "main".into(),
                    schema: None,
                },
                kept: true,
            },
            Message::DbTablePage {
                project_id,
                conn,
                session,
                query,
                table: table.clone(),
                filter: "id > 1".into(),
                order_by: "id desc".into(),
                limit: 200,
                offset: 400,
                count: true,
                read_only: false,
            },
            Message::DbQuery {
                project_id,
                conn,
                session,
                query,
                database: Some("main".into()),
                statements: vec!["select 1".into(), "select 2".into()],
                run: DbRun::Explain {
                    analyze: true,
                    buffers: true,
                    confirmed: false,
                    generic_plan: false,
                    memory: true,
                    serialize: true,
                    timing_off: false,
                },
                opts: DbRunOptions {
                    read_only: true,
                    timeout_ms: Some(30_000),
                    row_limit: Some(1_000),
                },
            },
            Message::DbQuery {
                project_id,
                conn,
                session,
                query,
                database: None,
                statements: vec!["select * from t where v = 5".into()],
                run: DbRun::WhatIf {
                    index: "CREATE INDEX ON t (v)".into(),
                    buffers: true,
                    generic_plan: false,
                },
                opts: DbRunOptions::default(),
            },
            Message::DbApplyEdits {
                project_id,
                conn,
                session,
                query,
                table,
                edits: vec![RowEdit::Insert {
                    values: vec![(
                        ColumnMeta::new(DbKind::Sqlite, "name", "TEXT"),
                        Value::Text("ada".into()),
                    )],
                }],
            },
            Message::DbCancel {
                project_id,
                session,
                query,
            },
            Message::DbCloseSession {
                project_id,
                session,
            },
            Message::DbDisconnect { project_id, conn },
            Message::CreateDbFile {
                project_id,
                path: "/tmp/new.sqlite".into(),
            },
            Message::DbExportDbml {
                project_id,
                conn,
                request: DbExportId::generate(),
                database: Some("app".into()),
                scope: StructureScope {
                    schema: Some("public".into()),
                    tables: vec!["users".into()],
                },
            },
            Message::DbTableProps {
                project_id,
                conn,
                request: query,
                table: TableRef::new(Some("app"), Some("public"), "orders"),
            },
            Message::DbTablePropsResult {
                project_id,
                conn,
                request: query,
                result: Ok(Box::new(TableProps::Pg(kubiq_db::pg::TableProps {
                    general: kubiq_db::pg::TableGeneral {
                        schema: "public".into(),
                        name: "orders".into(),
                        relkind: 'r',
                        persistence: 'p',
                        ..Default::default()
                    },
                    ddl: "CREATE TABLE public.orders ();".into(),
                    ..Default::default()
                }))),
            },
            Message::DbTablePropsResult {
                project_id,
                conn,
                request: query,
                result: Ok(Box::new(TableProps::Ms(kubiq_db::mssql::TableProps {
                    ddl: "CREATE TABLE [dbo].[orders] ([id] int NOT NULL)".into(),
                    ..Default::default()
                }))),
            },
            Message::DbTablePropsResult {
                project_id,
                conn,
                request: query,
                result: Err(failure()),
            },
            Message::DbRoles {
                project_id,
                conn,
                request: query,
                database: None,
            },
            Message::DbRoles {
                project_id,
                conn,
                request: query,
                database: Some("app".into()),
            },
            Message::DbRolesResult {
                project_id,
                conn,
                request: query,
                result: Ok(Principals::Pg(vec![PgRole {
                    name: "app".into(),
                    login: true,
                    connection_limit: -1,
                    ..PgRole::default()
                }])),
            },
            Message::DbRolesResult {
                project_id,
                conn,
                request: query,
                result: Ok(Principals::Ms(kubiq_db::mssql::MsPrincipals {
                    database: "app".into(),
                    logins: vec![kubiq_db::mssql::MsLogin {
                        name: "app_login".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })),
            },
            Message::DbRolesResult {
                project_id,
                conn,
                request: query,
                result: Err(failure()),
            },
            Message::DbTablespaces {
                project_id,
                conn,
                request: query,
            },
            Message::DbTablespacesResult {
                project_id,
                conn,
                request: query,
                result: Ok(PgTablespaces {
                    tablespaces: vec![PgTablespace {
                        name: "fast".into(),
                        owner: "app".into(),
                        location: "/mnt/fast".into(),
                        size_bytes: Some(8192),
                        options: vec!["seq_page_cost=1.1".into()],
                        comment: Some("SSD".into()),
                        builtin: false,
                    }],
                    roles: vec!["app".into()],
                }),
            },
            Message::DbTablespacesResult {
                project_id,
                conn,
                request: query,
                result: Err(failure()),
            },
            Message::DbSettings {
                project_id,
                conn,
                request: query,
            },
            Message::DbSettingsResult {
                project_id,
                conn,
                request: query,
                result: Ok(vec![PgSetting {
                    name: "work_mem".into(),
                    setting: "4096".into(),
                    unit: Some("kB".into()),
                    category: "Resource Usage / Memory".into(),
                    pending_restart: true,
                    ..PgSetting::default()
                }]),
            },
            Message::DbSettingsResult {
                project_id,
                conn,
                request: query,
                result: Err(failure()),
            },
            Message::DbActivity {
                project_id,
                conn,
                request: query,
                database: Some("app".into()),
                top: Some(TopSort::Reads),
            },
            Message::DbActivityResult {
                project_id,
                conn,
                request: query,
                result: Ok(Box::new(PgActivity {
                    sessions: vec![kubiq_db::pg::activity::PgSession {
                        pid: 4121,
                        state: Some("active".into()),
                        blocked_by: vec![4133],
                        query_secs: Some(2.5),
                        ..Default::default()
                    }],
                    databases: vec!["app".into()],
                    ..PgActivity::default()
                })),
            },
            Message::DbActivityResult {
                project_id,
                conn,
                request: query,
                result: Err(failure()),
            },
            Message::DbSignalBackend {
                project_id,
                conn,
                request: query,
                pid: 4121,
                terminate: true,
                backend_start: Some("1700000000.25".into()),
                database: Some("shop".into()),
            },
            Message::DbBackendSignaled {
                project_id,
                conn,
                request: query,
                pid: 4121,
                terminate: false,
                result: Ok(true),
            },
            Message::DbAdminApply {
                project_id,
                conn,
                request: query,
                database: Some("app".into()),
                changes: AdminBatch::Pg(vec![
                    PgChange::DropRole { name: "old".into() },
                    PgChange::CreateRole {
                        name: "new".into(),
                        attrs: Default::default(),
                    },
                    PgChange::RevokeAdminOption {
                        role: "g".into(),
                        member: "m".into(),
                        grantors: vec!["admin".into()],
                    },
                    PgChange::SetRoleParameter {
                        role: "m".into(),
                        name: "search_path".into(),
                        value: Some("app, public".into()),
                        database: Some("shop".into()),
                    },
                    PgChange::SetTablespaceOwner {
                        name: "fast".into(),
                        owner: "app".into(),
                    },
                ]),
            },
            Message::DbAdminApply {
                project_id,
                conn,
                request: query,
                database: Some("app".into()),
                changes: AdminBatch::Ms(vec![kubiq_db::mssql::change::MsChange::DropLogin {
                    name: "old".into(),
                }]),
            },
            Message::DbAdminApplied {
                project_id,
                conn,
                request: query,
                result: Ok(2),
            },
            Message::DbAdminApplied {
                project_id,
                conn,
                request: query,
                result: Err(DbEditFailure {
                    index: 1,
                    statement: "DROP ROLE old".into(),
                    failure: failure(),
                }),
            },
            Message::DbDbmlReady {
                project_id,
                conn,
                request: DbExportId::generate(),
                result: Ok("Table users {\n  id int [pk]\n}\n".into()),
            },
            Message::DbConnectionsListed {
                project_id,
                connections: vec![DbConnection {
                    id: conn,
                    config,
                    password: PasswordState::Saved,
                    agent: DbAgentSettings::default(),
                    ssh: Some(SshProfileId::generate()),
                    advanced: true,
                }],
                keystore: DbKeystore::Unavailable("no secret service".into()),
            },
            Message::DbTested {
                project_id,
                probe: DbProbeId::generate(),
                result: Ok("3.45.0".into()),
            },
            Message::DbTested {
                project_id,
                probe: DbProbeId::generate(),
                result: Err(DbFailure::new(DbFailureKind::Connect, "refused")),
            },
            Message::DbConnectionState {
                project_id,
                conn,
                state: DbConnState::Connected {
                    server: "3.45.0".into(),
                },
            },
            Message::DbConnectionState {
                project_id,
                conn,
                state: DbConnState::Failed(failure()),
            },
            Message::DbTreeListing {
                project_id,
                conn,
                node: DbNode::Columns {
                    table: TableRef::new(None, None, "person"),
                },
                result: Ok(DbListing::Columns(rows().columns)),
                kept: None,
            },
            Message::DbTreeListing {
                project_id,
                conn,
                node: DbNode::Databases,
                result: Ok(DbListing::Names(vec!["main".into()])),
                kept: None,
            },
            Message::DbTreeListing {
                project_id,
                conn,
                node: DbNode::Schemas {
                    database: "orders".into(),
                },
                result: Err(DbFailure::new(
                    DbFailureKind::NeedsPassword,
                    "password needed",
                )),
                kept: None,
            },
            Message::DbTablePageResult {
                project_id,
                session,
                query,
                result: Ok(Box::new(DbPage {
                    columns: rows().columns,
                    rows: rows(),
                    exact_count: Some(12),
                })),
                elapsed_ms: 7,
            },
            Message::DbTablePageResult {
                project_id,
                session,
                query,
                result: Err(failure()),
                elapsed_ms: 7,
            },
            Message::DbQueryResult {
                project_id,
                session,
                query,
                index: 0,
                last: false,
                result: Ok(Box::new(DbOutcome::Rows(rows()))),
                elapsed_ms: 3,
            },
            Message::DbQueryResult {
                project_id,
                session,
                query,
                index: 1,
                last: false,
                result: Ok(Box::new(DbOutcome::Affected(4))),
                elapsed_ms: 3,
            },
            Message::DbQueryResult {
                project_id,
                session,
                query,
                index: 2,
                last: true,
                result: Ok(Box::new(DbOutcome::Plan(Plan {
                    root: PlanNode::new("SCAN person"),
                    raw: "SCAN person".into(),
                    format: PlanFormat::Table,
                }))),
                elapsed_ms: 3,
            },
            Message::DbQueryResult {
                project_id,
                session,
                query,
                index: 3,
                last: true,
                result: Err(DbFailure::new(DbFailureKind::Cancelled, "cancelled")),
                elapsed_ms: 3,
            },
            Message::DbEditsApplied {
                project_id,
                session,
                query,
                result: Ok(2),
            },
            Message::DbEditsApplied {
                project_id,
                session,
                query,
                result: Err(DbEditFailure {
                    index: 1,
                    statement: "UPDATE person SET name = 'x'".into(),
                    failure: failure(),
                }),
            },
            Message::DbTree {
                project_id,
                conn,
                node: DbNode::Indexes {
                    coll: CollRef::new("shop", "orders"),
                },
                kept: true,
            },
            Message::DbTreeListing {
                project_id,
                conn,
                node: DbNode::Collections {
                    database: "shop".into(),
                },
                result: Ok(DbListing::Collections(vec![CollectionInfo {
                    name: "orders".into(),
                    kind: CollKind::Container,
                    count: Some(12),
                    partition_key: Some("/tenantId".into()),
                }])),
                kept: None,
            },
            Message::DbTreeListing {
                project_id,
                conn,
                node: DbNode::Indexes {
                    coll: CollRef::new("shop", "orders"),
                },
                result: Ok(DbListing::Indexes(vec![IndexInfo {
                    name: "status_1".into(),
                    keys: serde_json::json!({"status": 1, "at": -1}),
                    unique: true,
                }])),
                kept: None,
            },
            Message::DbDocQuery {
                project_id,
                conn,
                session,
                request: query,
                coll: CollRef::new("shop", "orders"),
                query: Box::new(DocQuery::Find {
                    filter: serde_json::json!({"total": {"$gt": 100}, "_id": {"$oid": "6575a1"}}),
                    projection: None,
                    sort: Some(serde_json::json!({"_id": -1})),
                }),
                page: Page {
                    skip: 50,
                    limit: 50,
                    continuation: Some("tok".into()),
                },
                read_only: true,
            },
            Message::DbDocQuery {
                project_id,
                conn,
                session,
                request: query,
                coll: CollRef::new("shop", "orders"),
                query: Box::new(DocQuery::Sql {
                    text: "SELECT * FROM c WHERE c.n = @n".into(),
                    params: [("@n".to_string(), serde_json::json!(1.5))]
                        .into_iter()
                        .collect(),
                }),
                page: Page::default(),
                read_only: false,
            },
            Message::DbDocPage {
                project_id,
                session,
                request: query,
                result: Ok(Box::new(DocPage {
                    docs: vec![serde_json::json!({"a": [1, null, "x"], "b": {"c": true}})],
                    has_more: true,
                    continuation: None,
                    charge: Some(2.5),
                    elapsed_ms: 4,
                })),
            },
            Message::DbDocPage {
                project_id,
                session,
                request: query,
                result: Err(failure()),
            },
            Message::DbDocSchema {
                project_id,
                conn,
                session,
                request: query,
                coll: CollRef::new("shop", "orders"),
                sample: 100,
            },
            Message::DbDocSchemaResult {
                project_id,
                session,
                request: query,
                result: Ok(vec![FieldStat {
                    path: "_id".into(),
                    types: vec!["objectId".into()],
                    present: 3,
                }]),
            },
            Message::DbDocApply {
                project_id,
                conn,
                session,
                request: query,
                coll: CollRef::new("shop", "orders"),
                edits: vec![
                    DocEdit::Insert {
                        doc: serde_json::json!({"a": 1}),
                    },
                    DocEdit::Delete {
                        id: serde_json::json!("x"),
                        partition: Some(serde_json::json!("t1")),
                    },
                ],
            },
            Message::DbDocApplied {
                project_id,
                session,
                request: query,
                result: Ok(ApplyReport {
                    inserted: 1,
                    replaced: 0,
                    deleted: 1,
                }),
            },
            Message::DbDocExplain {
                project_id,
                conn,
                session,
                request: query,
                coll: CollRef::new("shop", "orders"),
                query: Box::new(DocQuery::Aggregate {
                    pipeline: vec![serde_json::json!({"$match": {}})],
                }),
            },
            Message::DbDocExplained {
                project_id,
                session,
                request: query,
                result: Ok(Box::new(serde_json::json!({"queryPlanner": {"n": 1}}))),
            },
            Message::DbFileCreated {
                project_id,
                path: "/tmp/new.sqlite".into(),
            },
            Message::DbFileError {
                project_id,
                path: "/tmp/new.sqlite".into(),
                message: "exists".into(),
            },
            Message::DbEditors { project_id },
            Message::DbEditorEdit {
                project_id,
                session,
                text: "select 1".into(),
                base_rev: 3,
            },
            Message::DbEditorsListed {
                project_id,
                editors: vec![editor.clone()],
            },
            Message::DbEditorChanged {
                project_id,
                editor: Box::new(editor),
                reveal: true,
            },
            Message::DbPlanPublish {
                project_id,
                plan: Box::new(plan_shared()),
            },
            Message::DbPlanProposalDone {
                project_id,
                plan: DbPlanId::generate(),
                proposal: 2,
                applied: false,
            },
            Message::DbPlanAgent {
                project_id,
                state: Box::new(DbPlanAgentState {
                    plan: plan_shared(),
                    agent_title: "Claude".into(),
                    agent: Some(crate::work::AgentId::generate()),
                    notes: vec![DbPlanNote {
                        node: Some(1),
                        text: "no index".into(),
                        agent: "Claude".into(),
                    }],
                    proposals: vec![DbPlanProposal {
                        id: 1,
                        kind: DbProposalKind::Index,
                        sql: "CREATE INDEX ON t (c)".into(),
                        reason: "filter".into(),
                        findings: vec![0],
                        agent: "Claude".into(),
                        agent_id: Some(crate::work::AgentId::generate()),
                    }],
                }),
                reveal: true,
                node: Some(1),
            },
            Message::DbAgentRun {
                project_id,
                session,
                query,
                statements: vec!["select 1".into()],
            },
            Message::DbMaintenance {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
                database: Some("app".into()),
                target: MaintenanceTarget::Table {
                    schema: "public".into(),
                    name: "audit_log".into(),
                },
                action: MaintenanceAction::Vacuum(VacuumOptions {
                    analyze: true,
                    index_cleanup: Some(IndexCleanup::Auto),
                    parallel: Some(2),
                    ..VacuumOptions::default()
                }),
            },
            Message::DbMaintenance {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
                database: None,
                target: MaintenanceTarget::Database { name: "app".into() },
                action: MaintenanceAction::Reindex(ReindexOptions {
                    concurrently: true,
                    verbose: true,
                    tablespace: Some("fast".into()),
                }),
            },
            Message::DbJobCancel {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
            },
            Message::DbJobStarted {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
                statement: "VACUUM (ANALYZE) public.audit_log".into(),
            },
            Message::DbJobOutput {
                project_id,
                job: crate::ids::DbJobId::generate(),
                lines: vec![PgNotice {
                    severity: "INFO".into(),
                    message: "vacuuming \"app.public.audit_log\"".into(),
                }],
            },
            Message::DbJobFinished {
                project_id,
                job: crate::ids::DbJobId::generate(),
                result: Ok(()),
                elapsed_ms: 4200,
            },
            Message::DbCopy {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
                database: Some("app".into()),
                spec: CopySpec {
                    direction: CopyDirection::Import,
                    source: CopySource::Table {
                        schema: "public".into(),
                        name: "orders".into(),
                        columns: vec!["id".into()],
                    },
                    options: CopyOptions {
                        header: true,
                        force_null: ForceColumns::All,
                        on_error_ignore: true,
                        reject_limit: Some(10),
                        ..CopyOptions::default()
                    },
                },
                path: "data/orders.csv".into(),
            },
            Message::DbBackup {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
                database: "shop".into(),
                file: "backups/shop.dump".into(),
                options: DumpOptions {
                    format: DumpFormat::Directory,
                    content: DumpContent::SchemaOnly,
                    schemas: vec!["sales".into()],
                    jobs: Some(4),
                    ..DumpOptions::default()
                },
            },
            Message::DbRestore {
                project_id,
                conn,
                job: crate::ids::DbJobId::generate(),
                database: "shop_copy".into(),
                file: "backups/shop.dump".into(),
                options: RestoreOptions {
                    sections: vec![Section::PreData, Section::Data],
                    clean: true,
                    if_exists: true,
                    ..RestoreOptions::default()
                },
            },
            Message::DbJobProgress {
                project_id,
                job: crate::ids::DbJobId::generate(),
                done: 1024,
                total: Some(4096),
            },
            Message::DbJobFinished {
                project_id,
                job: crate::ids::DbJobId::generate(),
                result: Err(failure()),
                elapsed_ms: 0,
            },
            Message::DbUtilityTools {
                project_id,
                conn,
                server: kubiq_db::pg::version::PgVersion(160_002),
            },
            Message::DbUtilityToolsFound {
                project_id,
                conn,
                tools: vec![FoundTool {
                    tool: Tool::PgDump,
                    path: "/usr/lib/postgresql/16/bin/pg_dump".into(),
                    version: kubiq_db::pg::version::PgVersion(160_015),
                }],
            },
            Message::DbRestoreFile {
                project_id,
                conn,
                file: "backups/shop.dump".into(),
            },
            Message::DbRestoreFileRead {
                project_id,
                conn,
                file: "backups/shop.dump".into(),
                result: Ok(RestoreFile::Archive {
                    database: Some("shop".into()),
                    toc: vec![TocEntry {
                        id: 215,
                        text: "TABLE public orders app".into(),
                    }],
                }),
            },
        ]
    }

    #[test]
    fn every_database_message_round_trips_over_the_wire() {
        for message in family() {
            let back = decode(&encode(&message).unwrap()).unwrap();
            // `Message` is not `PartialEq`; compare through the JSON the tape already trusts.
            assert_eq!(
                serde_json::to_value(&message).unwrap(),
                serde_json::to_value(&back).unwrap(),
                "{message:?}"
            );
        }
    }

    #[test]
    fn every_database_message_names_its_project() {
        for message in family() {
            assert!(message.project_id().is_some(), "{message:?}");
        }
    }

    #[test]
    fn a_save_carries_its_password_and_prints_none_of_it() {
        let message = family().swap_remove(1);
        assert!(!format!("{message:?}").contains("hunter2"));
        let Message::SaveDbConnection { password, .. } =
            decode(&encode(&message).unwrap()).unwrap()
        else {
            panic!("expected SaveDbConnection");
        };
        assert_eq!(password, SecretEdit::Set(Secret::new("hunter2")));
    }

    #[test]
    fn a_password_edit_never_prints_its_material() {
        let edit = SecretEdit::Set(Secret::new("hunter2"));
        assert!(!format!("{edit:?}").contains("hunter2"));
    }

    #[test]
    fn a_connection_record_without_agent_settings_reads_back_as_no_access() {
        let mut value = serde_json::to_value(DbConnection {
            id: DbConnId::generate(),
            config: ConnectionConfig::new(DbKind::Sqlite),
            password: PasswordState::None,
            agent: DbAgentSettings::default(),
            ssh: Some(SshProfileId::generate()),
            advanced: false,
        })
        .unwrap();
        value.as_object_mut().unwrap().remove("agent");
        value.as_object_mut().unwrap().remove("ssh");
        let back: DbConnection = serde_json::from_value(value).unwrap();
        assert_eq!(back.agent, DbAgentSettings::default());
        assert_eq!(back.ssh, None, "an older record is a direct connection");
        assert_eq!(
            serde_json::to_string(&DbAgentAccess::Rw).unwrap(),
            r#""rw""#
        );
    }

    #[test]
    fn the_advanced_mode_is_in_effect_on_writable_postgres_and_sql_server_only() {
        let conn = |kind, read_only| {
            let mut config = ConnectionConfig::new(kind);
            config.read_only = read_only;
            DbConnection {
                id: DbConnId::generate(),
                config,
                password: PasswordState::None,
                agent: DbAgentSettings::default(),
                ssh: None,
                advanced: true,
            }
        };
        assert!(conn(DbKind::Postgres, false).is_advanced());
        assert!(conn(DbKind::MsSql, false).is_advanced());
        assert!(!conn(DbKind::MsSql, true).is_advanced(), "never read-only");
        assert!(!conn(DbKind::MySql, false).is_advanced());
        assert!(!conn(DbKind::Sqlite, false).is_advanced());
        let ms = conn(DbKind::MsSql, false);
        assert!(ms.serves(AdminFeature::TableProps) && ms.serves(AdminFeature::Principals));
        assert!(ms.serves(AdminFeature::Apply));
        assert!(ms.serves(AdminFeature::Activity) && !ms.serves(AdminFeature::Extensions));
        assert!(!ms.serves(AdminFeature::Settings) && !ms.serves(AdminFeature::Tablespaces));
        assert!(conn(DbKind::Postgres, false).serves(AdminFeature::Tablespaces));
        assert!(!conn(DbKind::Postgres, true).serves(AdminFeature::TableProps));
    }

    #[test]
    fn a_roles_request_without_a_database_reads_back_as_none() {
        let id = |s: &str| format!("\"{s}\"");
        let json = format!(
            r#"{{"type":"DbRoles","payload":{{"project_id":{},"conn":{},"request":{}}}}}"#,
            id(&ProjectId::generate().to_string()),
            id(&DbConnId::generate().to_string()),
            id(&DbQueryId::generate().to_string()),
        );
        let back: Message = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, Message::DbRoles { database: None, .. }));
    }

    #[test]
    fn a_failure_without_a_position_reads_back_from_a_record_that_omits_it() {
        let back: DbFailure =
            serde_json::from_str(r#"{"kind":"Query","message":"syntax error"}"#).unwrap();
        assert_eq!(back, DbFailure::new(DbFailureKind::Query, "syntax error"));
    }
}
