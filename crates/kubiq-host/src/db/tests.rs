//! The service, driven through its messages against a temporary SQLite file: no network, no
//! keychain, and the answers read off a real bus client.

use std::time::{Duration, Instant};

use kubiq_db::conn::DbKind;
use kubiq_db::value::Value;
use kubiq_proto::bus::{Client, HostEnd, Hub, To, hub};
use kubiq_proto::db::{
    ColumnMeta, DbAgentAccess, DbListing, DbNode, DbOutcome, DbRun, DbRunOptions, ObjectKind,
    PasswordState, StructureScope, TableRef,
};
use kubiq_proto::ids::DbQueryId;
use kubiq_proto::messages::Secret;
use tempfile::TempDir;

use super::secrets::MemoryKeys;
use super::*;

const WAIT: Duration = Duration::from_secs(30);

struct Rig {
    db: Db,
    keys: Arc<MemoryKeys>,
    client: Client,
    host: HostEnd,
    _hub: Hub,
    dir: TempDir,
    project: ProjectId,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeys::new());
        let (hub, host) = hub();
        let client = hub.connect();
        Self {
            db: Db::with_keys(dir.path().join("config"), keys.clone()),
            keys,
            client,
            host,
            _hub: hub,
            dir,
            project: ProjectId::generate(),
        }
    }

    fn project_path(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            client: self.client.id(),
            asker: self.host.mailbox(To::Client(self.client.id())),
            everyone: self.host.mailbox(To::Everyone),
            project_path: self.project_path(),
            workspace: None,
        }
    }

    fn send(&self, message: Message) {
        self.db.handle(self.ctx(), message);
    }

    /// The first message the host sends that `pick` wants; the rest are skipped.
    fn next<T>(&self, mut pick: impl FnMut(Message) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self
                .client
                .from_host()
                .recv_timeout(left)
                .expect("the host answered in time");
            if let Some(found) = pick(message) {
                return found;
            }
        }
    }

    fn sqlite_config(&self, name: &str, read_only: bool) -> ConnectionConfig {
        let path = self.dir.path().join(format!("{name}.sqlite"));
        if !path.exists() {
            driver::create_sqlite_database(&path).unwrap();
        }
        let mut config = ConnectionConfig::new(DbKind::Sqlite);
        config.name = name.into();
        config.path = Some(path);
        config.read_only = read_only;
        config
    }

    fn save(
        &self,
        id: Option<DbConnId>,
        config: ConnectionConfig,
        password: SecretEdit,
    ) -> Vec<DbConnection> {
        self.save_agent(id, config, password, None)
    }

    fn save_agent(
        &self,
        id: Option<DbConnId>,
        config: ConnectionConfig,
        password: SecretEdit,
        agent: Option<DbAgentSettings>,
    ) -> Vec<DbConnection> {
        self.send(Message::SaveDbConnection {
            project_id: self.project,
            id,
            config: Box::new(config),
            password,
            remember: true,
            agent,
            ssh: None,
            advanced: false,
        });
        self.listed()
    }

    fn agents(&self) -> AgentDb {
        self.db.agent_handle(self.host.mailbox(To::Everyone))
    }

    /// [`Self::people`], opened to agents at `access`.
    fn people_for_agents(&self, access: DbAgentAccess) -> DbConnId {
        let conn = self.people();
        self.set_access(conn, access);
        conn
    }

    fn set_access(&self, conn: DbConnId, access: DbAgentAccess) {
        self.save_agent(
            Some(conn),
            self.sqlite_config("people", false),
            SecretEdit::Keep,
            Some(agent(access, false, "the people")),
        );
    }

    fn agent_run(
        &self,
        conn: DbConnId,
        statements: &[&str],
        read_only: bool,
        rows: usize,
    ) -> Vec<StmtResult> {
        self.agents().run(
            "agent-a",
            self.project,
            &self.project_path(),
            AgentRun {
                conn,
                database: None,
                statements: statements.iter().map(|s| s.to_string()).collect(),
                read_only,
                timeout: Duration::from_secs(20),
                row_limit: rows,
                panel: None,
            },
        )
    }

    fn listed(&self) -> Vec<DbConnection> {
        self.next(|m| match m {
            Message::DbConnectionsListed { connections, .. } => Some(connections),
            _ => None,
        })
    }

    /// A saved read-write SQLite connection, with `person (id integer primary key, name text)`
    /// and two rows in it.
    fn people(&self) -> DbConnId {
        let saved = self.save(None, self.sqlite_config("people", false), SecretEdit::Keep);
        let conn = saved[0].id;
        let session = DbSessionId::generate();
        let results = self.run(
            conn,
            session,
            &[
                "CREATE TABLE person (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
                "INSERT INTO person (name) VALUES ('ada'), ('grace')",
            ],
            DbRunOptions::default(),
        );
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        conn
    }

    fn run(
        &self,
        conn: DbConnId,
        session: DbSessionId,
        statements: &[&str],
        opts: DbRunOptions,
    ) -> Vec<Result<DbOutcome, DbFailure>> {
        let query = DbQueryId::generate();
        self.send(Message::DbQuery {
            project_id: self.project,
            conn,
            session,
            query,
            database: None,
            statements: statements.iter().map(|s| s.to_string()).collect(),
            run: DbRun::Query,
            opts,
        });
        self.collect(query)
    }

    fn collect(&self, query: DbQueryId) -> Vec<Result<DbOutcome, DbFailure>> {
        let mut all = Vec::new();
        loop {
            let (result, last) = self.next(|m| match m {
                Message::DbQueryResult {
                    query: q,
                    result,
                    last,
                    ..
                } if q == query => Some((result.map(|b| *b), last)),
                _ => None,
            });
            all.push(result);
            if last {
                return all;
            }
        }
    }

    fn rows(&self, conn: DbConnId, sql: &str) -> Vec<Vec<Value>> {
        match self
            .run(
                conn,
                DbSessionId::generate(),
                &[sql],
                DbRunOptions::default(),
            )
            .remove(0)
        {
            Ok(DbOutcome::Rows(rows)) => rows.rows,
            other => panic!("expected rows, got {other:?}"),
        }
    }
}

fn person() -> TableRef {
    TableRef::new(Some("main"), None, "person")
}

fn agent(access: DbAgentAccess, default: bool, description: &str) -> DbAgentSettings {
    DbAgentSettings {
        access,
        default,
        description: description.into(),
    }
}

#[test]
fn a_binding_makes_the_branch_safe_and_is_opt_in() {
    use session::{bind, bind_workspace, safe_name};
    assert_eq!(safe_name("feat_storage"), "feat_storage");
    assert_eq!(safe_name("feat/storage"), "feat_storage_943e49");
    // Names that differ only in a replaced character keep distinct databases.
    let names = ["feat/x", "feat-x", "feat.x", "feat_x"].map(safe_name);
    for (i, a) in names.iter().enumerate() {
        assert!(
            a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "{a}"
        );
        assert!(names[i + 1..].iter().all(|b| a != b), "{names:?}");
    }

    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.host = Some("db-{workspace}.local".into());
    config.database = Some("app_{branch}".into());
    config.user = Some("dev".into());
    assert!(bind(&mut config, "x", "feat/storage"));
    assert_eq!(config.host.as_deref(), Some("db-x.local"));
    assert_eq!(
        config.database.as_deref(),
        Some(format!("app_{}", safe_name("feat/storage")).as_str())
    );
    assert_eq!(config.user.as_deref(), Some("dev"));

    let mut plain = ConnectionConfig::new(DbKind::Postgres);
    plain.database = Some("app".into());
    let before = plain.clone();
    assert!(!bind_workspace(&mut plain, None, Path::new("")));
    assert_eq!(plain, before, "no placeholder, no change");

    // The main workspace outside a repository is `main`. A linked one with no repository takes
    // its recorded branch.
    let mut main = ConnectionConfig::new(DbKind::Postgres);
    main.database = Some("app_{branch}".into());
    assert!(bind_workspace(&mut main, None, Path::new("/nowhere")));
    assert_eq!(main.database.as_deref(), Some("app_main"));
    let ws = Workspace {
        name: "x".into(),
        folder: "/nowhere/x".into(),
        branch: Some("feat/x".into()),
    };
    let mut linked = ConnectionConfig::new(DbKind::Postgres);
    linked.database = Some("app_{branch}_{workspace}".into());
    assert!(bind_workspace(
        &mut linked,
        Some(&ws),
        Path::new("/nowhere")
    ));
    assert_eq!(
        linked.database.as_deref(),
        Some(format!("app_{}_x", safe_name("feat/x")).as_str())
    );
}

/// A bound connection's session serves one workspace: a job from another workspace dials again,
/// onto that workspace's database.
#[test]
fn a_bound_session_does_not_cross_workspaces() {
    let rig = Rig::new();
    let main = rig.dir.path().join("main.sqlite");
    let feat = rig
        .dir
        .path()
        .join(format!("{}.sqlite", session::safe_name("feat/x")));
    driver::create_sqlite_database(&main).unwrap();
    driver::create_sqlite_database(&feat).unwrap();
    let mut config = ConnectionConfig::new(DbKind::Sqlite);
    config.name = "per-branch".into();
    config.path = Some(rig.dir.path().join("{branch}.sqlite"));
    let conn = rig.save(None, config, SecretEdit::Keep)[0].id;
    let session = DbSessionId::generate();
    let ws = Workspace {
        name: "x".into(),
        folder: rig.dir.path().join("nowhere"),
        branch: Some("feat/x".into()),
    };
    let send = |session: DbSessionId, workspace: Option<Workspace>, sql: &str| {
        let query = DbQueryId::generate();
        rig.db.handle(
            Ctx {
                workspace,
                ..rig.ctx()
            },
            Message::DbQuery {
                project_id: rig.project,
                conn,
                session,
                query,
                database: None,
                statements: vec![sql.to_string()],
                run: DbRun::Query,
                opts: DbRunOptions::default(),
            },
        );
        query
    };
    let run = |workspace: Option<Workspace>, sql: &str| {
        rig.collect(send(session, workspace, sql)).remove(0)
    };
    assert!(run(None, "CREATE TABLE only_main (id INTEGER)").is_ok());
    let tables = "SELECT count(*) FROM sqlite_master WHERE name = 'only_main'";
    let count = |result: Result<DbOutcome, DbFailure>| match result {
        Ok(DbOutcome::Rows(rows)) => rows.rows[0][0].clone(),
        other => panic!("expected rows, got {other:?}"),
    };
    assert_eq!(count(run(Some(ws.clone()), tables)), Value::Int(0));
    assert_eq!(count(run(None, tables)), Value::Int(1));

    // A fresh session: the second job is queued before the first one dials, and must still not
    // reach the session made for the main workspace.
    let fresh = DbSessionId::generate();
    let _ = send(fresh, None, tables);
    let early = send(fresh, Some(ws.clone()), tables);
    assert_eq!(count(rig.collect(early).remove(0)), Value::Int(0));
}

#[test]
fn connections_round_trip_without_the_password_in_the_file_or_the_listing() {
    let rig = Rig::new();
    let saved = rig.save(
        None,
        rig.sqlite_config("local", false),
        SecretEdit::Set(Secret::new("hunter2")),
    );
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].config.name, "local");
    assert_eq!(saved[0].config.password, None);
    assert_eq!(saved[0].password, PasswordState::Saved);
    assert_eq!(
        rig.db.inner.secrets.keystore(),
        kubiq_proto::db::DbKeystore::Ready
    );

    let file = rig.db.inner.dirs.data(rig.project).db_connections();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("local") && !text.contains("hunter2"),
        "{text}"
    );

    // A second service over the same root and the same keychain reads the same list.
    let again = Db::with_keys(rig.dir.path().join("config"), rig.keys.clone());
    again.handle(
        rig.ctx(),
        Message::DbConnections {
            project_id: rig.project,
        },
    );
    let listed = rig.listed();
    assert_eq!(listed, saved);

    // An edit keeps the id and the password; a delete takes both away.
    let renamed = rig.save(
        Some(saved[0].id),
        rig.sqlite_config("renamed", false),
        SecretEdit::Keep,
    );
    assert_eq!(renamed.len(), 1);
    assert_eq!(renamed[0].id, saved[0].id);
    assert_eq!(renamed[0].config.name, "renamed");
    assert_eq!(renamed[0].password, PasswordState::Saved);
    rig.send(Message::DeleteDbConnection {
        project_id: rig.project,
        id: saved[0].id,
    });
    assert!(rig.listed().is_empty());
    assert_eq!(
        rig.db.inner.secrets.state(rig.project, saved[0].id),
        PasswordState::None
    );
}

#[test]
fn a_document_job_on_a_sql_connection_is_unsupported() {
    let rig = Rig::new();
    let conn = rig.people();
    let (session, request) = (DbSessionId::generate(), DbQueryId::generate());
    rig.send(Message::DbDocQuery {
        project_id: rig.project,
        conn,
        session,
        request,
        coll: kubiq_proto::db::CollRef::new("main", "person"),
        query: Box::new(kubiq_proto::db::DocQuery::Find {
            filter: serde_json::json!({}),
            projection: None,
            sort: None,
        }),
        page: kubiq_proto::db::Page::default(),
        read_only: false,
    });
    let failure = rig.next(|m| match m {
        Message::DbDocPage {
            request: r, result, ..
        } if r == request => Some(result.unwrap_err()),
        _ => None,
    });
    assert_eq!(failure.kind, DbFailureKind::Unsupported);
    rig.send(Message::DbTree {
        project_id: rig.project,
        conn,
        node: DbNode::Collections {
            database: "main".into(),
        },
        kept: false,
    });
    let listed = rig.next(|m| match m {
        Message::DbTreeListing { result, .. } => Some(result),
        _ => None,
    });
    assert_eq!(listed.unwrap_err().kind, DbFailureKind::Unsupported);
}

#[test]
fn a_document_store_without_its_secret_needs_one() {
    let mut cosmos = ConnectionConfig::new(DbKind::Cosmos);
    cosmos.host = Some("acct.documents.azure.com".into());
    assert!(session::needs_secret(&cosmos), "an account key is a secret");
    cosmos.params.insert("auth".into(), "entra".into());
    assert!(!session::needs_secret(&cosmos));
    cosmos
        .params
        .insert("auth".into(), "service_principal".into());
    assert!(session::needs_secret(&cosmos));
    cosmos.password = Some("s".into());
    assert!(!session::needs_secret(&cosmos));

    // The emulator with a blank key: the preset fills the emulator's public key.
    let mut emulator = ConnectionConfig::new(DbKind::Cosmos);
    emulator.params.insert("emulator".into(), "true".into());
    assert!(
        !session::needs_secret(&emulator),
        "the emulator key applies"
    );
    emulator
        .params
        .insert("auth".into(), "connection_string".into());
    assert!(
        session::needs_secret(&emulator),
        "a connection string is typed"
    );

    let mut mongo = ConnectionConfig::new(DbKind::MongoDb);
    mongo.host = Some("db.example.com".into());
    assert!(!session::needs_secret(&mongo), "no user, no password");
    mongo.user = Some("ada".into());
    assert!(session::needs_secret(&mongo));
    mongo
        .params
        .insert("authMechanism".into(), "MONGODB-X509".into());
    assert!(!session::needs_secret(&mongo));
}

#[test]
fn an_entra_cosmos_connection_asks_the_token_hook_for_cosmos() {
    let mut cosmos = ConnectionConfig::new(DbKind::Cosmos);
    cosmos.params.insert("auth".into(), "entra".into());
    let id = kubiq_proto::ids::ConnectionId::generate();
    cosmos.params.insert("connection".into(), id.to_string());
    let asked = Arc::new(Mutex::new(None));
    let seen = asked.clone();
    let tokens: TokenLookup = Arc::new(move |c, resource: &str| {
        *seen.lock().unwrap() = Some((c, resource.to_string()));
        Ok("t".into())
    });
    let source = session::entra_token(Some(&tokens), &cosmos)
        .unwrap()
        .expect("a token source");
    assert_eq!(source().unwrap(), "t");
    assert_eq!(
        *asked.lock().unwrap(),
        Some((id, kubiq_db::conn::cosmos::AZURE_RESOURCE.to_string()))
    );
    cosmos.params.insert("auth".into(), "key".into());
    assert!(
        session::entra_token(Some(&tokens), &cosmos)
            .unwrap()
            .is_none()
    );
}

#[test]
fn the_tree_lists_databases_objects_and_columns() {
    let rig = Rig::new();
    let conn = rig.people();
    let tree = |node: DbNode| {
        rig.send(Message::DbTree {
            project_id: rig.project,
            conn,
            node,
            kept: false,
        });
        rig.next(|m| match m {
            Message::DbTreeListing { result, .. } => Some(result),
            _ => None,
        })
        .expect("a listing")
    };
    let DbListing::Names(databases) = tree(DbNode::Databases) else {
        panic!("names")
    };
    assert!(databases.contains(&"main".to_string()));
    let DbListing::Objects(objects) = tree(DbNode::Objects {
        database: "main".into(),
        schema: None,
    }) else {
        panic!("objects")
    };
    assert!(
        objects
            .iter()
            .any(|o| o.name == "person" && o.kind == ObjectKind::Table)
    );
    let DbListing::Columns(columns) = tree(DbNode::Columns { table: person() }) else {
        panic!("columns")
    };
    assert_eq!(
        columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["id", "name"]
    );
    assert!(columns[0].is_pk);
}

/// Ask one node of the tree, and answer its listing and when a kept one was read.
fn ask_tree(
    rig: &Rig,
    conn: DbConnId,
    node: DbNode,
    kept: bool,
) -> (
    Result<DbListing, DbFailure>,
    Option<chrono::DateTime<chrono::Utc>>,
) {
    rig.send(Message::DbTree {
        project_id: rig.project,
        conn,
        node: node.clone(),
        kept,
    });
    rig.next(|m| match m {
        Message::DbTreeListing {
            node: of,
            result,
            kept,
            ..
        } if of == node => Some((result, kept)),
        _ => None,
    })
}

#[test]
fn the_structure_is_kept_and_answers_without_the_database() {
    let rig = Rig::new();
    let conn = rig.people();
    let person = DbNode::Table { table: person() };
    // Nothing is kept: the ask goes to the database, and the walk follows it down.
    let (listing, kept) = ask_tree(&rig, conn, DbNode::Databases, true);
    assert!(listing.is_ok() && kept.is_none());
    let file = rig
        .dir
        .path()
        .join("config/projects")
        .join(rig.project.to_string())
        .join("local")
        .join(super::kept::FILE);
    let started = Instant::now();
    loop {
        let rows: i64 = rusqlite::Connection::open(&file)
            .and_then(|db| {
                db.query_row(
                    "SELECT count(*) FROM listing_1 WHERE node LIKE '%\"person\"%'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap_or_default();
        if rows > 0 {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the walk never kept the table"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    rig.send(Message::DbDisconnect {
        project_id: rig.project,
        conn,
    });
    std::fs::remove_file(rig.dir.path().join("people.sqlite")).unwrap();
    let (listing, kept) = ask_tree(&rig, conn, person.clone(), true);
    let Ok(DbListing::Table { columns, parts }) = listing else {
        panic!("{listing:?}")
    };
    assert!(kept.is_some(), "it says when it was read");
    assert_eq!(columns.len(), 2);
    assert!(
        parts
            .iter()
            .any(|p| p.kind == kubiq_db::PartKind::PrimaryKey && p.detail == "(id)")
    );
    // The same ask without `kept` needs the database, which is gone.
    let (listing, _) = ask_tree(&rig, conn, person, false);
    assert!(listing.is_err());

    rig.send(Message::DeleteDbConnection {
        project_id: rig.project,
        id: conn,
    });
    rig.listed();
    let left: i64 = rusqlite::Connection::open(&file)
        .unwrap()
        .query_row("SELECT count(*) FROM listing_1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0, "a removed connection leaves nothing");
}

#[test]
fn table_props_are_refused_off_postgres_advanced() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let request = DbQueryId::generate();
    rig.send(Message::DbTableProps {
        project_id: rig.project,
        conn,
        request,
        table: TableRef::new(Some("main"), None, "person"),
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbTablePropsResult {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);
}

#[test]
fn roles_and_admin_changes_are_refused_off_postgres_advanced() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Rw);
    let request = DbQueryId::generate();
    rig.send(Message::DbRoles {
        project_id: rig.project,
        conn,
        request,
        database: None,
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbRolesResult {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);

    let request = DbQueryId::generate();
    rig.send(Message::DbAdminApply {
        project_id: rig.project,
        conn,
        request,
        database: None,
        changes: kubiq_proto::db::AdminBatch::Pg(vec![kubiq_proto::db::PgChange::DropRole {
            name: "x".into(),
        }]),
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbAdminApplied {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.unwrap_err().failure.kind, DbFailureKind::Unsupported);
}

#[test]
fn a_sql_server_batch_is_refused_off_sql_server_advanced() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Rw);
    let request = DbQueryId::generate();
    rig.send(Message::DbAdminApply {
        project_id: rig.project,
        conn,
        request,
        database: None,
        changes: kubiq_proto::db::AdminBatch::Ms(vec![
            kubiq_db::mssql::change::MsChange::DropLogin { name: "x".into() },
        ]),
    });
    let result = rig.next(|m| match m {
        Message::DbAdminApplied {
            request: r, result, ..
        } if r == request => Some(result),
        _ => None,
    });
    assert_eq!(result.unwrap_err().failure.kind, DbFailureKind::Unsupported);
}

#[test]
fn a_batch_runs_only_on_its_own_engine() {
    use jobs::same_engine;
    assert!(same_engine(DbKind::MsSql, DbKind::MsSql).is_ok());
    assert!(same_engine(DbKind::Postgres, DbKind::Postgres).is_ok());
    let cross = same_engine(DbKind::MsSql, DbKind::Postgres).unwrap_err();
    assert_eq!(cross.kind, DbFailureKind::Unsupported);
    assert!(cross.message.contains("SQL Server"), "{}", cross.message);
    let cross = same_engine(DbKind::Postgres, DbKind::MsSql).unwrap_err();
    assert!(cross.message.contains("PostgreSQL"), "{}", cross.message);
    // an engine with no advanced mode keeps its old answer
    let none = same_engine(DbKind::Postgres, DbKind::Sqlite).unwrap_err();
    assert_eq!(none.message, "This engine has no advanced mode.");
}

#[test]
fn a_postgres_only_feature_is_refused_on_sql_server_by_name() {
    use kubiq_proto::db::AdminFeature;
    let refused = jobs::serves(DbKind::MsSql, AdminFeature::Settings).unwrap_err();
    assert_eq!(refused.kind, DbFailureKind::Unsupported);
    assert!(
        refused.message.contains("SQL Server"),
        "{}",
        refused.message
    );
    assert!(refused.message.contains("Settings"), "{}", refused.message);
    for feature in [
        AdminFeature::TableProps,
        AdminFeature::Principals,
        AdminFeature::Apply,
        AdminFeature::Activity,
    ] {
        assert!(jobs::serves(DbKind::MsSql, feature).is_ok());
    }
    assert!(jobs::serves(DbKind::Postgres, AdminFeature::Backup).is_ok());
    let none = jobs::serves(DbKind::Sqlite, AdminFeature::TableProps).unwrap_err();
    assert_eq!(none.message, "This engine has no advanced mode.");
}

#[test]
fn the_sql_server_advanced_mode_needs_2017_or_azure() {
    use kubiq_db::mssql::{MsServer, version};
    let server = |major, engine_edition| MsServer {
        major,
        engine_edition,
        ..Default::default()
    };
    assert!(jobs::ms_gate(&server(14, version::ENGINE_STANDARD)).is_ok());
    assert!(jobs::ms_gate(&server(16, version::ENGINE_ENTERPRISE)).is_ok());
    // Azure SQL Database answers 12, and has the mode
    assert!(jobs::ms_gate(&server(12, version::ENGINE_AZURE_SQL_DATABASE)).is_ok());
    let old = jobs::ms_gate(&server(13, version::ENGINE_ENTERPRISE)).unwrap_err();
    assert_eq!(old.kind, DbFailureKind::Unsupported);
    assert!(old.message.contains("2017"), "{}", old.message);
    assert!(old.message.contains("version 13"), "{}", old.message);
}

#[test]
fn a_failing_sql_server_step_names_its_change_in_run_order() {
    use kubiq_db::mssql::change::{LoginSource, MsChange, MsPassword};
    // given order: create a login, drop one; run order: the drop first
    let batch = kubiq_proto::db::AdminBatch::Ms(vec![
        MsChange::CreateLogin {
            name: "new".into(),
            source: LoginSource::Password {
                password: MsPassword("s3cret".into()),
                must_change: false,
            },
            options: Default::default(),
        },
        MsChange::DropLogin { name: "old".into() },
    ]);
    let steps = jobs::batch_steps(&batch).unwrap();
    assert_eq!(
        steps.iter().map(|s| s.item).collect::<Vec<_>>(),
        [1, 0],
        "the drop runs before the create"
    );
    // the password runs, and is shown masked
    assert!(steps[1].secret && steps[1].run.contains("s3cret"));
    assert!(!steps[1].shown.contains("s3cret"));
    let (item, shown) = jobs::failed_step(&steps, 1);
    assert_eq!(item, 0);
    assert!(shown.starts_with("CREATE LOGIN [new]") && !shown.contains("s3cret"));
    assert_eq!(jobs::failed_step(&steps, 0), (1, "DROP LOGIN [old]"));
    // a step past the end is the last step
    let (item, _) = jobs::failed_step(&steps, 9);
    assert_eq!(item, 0);
    assert_eq!(jobs::failed_step(&[], 0), (0, ""));

    // the error of the batch names the change, or no change
    use kubiq_db::DbError;
    use kubiq_db::driver::MsBatchError;
    let none = u32::MAX;
    let f = jobs::ms_failure(&steps, MsBatchError::BeforeAny(DbError::Query("no".into())));
    assert_eq!((f.index, f.statement.as_str()), (none, ""), "nothing ran");
    let f = jobs::ms_failure(&steps, MsBatchError::Step(1, DbError::Query("no".into())));
    assert_eq!(f.index, 0);
    assert!(f.statement.starts_with("CREATE LOGIN [new]") && !f.statement.contains("s3cret"));
    for lost in [
        DbError::Timeout,
        DbError::Cancelled,
        DbError::Disconnected("x".into()),
    ] {
        let f = jobs::ms_failure(&steps, MsBatchError::Commit(lost));
        assert_eq!((f.index, f.statement.as_str()), (none, "COMMIT"));
        assert_eq!(f.failure.kind, DbFailureKind::Timeout);
        assert!(f.failure.message.contains("may or may not be committed"));
    }
    let f = jobs::ms_failure(&steps, MsBatchError::Commit(DbError::Query("3902".into())));
    assert_eq!((f.index, f.statement.as_str()), (none, "COMMIT"));
    assert_eq!(f.failure.kind, DbFailureKind::Query);
    assert!(
        f.failure.message.contains("rolled back"),
        "{}",
        f.failure.message
    );

    // PostgreSQL keeps the given order
    let pg = kubiq_proto::db::AdminBatch::Pg(vec![
        kubiq_db::pg::change::PgChange::DropRole { name: "b".into() },
        kubiq_db::pg::change::PgChange::DropRole { name: "a".into() },
    ]);
    let steps = jobs::batch_steps(&pg).unwrap();
    assert_eq!(steps.iter().map(|s| s.item).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn activity_and_signals_are_refused_off_postgres_advanced() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Rw);
    let request = DbQueryId::generate();
    rig.send(Message::DbActivity {
        project_id: rig.project,
        conn,
        request,
        database: None,
        top: None,
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbActivityResult {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);

    let request = DbQueryId::generate();
    rig.send(Message::DbSignalBackend {
        project_id: rig.project,
        conn,
        request,
        pid: 4121,
        terminate: true,
        backend_start: None,
        database: None,
    });
    let (asked, pid, result) = rig.next(|m| match m {
        Message::DbBackendSignaled {
            request,
            pid,
            result,
            ..
        } => Some((request, pid, result)),
        _ => None,
    });
    assert_eq!((asked, pid), (request, 4121));
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);
}

#[test]
fn maintenance_is_refused_off_postgres_advanced() {
    use kubiq_proto::db::{MaintenanceAction, MaintenanceTarget, VacuumOptions};
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Rw);
    let job = kubiq_proto::ids::DbJobId::generate();
    let target = MaintenanceTarget::Database {
        name: "main".into(),
    };
    let action = MaintenanceAction::Vacuum(VacuumOptions::default());
    rig.send(Message::DbMaintenance {
        project_id: rig.project,
        conn,
        job,
        database: None,
        target: target.clone(),
        action: action.clone(),
    });
    let (done, result, elapsed) = rig.next(|m| match m {
        Message::DbJobFinished {
            job,
            result,
            elapsed_ms,
            ..
        } => Some((job, result, elapsed_ms)),
        Message::DbJobStarted { .. } => panic!("a refused job started"),
        _ => None,
    });
    assert_eq!(done, job);
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);
    assert!(elapsed < 60_000);
    // A Stop of a job that has ended is no error and answers nothing.
    rig.send(Message::DbJobCancel {
        project_id: rig.project,
        conn,
        job,
    });

    let report = rig.agents().maintenance(
        rig.project,
        &rig.project_path(),
        conn,
        None,
        target,
        action,
        std::time::Duration::from_secs(10),
    );
    assert_eq!(report.result.unwrap_err().kind, DbFailureKind::Unsupported);
    assert!(report.statement.is_none());
}

#[test]
fn tablespaces_and_settings_are_refused_off_postgres_advanced() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let request = DbQueryId::generate();
    rig.send(Message::DbTablespaces {
        project_id: rig.project,
        conn,
        request,
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbTablespacesResult {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);

    let request = DbQueryId::generate();
    rig.send(Message::DbSettings {
        project_id: rig.project,
        conn,
        request,
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbSettingsResult {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.unwrap_err().kind, DbFailureKind::Unsupported);
}

const PERSON_DBML: &str =
    "Table person {\n  id INTEGER [pk, increment]\n  name TEXT [not null]\n}\n";

#[test]
fn a_window_exports_dbml_and_an_agent_too() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let request = kubiq_proto::ids::DbExportId::generate();
    rig.send(Message::DbExportDbml {
        project_id: rig.project,
        conn,
        request,
        database: None,
        scope: StructureScope::default(),
    });
    let (asked, result) = rig.next(|m| match m {
        Message::DbDbmlReady {
            request, result, ..
        } => Some((request, result)),
        _ => None,
    });
    assert_eq!(asked, request);
    assert_eq!(result.as_deref(), Ok(PERSON_DBML));

    let scope = StructureScope {
        schema: None,
        tables: vec!["person".into()],
    };
    let dbml = rig
        .agents()
        .dbml(
            "agent-a",
            rig.project,
            &rig.project_path(),
            conn,
            None,
            scope,
            Duration::from_secs(20),
        )
        .expect("dbml");
    assert_eq!(dbml, PERSON_DBML);
}

#[test]
fn a_table_page_carries_rows_columns_and_the_exact_count() {
    let rig = Rig::new();
    let conn = rig.people();
    let page = |filter: &str, count: bool| {
        let query = DbQueryId::generate();
        rig.send(Message::DbTablePage {
            project_id: rig.project,
            conn,
            session: DbSessionId::generate(),
            query,
            table: Box::new(person()),
            filter: filter.into(),
            order_by: "id desc".into(),
            limit: 1,
            offset: 0,
            count,
            read_only: true,
        });
        rig.next(|m| match m {
            Message::DbTablePageResult {
                query: q, result, ..
            } if q == query => Some(result),
            _ => None,
        })
    };
    let first = page("", true).expect("a page");
    assert_eq!(
        first.rows.rows,
        vec![vec![Value::Int(2), Value::Text("grace".into())]]
    );
    assert_eq!(first.exact_count, Some(2));
    assert_eq!(first.columns.len(), 2);
    assert!(first.columns[0].is_pk);

    // A fragment that is not one read statement is refused before it is sent anywhere.
    let refused = page("1=1; DELETE FROM person", false).unwrap_err();
    assert_eq!(refused.kind, DbFailureKind::Query);
    assert_eq!(
        rig.rows(conn, "SELECT count(*) FROM person"),
        vec![vec![Value::Int(2)]]
    );
}

#[test]
fn a_query_returns_rows_and_counts_a_write() {
    let rig = Rig::new();
    let conn = rig.people();
    let session = DbSessionId::generate();
    let results = rig.run(
        conn,
        session,
        &[
            "UPDATE person SET name = 'ADA' WHERE id = 1",
            "SELECT name FROM person ORDER BY id",
            "SELECT nope FROM person",
            "SELECT 'never runs'",
        ],
        DbRunOptions::default(),
    );
    // The failure ends the run: three replies, not four.
    assert_eq!(results.len(), 3);
    assert!(matches!(results[0], Ok(DbOutcome::Affected(1))));
    let Ok(DbOutcome::Rows(rows)) = &results[1] else {
        panic!("rows")
    };
    assert_eq!(rows.rows[0], vec![Value::Text("ADA".into())]);
    assert_eq!(results[2].as_ref().unwrap_err().kind, DbFailureKind::Query);
}

#[test]
fn a_read_only_run_is_refused_by_the_parser_before_the_server_sees_it() {
    let rig = Rig::new();
    let conn = rig.people();
    let opts = DbRunOptions {
        read_only: true,
        ..DbRunOptions::default()
    };
    let results = rig.run(conn, DbSessionId::generate(), &["DELETE FROM person"], opts);
    let refused = results[0].as_ref().unwrap_err();
    assert_eq!(refused.kind, DbFailureKind::ReadOnly);
    assert!(refused.message.contains("read-only"), "{}", refused.message);
    assert_eq!(
        rig.rows(conn, "SELECT count(*) FROM person"),
        vec![vec![Value::Int(2)]]
    );

    // A read-only *connection* makes every run read-only, whatever the message says.
    let ro = rig.save(None, rig.sqlite_config("people", true), SecretEdit::Keep);
    let ro = ro.iter().find(|c| c.config.read_only).unwrap().id;
    let results = rig.run(
        ro,
        DbSessionId::generate(),
        &["INSERT INTO person (name) VALUES ('x')"],
        DbRunOptions::default(),
    );
    assert_eq!(
        results[0].as_ref().unwrap_err().kind,
        DbFailureKind::ReadOnly
    );
    // And the edits path says no before rendering anything.
    let columns = ColumnMeta::new(DbKind::Sqlite, "name", "TEXT");
    let session = DbSessionId::generate();
    let query = DbQueryId::generate();
    rig.send(Message::DbApplyEdits {
        project_id: rig.project,
        conn: ro,
        session,
        query,
        table: Box::new(person()),
        edits: vec![kubiq_proto::db::RowEdit::Insert {
            values: vec![(columns, Value::Text("x".into()))],
        }],
    });
    let applied = rig.next(|m| match m {
        Message::DbEditsApplied { result, .. } => Some(result),
        _ => None,
    });
    assert_eq!(applied.unwrap_err().failure.kind, DbFailureKind::ReadOnly);
}

#[test]
fn a_batch_of_edits_is_one_transaction_and_a_failure_rolls_all_of_it_back() {
    let rig = Rig::new();
    let conn = rig.people();
    rig.send(Message::DbTree {
        project_id: rig.project,
        conn,
        node: DbNode::Columns { table: person() },
        kept: false,
    });
    let DbListing::Columns(columns) = rig
        .next(|m| match m {
            Message::DbTreeListing { result, .. } => Some(result),
            _ => None,
        })
        .unwrap()
    else {
        panic!("columns")
    };
    let insert = |id: i64, name: &str| kubiq_proto::db::RowEdit::Insert {
        values: vec![
            (columns[0].clone(), Value::Int(id)),
            (columns[1].clone(), Value::Text(name.into())),
        ],
    };
    let apply = |edits: Vec<kubiq_proto::db::RowEdit>| {
        rig.send(Message::DbApplyEdits {
            project_id: rig.project,
            conn,
            session: DbSessionId::generate(),
            query: DbQueryId::generate(),
            table: Box::new(person()),
            edits,
        });
        rig.next(|m| match m {
            Message::DbEditsApplied { result, .. } => Some(result),
            _ => None,
        })
    };

    // The second insert repeats the key: the first one goes with it.
    let failed = apply(vec![insert(10, "linus"), insert(10, "again")]).unwrap_err();
    assert_eq!(failed.index, 1);
    assert!(failed.statement.contains("again"), "{}", failed.statement);
    assert_eq!(failed.failure.kind, DbFailureKind::Query);
    assert_eq!(
        rig.rows(conn, "SELECT count(*) FROM person"),
        vec![vec![Value::Int(2)]]
    );

    assert_eq!(apply(vec![insert(10, "linus"), insert(11, "ken")]), Ok(2));
    assert_eq!(
        rig.rows(conn, "SELECT count(*) FROM person"),
        vec![vec![Value::Int(4)]]
    );
}

#[test]
fn a_long_query_is_stopped_by_its_cancel() {
    let rig = Rig::new();
    let conn = rig.people();
    let session = DbSessionId::generate();
    let query = DbQueryId::generate();
    rig.send(Message::DbQuery {
        project_id: rig.project,
        conn,
        session,
        query,
        database: None,
        // Never ends on its own.
        statements: vec![
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c"
                .into(),
        ],
        run: DbRun::Query,
        // A backstop, so a cancel that did nothing fails the test as a timeout, not a hang.
        opts: DbRunOptions {
            timeout_ms: Some(20_000),
            ..DbRunOptions::default()
        },
    });
    std::thread::sleep(Duration::from_millis(400));
    let stopped_at = Instant::now();
    rig.send(Message::DbCancel {
        project_id: rig.project,
        session,
        query,
    });
    let results = rig.collect(query);
    assert_eq!(
        results[0].as_ref().unwrap_err().kind,
        DbFailureKind::Cancelled
    );
    assert!(stopped_at.elapsed() < Duration::from_secs(10));

    // The session survives it.
    let again = rig.run(conn, session, &["SELECT 1"], DbRunOptions::default());
    assert!(again[0].is_ok());
    // The worker sends the reply before it drops its in-flight entry, so give it a moment.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while rig.db.inner.runs.in_flight() != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rig.db.inner.runs.in_flight(), 0);
}

#[test]
fn a_password_that_cannot_be_opened_is_a_prompt_and_the_answer_connects() {
    let rig = Rig::new();
    let conn = rig.save(
        None,
        rig.sqlite_config("local", false),
        SecretEdit::Set(Secret::new("hunter2")),
    )[0]
    .id;
    rig.keys.lose();
    rig.send(Message::DbTree {
        project_id: rig.project,
        conn,
        node: DbNode::Databases,
        kept: false,
    });
    let result = rig.next(|m| match m {
        Message::DbTreeListing { result, .. } => Some(result),
        _ => None,
    });
    assert_eq!(result.unwrap_err().kind, DbFailureKind::NeedsPassword);

    rig.send(Message::DbPassword {
        project_id: rig.project,
        conn,
        password: Secret::new("hunter3"),
        remember: false,
    });
    let state = rig.next(|m| match m {
        Message::DbConnectionState {
            state: state @ (DbConnState::Connected { .. } | DbConnState::Failed(_)),
            ..
        } => Some(state),
        _ => None,
    });
    assert!(matches!(state, DbConnState::Connected { .. }), "{state:?}");
    assert_eq!(
        rig.db.inner.secrets.state(rig.project, conn),
        PasswordState::Session
    );
}

#[test]
fn a_test_reports_the_server_and_a_new_file_is_created_once() {
    let rig = Rig::new();
    let probe = DbProbeId::generate();
    rig.send(Message::TestDbConnection {
        project_id: rig.project,
        probe,
        id: None,
        config: Box::new(rig.sqlite_config("probe", false)),
        password: SecretEdit::Keep,
        ssh: None,
    });
    let tested = rig.next(|m| match m {
        Message::DbTested {
            probe: p, result, ..
        } if p == probe => Some(result),
        _ => None,
    });
    assert!(!tested.expect("connects").is_empty());

    let path = rig
        .dir
        .path()
        .join("fresh.sqlite")
        .to_string_lossy()
        .into_owned();
    for expect_created in [true, false] {
        rig.send(Message::CreateDbFile {
            project_id: rig.project,
            path: path.clone(),
        });
        let created = rig.next(|m| match m {
            Message::DbFileCreated { .. } => Some(true),
            Message::DbFileError { .. } => Some(false),
            _ => None,
        });
        assert_eq!(created, expect_created);
    }
}

#[test]
fn closing_a_window_closes_its_sessions() {
    let rig = Rig::new();
    rig.people();
    assert!(rig.db.session_count() >= 1);
    rig.db.client_gone(rig.client.id());
    assert_eq!(rig.db.session_count(), 0);
}

#[test]
fn an_advanced_toggle_keeps_an_open_transaction_and_an_edit_ends_it() {
    let rig = Rig::new();
    let conn = rig.people();
    let tab = DbSessionId::generate();
    let count = |rig: &Rig| match rig
        .run(
            conn,
            tab,
            &["SELECT count(*) FROM person"],
            DbRunOptions::default(),
        )
        .remove(0)
    {
        Ok(DbOutcome::Rows(rows)) => rows.rows[0][0].clone(),
        other => panic!("expected rows, got {other:?}"),
    };
    let open = |rig: &Rig| {
        let results = rig.run(
            conn,
            tab,
            &["BEGIN", "INSERT INTO person (name) VALUES ('linus')"],
            DbRunOptions::default(),
        );
        assert!(results.iter().all(Result::is_ok), "{results:?}");
    };
    let save = |rig: &Rig, name: &str, advanced: bool| {
        let mut config = rig.sqlite_config("people", false);
        config.name = name.into();
        rig.send(Message::SaveDbConnection {
            project_id: rig.project,
            id: Some(conn),
            config: Box::new(config),
            password: SecretEdit::Keep,
            remember: true,
            agent: None,
            ssh: None,
            advanced,
        });
        rig.listed();
    };
    open(&rig);
    assert_eq!(count(&rig), Value::Int(3));

    // The advanced switch alone: the tab's transaction is still open.
    save(&rig, "people", true);
    assert_eq!(count(&rig), Value::Int(3));

    // An edit of the definition redials: the uncommitted row is gone.
    save(&rig, "renamed", false);
    assert_eq!(count(&rig), Value::Int(2));
}

#[test]
fn only_a_change_of_the_advanced_switch_is_advanced_only() {
    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.name = "main".into();
    let before = StoredConnection::new(DbConnId::generate(), config);
    let mut after = before.clone();
    after.advanced = !before.advanced;
    assert!(advanced_only(&before, &after));
    let mut renamed = after.clone();
    renamed.config.name = "other".into();
    assert!(!advanced_only(&before, &renamed));
    let mut tunnelled = after.clone();
    tunnelled.ssh = Some(kubiq_proto::ids::SshProfileId::generate());
    assert!(!advanced_only(&before, &tunnelled));
    let mut opened = after;
    opened.agent.description = "orders".into();
    assert!(!advanced_only(&before, &opened));
}

// ---- agents -------------------------------------------------------------------------------------

#[test]
fn agent_settings_keep_their_invariants_on_save() {
    let rig = Rig::new();
    let access = |listed: &[DbConnection], id: DbConnId| {
        let c = listed.iter().find(|c| c.id == id).unwrap();
        (c.agent.access, c.agent.default)
    };
    let a = rig.save_agent(
        None,
        rig.sqlite_config("a", false),
        SecretEdit::Keep,
        Some(agent(DbAgentAccess::Rw, true, "first")),
    )[0]
    .id;

    // Made read-only: `rw` becomes `ro`, and `None` keeps the rest of what is saved.
    let listed = rig.save(Some(a), rig.sqlite_config("a", true), SecretEdit::Keep);
    assert_eq!(access(&listed, a), (DbAgentAccess::Ro, true));
    assert_eq!(listed[0].agent.description, "first");

    // A second default takes it from the first.
    let listed = rig.save_agent(
        None,
        rig.sqlite_config("b", false),
        SecretEdit::Keep,
        Some(agent(DbAgentAccess::Rw, true, "")),
    );
    let b = listed.iter().find(|c| c.config.name == "b").unwrap().id;
    assert_eq!(access(&listed, a), (DbAgentAccess::Ro, false));
    assert_eq!(access(&listed, b), (DbAgentAccess::Rw, true));

    // A default agents cannot see is no default, and takes it from nobody.
    let listed = rig.save_agent(
        None,
        rig.sqlite_config("c", false),
        SecretEdit::Keep,
        Some(agent(DbAgentAccess::None, true, "")),
    );
    let c = listed.iter().find(|c| c.config.name == "c").unwrap().id;
    assert_eq!(access(&listed, c), (DbAgentAccess::None, false));
    assert_eq!(access(&listed, b), (DbAgentAccess::Rw, true));

    // Only the two open to agents are listed to them.
    let seen: Vec<_> = rig
        .agents()
        .connections(rig.project, &rig.project_path())
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(seen, [a, b]);
}

#[test]
fn the_access_overlay_is_local_and_the_description_shared() {
    let rig = Rig::new();
    let id = rig.save_agent(
        None,
        rig.sqlite_config("a", false),
        SecretEdit::Keep,
        Some(agent(DbAgentAccess::Ro, true, "orders, read them")),
    )[0]
    .id;
    let data = rig.db.inner.dirs.data(rig.project);
    let shared = std::fs::read_to_string(data.db_connections()).unwrap();
    assert!(
        shared.contains("orders, read them") && !shared.contains("access"),
        "{shared}"
    );
    let local = std::fs::read_to_string(rig.db.inner.files(rig.project).agents).unwrap();
    assert!(rig.db.inner.files(rig.project).agents.ends_with(format!(
        "projects/{}/local/{}",
        rig.project,
        store::AGENTS_FILE
    )));
    assert!(
        local.contains(&id.to_string()) && local.contains("access = \"ro\""),
        "{local}"
    );

    // Another service over the same root reads both halves back.
    let again = Db::with_keys(rig.dir.path().join("config"), rig.keys.clone());
    again.handle(
        rig.ctx(),
        Message::DbConnections {
            project_id: rig.project,
        },
    );
    assert_eq!(
        rig.listed()[0].agent,
        agent(DbAgentAccess::Ro, true, "orders, read them")
    );
}

#[test]
fn a_read_only_agent_run_refuses_an_update() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Rw);
    let refused = rig.agent_run(conn, &["UPDATE person SET name = 'x'"], true, 10);
    assert_eq!(refused.len(), 1);
    assert_eq!(
        refused[0].outcome.as_ref().unwrap_err().kind,
        DbFailureKind::ReadOnly
    );
    assert_eq!(refused[0].kind, "UPDATE");

    // At `ro`, even a run that asks to write is refused before anything is queued.
    rig.set_access(conn, DbAgentAccess::Ro);
    let refused = rig.agent_run(conn, &["UPDATE person SET name = 'x'"], false, 10);
    assert_eq!(
        refused[0].outcome.as_ref().unwrap_err().kind,
        DbFailureKind::ReadOnly
    );
    assert_eq!(
        rig.rows(conn, "SELECT count(*) FROM person WHERE name = 'x'"),
        vec![vec![Value::Int(0)]]
    );

    // At `rw` a write runs and is counted; at `none` the connection is not there at all.
    rig.set_access(conn, DbAgentAccess::Rw);
    let wrote = rig.agent_run(
        conn,
        &["UPDATE person SET name = 'x' WHERE id = 1"],
        false,
        10,
    );
    assert!(
        matches!(wrote[0].outcome, Ok(DbOutcome::Affected(1))),
        "{wrote:?}"
    );
    rig.set_access(conn, DbAgentAccess::None);
    let refused = rig.agent_run(conn, &["SELECT 1"], true, 10);
    assert_eq!(
        refused[0].outcome.as_ref().unwrap_err().kind,
        DbFailureKind::NotFound
    );
}

#[test]
fn an_agent_run_is_capped_at_its_row_limit() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let results = rig.agent_run(
        conn,
        &[
            "SELECT 1 AS n UNION ALL SELECT 2 UNION ALL SELECT 3",
            "SELECT name FROM person",
        ],
        true,
        2,
    );
    assert_eq!(results.len(), 2);
    let Ok(DbOutcome::Rows(first)) = &results[0].outcome else {
        panic!("rows: {results:?}")
    };
    assert_eq!((first.rows.len(), first.truncated), (2, true));
    let Ok(DbOutcome::Rows(second)) = &results[1].outcome else {
        panic!("rows")
    };
    assert_eq!((second.rows.len(), second.truncated), (2, false));
}

#[test]
fn an_agent_sees_the_tree_of_a_connection_open_to_it() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let listing = rig
        .agents()
        .tree(
            "agent-a",
            rig.project,
            &rig.project_path(),
            conn,
            DbNode::Columns { table: person() },
            Duration::from_secs(20),
        )
        .expect("columns");
    let DbListing::Columns(columns) = listing else {
        panic!("columns")
    };
    assert_eq!(columns.len(), 2);
}

#[test]
fn editor_modes_detect_a_change_since_the_agents_last_write() {
    let editors = Editors::default();
    let project = ProjectId::generate();
    let conn = DbConnId::generate();
    let (opened, touched) = editors.open("a", "Agent A", project, "q", conn, None, None);
    assert!(opened.created && touched && !opened.changed_since_last_write);
    assert_eq!(opened.editor.rev, 0);

    // The agent writes; nobody else has.
    let (wrote, _) = editors
        .edit(
            "a",
            "Agent A",
            project,
            "q",
            "SELECT 1".into(),
            EditMode::KeepIfUserChanged,
        )
        .unwrap();
    assert!(!wrote.kept && !wrote.changed_since_last_write);
    assert_eq!(
        (wrote.editor.rev, wrote.editor.text.as_str()),
        (1, "SELECT 1")
    );
    assert_eq!(wrote.last_edited_by, Some(EditedBy::Agent("a".into())));

    // The user edits from rev 1: accepted. An edit from rev 1 again is stale.
    let session = wrote.editor.session;
    assert!(matches!(
        editors.user_edit(project, session, "SELECT 2".into(), 1),
        UserEdit::Applied(ref e) if e.rev == 2
    ));
    assert!(matches!(
        editors.user_edit(project, session, "SELECT 3".into(), 1),
        UserEdit::Stale(ref e) if e.text == "SELECT 2"
    ));
    assert_eq!(
        editors.user_edit(project, session, "SELECT 2".into(), 2),
        UserEdit::Unchanged
    );

    // keep_if_user_changed leaves the user's text.
    let (kept, touched) = editors
        .edit(
            "a",
            "Agent A",
            project,
            "q",
            "SELECT 9".into(),
            EditMode::KeepIfUserChanged,
        )
        .unwrap();
    assert!(kept.kept && kept.changed_since_last_write && !touched);
    assert_eq!(kept.editor.text, "SELECT 2");
    assert_eq!(kept.last_edited_by, Some(EditedBy::User));

    // overwrite_return_previous writes and hands back what it replaced.
    let (over, _) = editors
        .edit(
            "a",
            "Agent A",
            project,
            "q",
            "SELECT 9".into(),
            EditMode::OverwriteReturnPrevious,
        )
        .unwrap();
    assert_eq!(over.previous_text.as_deref(), Some("SELECT 2"));
    assert_eq!(
        (over.editor.rev, over.editor.text.as_str()),
        (3, "SELECT 9")
    );

    // ... and with nothing changed since, returns nothing; force says whether others had.
    let (again, _) = editors
        .edit(
            "a",
            "Agent A",
            project,
            "q",
            "SELECT 10".into(),
            EditMode::OverwriteReturnPrevious,
        )
        .unwrap();
    assert_eq!(again.previous_text, None);
    let (forced, _) = editors
        .edit(
            "a",
            "Agent A",
            project,
            "q",
            "SELECT 11".into(),
            EditMode::Force,
        )
        .unwrap();
    assert!(!forced.changed_since_last_write);

    // Another agent that never wrote sees the editor changed; its own namespace is separate.
    let (other, _) = editors.open("b", "Agent B", project, "q", conn, None, None);
    assert!(other.created && other.editor.session != session);
    assert!(
        editors
            .read("a", project, "q")
            .is_some_and(|r| !r.changed_since_last_write)
    );
    assert!(
        editors
            .edit("c", "C", project, "q", String::new(), EditMode::Force)
            .is_none()
    );
    assert_eq!(editors.list(project).len(), 2);
}

#[test]
fn an_agents_editor_run_is_shown_to_everyone_and_any_window_may_stop_it() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let agents = rig.agents();
    let opened = agents.open_editor(
        "agent-a",
        "Agent A",
        rig.project,
        "people",
        conn,
        None,
        Some("SELECT name FROM person ORDER BY id; SELECT 2".into()),
    );
    let announced = rig.next(|m| match m {
        Message::DbEditorChanged { editor, reveal, .. } => Some((editor, reveal)),
        _ => None,
    });
    assert_eq!(announced.0.text, opened.editor.text);
    assert!(announced.1, "a new editor's tab is revealed");

    // The window lists it.
    rig.send(Message::DbEditors {
        project_id: rig.project,
    });
    let listed = rig.next(|m| match m {
        Message::DbEditorsListed { editors, .. } => Some(editors),
        _ => None,
    });
    assert_eq!(listed.len(), 1);

    let results = agents
        .run_editor(
            "agent-a",
            rig.project,
            &rig.project_path(),
            "people",
            true,
            Duration::from_secs(20),
            10,
        )
        .expect("ran");
    assert_eq!(results.len(), 2);
    let session = opened.editor.session;
    let query = rig.next(|m| match m {
        Message::DbAgentRun {
            session: s,
            query,
            statements,
            ..
        } if s == session => {
            assert_eq!(statements.len(), 2);
            Some(query)
        }
        _ => None,
    });
    let shown = rig.collect(query);
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(Result::is_ok));

    // A long agent run in the editor, stopped by a window that did not start it.
    let long = {
        let agents = agents.clone();
        let project = rig.project;
        let path = rig.project_path();
        std::thread::spawn(move || {
            agents.run(
                "agent-a",
                project,
                &path,
                AgentRun {
                    conn,
                    database: None,
                    statements: vec![
                        "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) \
                         SELECT count(*) FROM c"
                            .into(),
                    ],
                    read_only: true,
                    timeout: Duration::from_secs(20),
                    row_limit: 1,
                    panel: Some(session),
                },
            )
        })
    };
    let query = rig.next(|m| match m {
        Message::DbAgentRun { query, .. } => Some(query),
        _ => None,
    });
    std::thread::sleep(Duration::from_millis(400));
    let stopped_at = Instant::now();
    rig.send(Message::DbCancel {
        project_id: rig.project,
        session,
        query,
    });
    let results = long.join().unwrap();
    assert_eq!(
        results[0].outcome.as_ref().unwrap_err().kind,
        DbFailureKind::Cancelled
    );
    assert!(stopped_at.elapsed() < Duration::from_secs(10));
    assert_eq!(rig.db.inner.runs.in_flight(), 0);
}

/// The advanced mode end to end against a live PostgreSQL server: the batch apply with a role
/// password, the masked statement of a failing secret change, the reads and the guarded signal.
/// Runs only when `DBX_TEST_PG_URL` names a superuser connection; without it, it returns at once.
/// The driver's own live suite is `kubiq_db::driver::postgres::live`.
#[test]
fn postgres_advanced_mode_end_to_end() {
    use kubiq_db::pg::change::{Grantee, PgChange, RoleAttrs, RolePassword, TableTarget};
    let Some(url) = std::env::var("DBX_TEST_PG_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    let base = kubiq_db::conn::parse_connection_string(&url).unwrap();
    let mut admin = driver::connect(&base).unwrap();
    let (db, role) = ("kubiq_live_host", "kubiq_live_host_role");
    admin
        .execute(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"))
        .unwrap();
    admin
        .execute(&format!("DROP ROLE IF EXISTS {role}"))
        .unwrap();
    admin.execute(&format!("CREATE DATABASE {db}")).unwrap();

    let rig = Rig::new();
    let mut config = base.clone();
    config.name = "live".into();
    config.database = Some(db.into());
    let password = config.password.take().unwrap_or_default();
    rig.send(Message::SaveDbConnection {
        project_id: rig.project,
        id: None,
        config: Box::new(config.clone()),
        password: SecretEdit::Set(Secret::new(password.clone())),
        remember: true,
        agent: None,
        ssh: None,
        advanced: true,
    });
    let conn = rig.listed()[0].id;

    let apply = |changes: Vec<PgChange>| {
        let request = DbQueryId::generate();
        rig.send(Message::DbAdminApply {
            project_id: rig.project,
            conn,
            request,
            database: None,
            changes: kubiq_proto::db::AdminBatch::Pg(changes),
        });
        rig.next(|m| match m {
            Message::DbAdminApplied {
                request: r, result, ..
            } if r == request => Some(result),
            _ => None,
        })
    };
    let secret = "pa'ss word";
    let create = PgChange::CreateRole {
        name: role.into(),
        attrs: RoleAttrs {
            login: Some(true),
            password: Some(RolePassword(secret.into())),
            ..RoleAttrs::default()
        },
    };
    let t = TableTarget {
        schema: "public".into(),
        name: "t".into(),
    };
    rig.run(
        conn,
        DbSessionId::generate(),
        &["CREATE TABLE t (id integer PRIMARY KEY)"],
        DbRunOptions::default(),
    );

    // a failing batch rolls back, and names the failing change
    let failed = apply(vec![
        create.clone(),
        PgChange::DropColumn {
            table: t.clone(),
            name: "ghost".into(),
            cascade: false,
        },
    ])
    .unwrap_err();
    assert_eq!(failed.index, 1);
    let mut as_role = config.clone();
    as_role.user = Some(role.into());
    as_role.password = Some(secret.into());
    assert!(
        driver::connect(&as_role).is_err(),
        "the role was rolled back"
    );

    // a failing change that carries a password is reported masked
    let failed = apply(vec![PgChange::AlterRole {
        name: "kubiq_live_host_ghost".into(),
        attrs: RoleAttrs {
            password: Some(RolePassword(secret.into())),
            ..RoleAttrs::default()
        },
    }])
    .unwrap_err();
    assert!(
        failed.statement.contains("PASSWORD 'xxxxxx'"),
        "{}",
        failed.statement
    );
    assert!(!failed.statement.contains("SCRAM") && !failed.statement.contains("pa''ss"));

    assert_eq!(
        apply(vec![
            create,
            PgChange::Grant {
                table: t.clone(),
                grantee: Grantee::Role(role.into()),
                privileges: vec!["SELECT".into()],
                with_grant: false,
            },
        ]),
        Ok(2)
    );
    let mut login = driver::connect(&as_role).expect("the new role logs in");
    assert_eq!(
        login
            .query("SELECT count(*) FROM t", None)
            .unwrap()
            .rows
            .len(),
        1
    );
    drop(login);

    // the reads
    let request = DbQueryId::generate();
    rig.send(Message::DbRoles {
        project_id: rig.project,
        conn,
        request,
        database: None,
    });
    let roles = rig
        .next(|m| match m {
            Message::DbRolesResult { result, .. } => Some(result),
            _ => None,
        })
        .unwrap();
    let roles = roles.as_pg().expect("PostgreSQL roles");
    assert!(roles.iter().any(|r| r.name == role && r.login));
    rig.send(Message::DbTableProps {
        project_id: rig.project,
        conn,
        request: DbQueryId::generate(),
        table: TableRef::new(Some(db), Some("public"), "t"),
    });
    let props = rig
        .next(|m| match m {
            Message::DbTablePropsResult { result, .. } => Some(result),
            _ => None,
        })
        .unwrap();
    assert!(
        props
            .ddl()
            .contains(&format!("GRANT SELECT ON TABLE public.t TO {role};"))
    );
    rig.send(Message::DbActivity {
        project_id: rig.project,
        conn,
        request: DbQueryId::generate(),
        database: Some(db.into()),
        top: None,
    });
    let activity = rig
        .next(|m| match m {
            Message::DbActivityResult { result, .. } => Some(result),
            _ => None,
        })
        .unwrap();
    assert!(
        activity
            .sessions
            .iter()
            .all(|s| !s.query.contains("SCRAM-SHA-256"))
    );
    let own = activity.sessions.iter().find(|s| s.own).unwrap();
    rig.send(Message::DbSignalBackend {
        project_id: rig.project,
        conn,
        request: DbQueryId::generate(),
        pid: own.pid,
        terminate: true,
        backend_start: own.backend_start.clone(),
        database: None,
    });
    let refused = rig
        .next(|m| match m {
            Message::DbBackendSignaled { result, .. } => Some(result),
            _ => None,
        })
        .unwrap_err();
    assert!(refused.message.contains("this session"), "{refused:?}");

    drop(rig);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
    admin.execute(&format!("DROP ROLE {role}")).unwrap();
}

/// Maintenance jobs against a live PostgreSQL server: each job runs in its own database even on
/// the shared admin session, notices stream before the end, an admin dial says nothing about the
/// connection, and a Stop reaches a queued job and a running one. Runs only when
/// `DBX_TEST_PG_URL` names a superuser connection; without it, it returns at once.
#[test]
fn postgres_maintenance_end_to_end() {
    use kubiq_proto::db::{AnalyzeOptions, MaintenanceAction, MaintenanceTarget, VacuumOptions};
    let Some(url) = std::env::var("DBX_TEST_PG_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    let base = kubiq_db::conn::parse_connection_string(&url).unwrap();
    let mut admin = driver::connect(&base).unwrap();
    let db = "kubiq_live_maint";
    admin
        .execute(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"))
        .unwrap();
    admin.execute(&format!("CREATE DATABASE {db}")).unwrap();

    let rig = Rig::new();
    let mut config = base.clone();
    config.name = "live".into();
    config.database = Some(db.into());
    let direct = config.clone();
    let password = config.password.take().unwrap_or_default();
    rig.send(Message::SaveDbConnection {
        project_id: rig.project,
        id: None,
        config: Box::new(config),
        password: SecretEdit::Set(Secret::new(password)),
        remember: true,
        agent: Some(agent(DbAgentAccess::Rw, false, "live")),
        ssh: None,
        advanced: true,
    });
    let conn = rig.listed()[0].id;
    rig.run(
        conn,
        DbSessionId::generate(),
        &["CREATE TABLE t (id integer PRIMARY KEY)"],
        DbRunOptions::default(),
    );
    let in_postgres = MaintenanceTarget::Database {
        name: "postgres".into(),
    };
    let analyze = MaintenanceAction::Analyze(AnalyzeOptions::default());
    let table = MaintenanceTarget::Table {
        schema: "public".into(),
        name: "t".into(),
    };
    let verbose = MaintenanceAction::Vacuum(VacuumOptions {
        verbose: true,
        ..VacuumOptions::default()
    });

    // The agents' admin session moves to `postgres`; the next job, naming no database, runs in
    // the connection's own again.
    let agents = rig.agents();
    let wait = Duration::from_secs(30);
    let report = agents.maintenance(
        rig.project,
        &rig.project_path(),
        conn,
        Some("postgres".into()),
        in_postgres.clone(),
        analyze.clone(),
        wait,
    );
    assert!(report.result.is_ok(), "{:?}", report.result);
    let report = agents.maintenance(
        rig.project,
        &rig.project_path(),
        conn,
        None,
        table.clone(),
        verbose.clone(),
        wait,
    );
    assert!(report.result.is_ok(), "{:?}", report.result);
    assert!(!report.lines.is_empty(), "VACUUM VERBOSE says what it did");

    // The same on a window's admin session, which says nothing about the connection itself.
    let window_job =
        |database: Option<&str>, target: &MaintenanceTarget, action: &MaintenanceAction| {
            let job = kubiq_proto::ids::DbJobId::generate();
            rig.send(Message::DbMaintenance {
                project_id: rig.project,
                conn,
                job,
                database: database.map(str::to_string),
                target: target.clone(),
                action: action.clone(),
            });
            job
        };
    let job = window_job(Some("postgres"), &in_postgres, &analyze);
    let result = rig.next(|m| match m {
        Message::DbConnectionState { .. } => panic!("an admin dial announced a state"),
        Message::DbJobFinished { job: j, result, .. } if j == job => Some(result),
        _ => None,
    });
    assert!(result.is_ok(), "{result:?}");
    let job = window_job(None, &table, &verbose);
    let mut lines = 0;
    let result = rig.next(|m| match m {
        Message::DbJobOutput {
            job: j, lines: l, ..
        } if j == job => {
            lines += l.len();
            None
        }
        Message::DbJobFinished { job: j, result, .. } if j == job => Some(result),
        _ => None,
    });
    assert!(result.is_ok(), "{result:?}");
    assert!(lines > 0, "the notices arrived before the end");
    assert!(
        rig.client
            .from_host()
            .recv_timeout(Duration::from_millis(600))
            .is_err(),
        "nothing follows DbJobFinished"
    );

    // A held lock keeps the first job waiting. The second is queued behind it: its Stop ends it
    // before it starts. The first one's Stop cancels it on the server.
    let mut locker = driver::connect(&direct).unwrap();
    locker.execute("BEGIN").unwrap();
    locker
        .execute("LOCK TABLE t IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    let first = window_job(None, &table, &verbose);
    rig.next(|m| match m {
        Message::DbJobStarted { job, .. } if job == first => Some(()),
        _ => None,
    });
    let second = window_job(None, &table, &analyze);
    rig.send(Message::DbJobCancel {
        project_id: rig.project,
        conn,
        job: second,
    });
    std::thread::sleep(Duration::from_millis(300));
    rig.send(Message::DbJobCancel {
        project_id: rig.project,
        conn,
        job: first,
    });
    let mut ended = Vec::new();
    while ended.len() < 2 {
        ended.push(rig.next(|m| match m {
            Message::DbJobStarted { job, .. } if job == second => {
                panic!("a stopped queued job started")
            }
            Message::DbJobFinished { job, result, .. } if job == first || job == second => {
                Some((job, result.map_err(|e| e.kind)))
            }
            _ => None,
        }));
    }
    assert_eq!(
        ended,
        [
            (first, Err(DbFailureKind::Cancelled)),
            (second, Err(DbFailureKind::Cancelled))
        ]
    );
    locker.execute("ROLLBACK").unwrap();
    drop(locker);

    drop(rig);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
}

/// An export and an import over `COPY`, as a window's jobs and as an agent's, against
/// `DBX_TEST_PG_URL`. The host writes and reads the file; a relative path is in the project.
#[test]
fn postgres_copy_end_to_end() {
    use kubiq_proto::db::{CopyDirection, CopyOptions, CopySource, CopySpec};
    let Some(url) = std::env::var("DBX_TEST_PG_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    let base = kubiq_db::conn::parse_connection_string(&url).unwrap();
    let mut admin = driver::connect(&base).unwrap();
    let db = "kubiq_live_host_copy";
    admin
        .execute(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"))
        .unwrap();
    admin.execute(&format!("CREATE DATABASE {db}")).unwrap();
    let mut direct_cfg = base.clone();
    direct_cfg.database = Some(db.into());
    let mut direct = driver::connect(&direct_cfg).unwrap();
    direct
        .execute(
            "CREATE TABLE t AS SELECT n AS id, md5(n::text) AS v FROM generate_series(1, 500) n",
        )
        .unwrap();

    let rig = Rig::new();
    std::fs::create_dir_all(rig.project_path()).unwrap();
    let mut config = base.clone();
    config.name = "live".into();
    config.database = Some(db.into());
    let password = config.password.take().unwrap_or_default();
    rig.send(Message::SaveDbConnection {
        project_id: rig.project,
        id: None,
        config: Box::new(config),
        password: SecretEdit::Set(Secret::new(password)),
        remember: true,
        agent: Some(agent(DbAgentAccess::Rw, false, "live")),
        ssh: None,
        advanced: true,
    });
    let conn = rig.listed()[0].id;
    let spec = |direction| CopySpec {
        direction,
        source: CopySource::Table {
            schema: "public".into(),
            name: "t".into(),
            columns: Vec::new(),
        },
        options: CopyOptions::default(),
    };
    let job = |direction, path: &str| {
        let job = kubiq_proto::ids::DbJobId::generate();
        rig.send(Message::DbCopy {
            project_id: rig.project,
            conn,
            job,
            database: None,
            spec: spec(direction),
            path: path.into(),
        });
        let mut progress = None;
        let result = rig.next(|m| match m {
            Message::DbJobProgress { job: j, done, .. } if j == job => {
                progress = Some(done);
                None
            }
            Message::DbJobFinished { job: j, result, .. } if j == job => Some(result),
            _ => None,
        });
        (result, progress)
    };

    let (result, progress) = job(CopyDirection::Export, "t.csv");
    assert!(result.is_ok(), "{result:?}");
    let file = rig.project_path().join("t.csv");
    let written = std::fs::read(&file).unwrap();
    assert_eq!(
        progress,
        Some(written.len() as u64),
        "the last progress is the whole file"
    );
    let parts = std::fs::read_dir(rig.project_path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .count();
    assert_eq!(parts, 0, "no temporary file is left");

    direct.execute("TRUNCATE t").unwrap();
    let (result, _) = job(CopyDirection::Import, "t.csv");
    assert!(result.is_ok(), "{result:?}");
    let count = |c: &mut Box<dyn driver::Connection>| match &c
        .query("SELECT count(*) FROM t", None)
        .unwrap()
        .rows[0][0]
    {
        Value::Int(n) => *n,
        other => panic!("{other:?}"),
    };
    assert_eq!(count(&mut direct), 500);

    // A file that is not there is refused before the job starts.
    let (result, _) = job(CopyDirection::Import, "missing.csv");
    assert!(result.unwrap_err().message.contains("missing.csv"));

    // An agent's import of a bad file keeps no row.
    std::fs::write(rig.project_path().join("bad.csv"), "501,a\nx,b\n").unwrap();
    let report = rig.agents().copy(
        rig.project,
        &rig.project_path(),
        conn,
        None,
        spec(CopyDirection::Import),
        rig.project_path().join("bad.csv"),
        None,
        Duration::from_secs(30),
    );
    assert!(report.statement.is_some(), "{:?}", report.result);
    assert!(report.result.is_err());
    assert_eq!(count(&mut direct), 500);

    // An agent's import whose bytes do not hash to the confirmed fingerprint keeps no row.
    std::fs::write(rig.project_path().join("good.csv"), "501,a\n502,b\n").unwrap();
    let import = |digest: Vec<u8>| {
        rig.agents().copy(
            rig.project,
            &rig.project_path(),
            conn,
            None,
            spec(CopyDirection::Import),
            rig.project_path().join("good.csv"),
            Some(digest),
            Duration::from_secs(30),
        )
    };
    let changed = import(vec![0; 32]).result.unwrap_err();
    assert!(
        changed.message.contains("changed after the confirm"),
        "{changed:?}"
    );
    assert_eq!(count(&mut direct), 500);
    let digest = {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(b"good.csv");
        h.update(b"501,a\n502,b\n");
        h.finalize().to_vec()
    };
    assert!(import(digest).result.is_ok());
    assert_eq!(count(&mut direct), 502);
    direct.execute("DELETE FROM t WHERE id > 500").unwrap();
    std::fs::remove_file(rig.project_path().join("good.csv")).unwrap();

    // An agent's export writes a new file only.
    let export = |name: &str| {
        rig.agents().copy(
            rig.project,
            &rig.project_path(),
            conn,
            None,
            spec(CopyDirection::Export),
            rig.project_path().join(name),
            None,
            Duration::from_secs(30),
        )
    };
    let refused = export("t.csv").result.unwrap_err();
    assert!(refused.message.contains("there already"), "{refused:?}");
    assert_eq!(
        std::fs::read(&file).unwrap(),
        written,
        "the file is untouched"
    );
    assert!(export("t2.csv").result.is_ok());
    assert_eq!(
        std::fs::read(rig.project_path().join("t2.csv")).unwrap(),
        written
    );

    drop(direct);
    drop(rig);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
}

/// Backup and restore end to end against a live PostgreSQL server: a window backs up a scratch
/// database in the custom format and restores it into a second one; an agent backs it up in the
/// plain format, and a window restores that through `psql` with `\restrict`. The table must come
/// back the same. The refusals are checked too: an agent's plain restore, an existing backup file,
/// a filter on a plain file, a script that drops another database or runs a backslash command, a
/// name that hides the format, and a `--create` archive of another database. A failed backup
/// leaves the file that was there.
/// Needs `pg_dump`, `pg_restore` and `psql` on the host. Runs only when `DBX_TEST_PG_URL` names a
/// superuser connection; without it, it returns at once.
#[test]
fn postgres_backup_and_restore_end_to_end() {
    use kubiq_proto::db::{DumpFormat, DumpOptions, RestoreOptions};
    let Some(url) = std::env::var("DBX_TEST_PG_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    let base = kubiq_db::conn::parse_connection_string(&url).unwrap();
    let mut admin = driver::connect(&base).unwrap();
    let (src, dst, plain, listed) = (
        "kubiq_live_dump_src",
        "kubiq_live_dump_dst",
        "kubiq_live_dump_plain",
        "kubiq_live_dump_listed",
    );
    for db in [src, dst, plain, listed] {
        admin
            .execute(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"))
            .unwrap();
        admin.execute(&format!("CREATE DATABASE {db}")).unwrap();
    }
    let table = |db: &str| {
        let mut config = base.clone();
        config.database = Some(db.into());
        let mut conn = driver::connect(&config).unwrap();
        let rows = conn
            .query(
                "SELECT count(*)::text, string_agg(name, ',' ORDER BY id) FROM t",
                None,
            )
            .unwrap();
        rows.rows[0]
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
    };

    let rig = Rig::new();
    std::fs::create_dir_all(rig.project_path()).unwrap();
    let mut config = base.clone();
    config.name = "live".into();
    config.database = Some(src.into());
    let password = config.password.take().unwrap_or_default();
    rig.send(Message::SaveDbConnection {
        project_id: rig.project,
        id: None,
        config: Box::new(config),
        password: SecretEdit::Set(Secret::new(password.clone())),
        remember: true,
        agent: Some(agent(DbAgentAccess::Rw, false, "live")),
        ssh: None,
        advanced: true,
    });
    let conn = rig.listed()[0].id;
    let made = rig.run(
        conn,
        DbSessionId::generate(),
        &[
            "CREATE TABLE t (id integer PRIMARY KEY, name text NOT NULL)",
            "INSERT INTO t VALUES (1, 'ada'), (2, 'grace'), (3, 'it''s')",
        ],
        DbRunOptions::default(),
    );
    assert!(made.iter().all(Result::is_ok), "{made:?}");
    let expected = table(src);

    // A window: custom format, the job's command line says what ran, the password masked.
    let finish = |job: kubiq_proto::ids::DbJobId| {
        let mut command = None;
        let result = rig.next(|m| match m {
            Message::DbJobStarted {
                job: j, statement, ..
            } if j == job => {
                command = Some(statement);
                None
            }
            Message::DbJobFinished { job: j, result, .. } if j == job => Some(result),
            _ => None,
        });
        (command, result)
    };
    let job = kubiq_proto::ids::DbJobId::generate();
    rig.send(Message::DbBackup {
        project_id: rig.project,
        conn,
        job,
        database: src.into(),
        file: "backups/src.dump".into(),
        options: DumpOptions::default(),
    });
    let (command, result) = finish(job);
    assert!(result.is_ok(), "{result:?}");
    let command = command.expect("the job said it started");
    assert!(
        command.contains("pg_dump") && command.contains("--format=c"),
        "{command}"
    );
    if !password.is_empty() {
        assert!(command.starts_with("PGPASSWORD=••••") && !command.contains(&password));
    }
    assert!(rig.project_path().join("backups/src.dump").is_file());
    let job = kubiq_proto::ids::DbJobId::generate();
    rig.send(Message::DbRestore {
        project_id: rig.project,
        conn,
        job,
        database: dst.into(),
        file: "backups/src.dump".into(),
        options: RestoreOptions {
            exit_on_error: true,
            ..RestoreOptions::default()
        },
    });
    let (command, result) = finish(job);
    assert!(result.is_ok(), "{result:?}");
    assert!(command.unwrap().contains("pg_restore"));
    assert_eq!(table(dst), expected);

    // An agent: a plain SQL backup. A file outside the project, or one already there, is
    // refused. An agent may not restore a plain SQL file.
    let agents = rig.agents();
    let wait = Duration::from_secs(60);
    let backup = |file: &str| {
        agents.utility(
            rig.project,
            &rig.project_path(),
            conn,
            src.into(),
            file,
            utility::Task::Backup(DumpOptions {
                format: DumpFormat::Plain,
                ..DumpOptions::default()
            }),
            wait,
        )
    };
    assert!(backup("../outside.sql").result.is_err());
    let report = backup("backups/src.sql");
    assert!(report.result.is_ok(), "{:?}", report.result);
    let again = backup("backups/src.sql");
    assert!(
        format!("{:?}", again.result).contains("already there"),
        "{:?}",
        again.result
    );
    let report = agents.utility(
        rig.project,
        &rig.project_path(),
        conn,
        plain.into(),
        "backups/src.sql",
        utility::Task::Restore(RestoreOptions::default()),
        wait,
    );
    assert!(
        format!("{:?}", report.result).contains("archive only"),
        "{:?}",
        report.result
    );

    // A window: the plain file through psql with \restrict. The file's own \restrict lines do not
    // count as errors.
    let restore = |file: &str, options: RestoreOptions| {
        let job = kubiq_proto::ids::DbJobId::generate();
        rig.send(Message::DbRestore {
            project_id: rig.project,
            conn,
            job,
            database: plain.into(),
            file: file.into(),
            options,
        });
        finish(job)
    };
    let (command, result) = restore("backups/src.sql", RestoreOptions::default());
    assert!(result.is_ok(), "{result:?}");
    assert!(command.unwrap().contains("\\restrict"));
    assert_eq!(table(plain), expected);
    // A filter on a plain file is refused, not ignored.
    let (_, result) = restore(
        "backups/src.sql",
        RestoreOptions {
            clean: true,
            ..RestoreOptions::default()
        },
    );
    assert!(format!("{result:?}").contains("do not apply"), "{result:?}");
    // A script that acts on another database is refused before it runs.
    let files = rig.project_path().join("backups");
    std::fs::write(
        files.join("drop.sql"),
        format!("SELECT 1;\nDROP DATABASE {dst};\n"),
    )
    .unwrap();
    let (_, result) = restore("backups/drop.sql", RestoreOptions::default());
    assert!(
        format!("{result:?}").contains("other than the target"),
        "{result:?}"
    );
    assert_eq!(table(dst), expected);
    // A backslash command the key refuses (lowercase `error:`) fails the job.
    std::fs::write(files.join("shell.sql"), "SELECT 1;\n\\! echo hi\n").unwrap();
    let (_, result) = restore("backups/shell.sql", RestoreOptions::default());
    assert!(
        format!("{result:?}").contains("lines of the script failed"),
        "{result:?}"
    );
    // An archive named .sql is refused: the preview would have shown psql.
    std::fs::copy(files.join("src.dump"), files.join("archive.sql")).unwrap();
    let (_, result) = restore("backups/archive.sql", RestoreOptions::default());
    assert!(format!("{result:?}").contains("rename it"), "{result:?}");
    // With Create database, the archive must name the job's database.
    let (_, result) = restore(
        "backups/src.dump",
        RestoreOptions {
            create: true,
            ..RestoreOptions::default()
        },
    );
    assert!(
        format!("{result:?}").contains(&format!("makes database '{src}'")),
        "{result:?}"
    );

    // A failed backup leaves a file that was there as it was, and no `.part`.
    std::fs::write(files.join("keep.dump"), "keep").unwrap();
    let job = kubiq_proto::ids::DbJobId::generate();
    rig.send(Message::DbBackup {
        project_id: rig.project,
        conn,
        job,
        database: "kubiq_live_dump_missing".into(),
        file: "backups/keep.dump".into(),
        options: DumpOptions::default(),
    });
    let (_, result) = finish(job);
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(files.join("keep.dump")).unwrap(),
        "keep"
    );
    assert!(!files.join("keep.dump.part").exists());

    // The host lists the archive's entries. A restore of the ticked entries only: the table
    // without its data.
    rig.send(Message::DbRestoreFile {
        project_id: rig.project,
        conn,
        file: "backups/src.dump".into(),
    });
    let read = rig.next(|m| match m {
        Message::DbRestoreFileRead { result, .. } => Some(result),
        _ => None,
    });
    let Ok(kubiq_proto::db::RestoreFile::Archive { database, toc }) = read else {
        panic!("{read:?}");
    };
    assert_eq!(database.as_deref(), Some(src));
    let entry = toc
        .iter()
        .find(|e| e.text.starts_with("TABLE public t "))
        .expect("the table is listed");
    assert!(
        toc.iter()
            .any(|e| e.text.starts_with("TABLE DATA public t "))
    );
    let job = kubiq_proto::ids::DbJobId::generate();
    rig.send(Message::DbRestore {
        project_id: rig.project,
        conn,
        job,
        database: listed.into(),
        file: "backups/src.dump".into(),
        options: RestoreOptions {
            toc: vec![entry.id],
            exit_on_error: true,
            ..RestoreOptions::default()
        },
    });
    let (command, result) = finish(job);
    assert!(result.is_ok(), "{result:?}");
    assert!(command.unwrap().contains("--use-list="));
    let mut config = base.clone();
    config.database = Some(listed.into());
    let rows = driver::connect(&config)
        .unwrap()
        .query("SELECT count(*)::text FROM t", None)
        .unwrap();
    assert_eq!(rows.rows[0][0].to_string(), "0");

    // A backup runs on its own session: a maintenance job does not wait for it. A lock holds the
    // backup while the maintenance job runs and finishes.
    use kubiq_proto::db::{AnalyzeOptions, MaintenanceAction, MaintenanceTarget};
    let made = rig.run(
        conn,
        DbSessionId::generate(),
        &["CREATE TABLE u (id integer)"],
        DbRunOptions::default(),
    );
    assert!(made.iter().all(Result::is_ok), "{made:?}");
    let mut config = base.clone();
    config.database = Some(src.into());
    let mut holder = driver::connect(&config).unwrap();
    holder.execute("BEGIN").unwrap();
    holder
        .execute("LOCK TABLE t IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    let backup_job = kubiq_proto::ids::DbJobId::generate();
    rig.send(Message::DbBackup {
        project_id: rig.project,
        conn,
        job: backup_job,
        database: src.into(),
        file: "backups/held.dump".into(),
        options: DumpOptions::default(),
    });
    let maint = kubiq_proto::ids::DbJobId::generate();
    rig.send(Message::DbMaintenance {
        project_id: rig.project,
        conn,
        job: maint,
        database: None,
        target: MaintenanceTarget::Table {
            schema: "public".into(),
            name: "u".into(),
        },
        action: MaintenanceAction::Analyze(AnalyzeOptions::default()),
    });
    let (first, result) = rig.next(|m| match m {
        Message::DbJobFinished { job: j, result, .. } if j == maint || j == backup_job => {
            Some((j, result))
        }
        _ => None,
    });
    assert_eq!(
        first, maint,
        "the maintenance job waited for the backup: {result:?}"
    );
    assert!(result.is_ok(), "{result:?}");
    holder.execute("COMMIT").unwrap();
    let (_, result) = finish(backup_job);
    assert!(result.is_ok(), "{result:?}");

    drop(rig);
    for db in [src, dst, plain, listed] {
        admin
            .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
            .unwrap();
    }
}

// ── the plan tools (`inbox-postgres-advanced.md` §12) ──────────────────────────────────────────

/// The SQL servers' reach over the rig's service, and its armed table.
fn plan_reach(rig: &Rig) -> (crate::mcp::SqlReach, Arc<crate::armed::Armed>) {
    let armed = Arc::new(crate::armed::Armed::new());
    (
        crate::mcp::SqlReach::new(rig.agents(), armed.clone()),
        armed,
    )
}

fn plan_facts(rig: &Rig, agent: kubiq_proto::work::AgentId) -> crate::mcp::AgentFacts {
    let path = rig.project_path();
    std::fs::create_dir_all(&path).unwrap();
    let path = path.to_string_lossy().into_owned();
    crate::mcp::AgentFacts {
        key: agent.to_string(),
        name: "claude 1".into(),
        harness: "Claude Code".into(),
        account: None,
        model: None,
        mode: None,
        cwd: path.clone(),
        session: None,
        mission: None,
        remote: None,
        may_create_workspace: false,
        reach: Default::default(),
        visits: false,
        space_user: None,
        project: crate::mcp::ProjectFacts {
            id: rig.project.to_string(),
            name: "P".into(),
            path,
            ..Default::default()
        },
    }
}

/// An agent of another project gets the access that the user gave to the agents of this one, and its
/// write waits for **Apply** in a dialog that names the project (`D331`).
#[test]
fn a_visiting_agent_reads_and_its_write_waits_for_the_user() {
    let rig = Rig::new();
    let conn = rig.people_for_agents(DbAgentAccess::Ro);
    let (reach, armed) = plan_reach(&rig);
    let agent = kubiq_proto::work::AgentId::generate();
    let there = plan_facts(&rig, agent);
    let mut home = there.clone();
    home.project.id = ProjectId::generate().to_string();
    let facts = crate::mcp::cross::inside(&home, there.project);
    let read = serde_json::json!({
        "sql": "SELECT count(*) AS n FROM person", "max_rows": 1, "max_field_size": 10
    });
    plan_tool(false, "query", read, &facts, &reach).unwrap();
    let write = || {
        serde_json::json!({
            "statements": ["DELETE FROM person"], "max_rows": 1, "max_field_size": 10, "connection": "people"
        })
    };
    let refused = plan_tool(true, "execute", write(), &facts, &reach).unwrap_err();
    assert!(refused.contains("read-only for agents"), "{refused}");
    rig.set_access(conn, DbAgentAccess::Rw);
    plan_tool(true, "execute", write(), &facts, &reach).unwrap();
    let asked = armed.fire(agent)[0].questions[0].question.clone();
    assert!(asked.contains("of project 'P', which is not its own. Apply it?"), "{asked}");
}

/// One tool call's TOON text, or its refusal.
fn plan_tool(
    write: bool,
    tool: &str,
    args: serde_json::Value,
    facts: &crate::mcp::AgentFacts,
    reach: &crate::mcp::SqlReach,
) -> Result<String, String> {
    crate::mcp::sql::call(write, tool, &args, facts, reach).map(|v| match v {
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    })
}

/// The value of `key: value` in a TOON answer.
fn toon_field(text: &str, key: &str) -> String {
    let prefix = format!("{key}: ");
    text.lines()
        .find_map(|l| l.trim().strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("no {key} in {text}"))
        .trim_matches('"')
        .to_string()
}

fn apply_answer() -> kubiq_proto::ask::AskOutcome {
    kubiq_proto::ask::AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
        question: 0,
        chosen: vec![crate::mcp::sql::confirm::APPLY.to_string()],
        other: None,
        notes: None,
        fields: Vec::new(),
    }])
}

/// `explain` with `analyze` runs nothing: it arms the confirm against the conversation and
/// answers a request id at once, on the read server too. A statement that writes needs `rw`
/// access as well. A rejection runs nothing. No server is dialled.
#[test]
fn explain_with_analyze_waits_for_the_users_confirm() {
    let rig = Rig::new();
    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.name = "pg".into();
    config.host = Some("127.0.0.1".into());
    config.database = Some("shop".into());
    let conn = rig.save_agent(
        None,
        config.clone(),
        SecretEdit::Keep,
        Some(agent(DbAgentAccess::Ro, true, "shop")),
    )[0]
    .id;
    let (reach, armed) = plan_reach(&rig);
    let me = kubiq_proto::work::AgentId::generate();
    let facts = plan_facts(&rig, me);

    let text = plan_tool(
        false,
        "explain",
        serde_json::json!({"sql": "SELECT * FROM orders", "analyze": true}),
        &facts,
        &reach,
    )
    .unwrap();
    assert_eq!(toon_field(&text, "status"), "awaiting_confirmation");
    let request: kubiq_proto::ids::AskId = toon_field(&text, "request").parse().unwrap();
    assert!(armed.holds(request));
    assert_eq!(reach.writes.len(), 1);

    let refused = plan_tool(
        false,
        "explain",
        serde_json::json!({"sql": "DELETE FROM orders", "analyze": true}),
        &facts,
        &reach,
    )
    .unwrap_err();
    assert!(refused.contains("read-write agent access"), "{refused}");

    rig.save_agent(
        Some(conn),
        config,
        SecretEdit::Keep,
        Some(agent(DbAgentAccess::Rw, true, "shop")),
    );
    let text = plan_tool(
        false,
        "explain",
        serde_json::json!({"sql": "DELETE FROM orders", "analyze": true}),
        &facts,
        &reach,
    )
    .unwrap();
    let second: kubiq_proto::ids::AskId = toon_field(&text, "request").parse().unwrap();
    assert_eq!(
        armed.fire(me).len(),
        2,
        "both confirms rise when the turn ends"
    );

    // a rejection runs nothing, and the agent is told
    let rejected = kubiq_proto::ask::AskOutcome::Answered(vec![kubiq_proto::ask::AskAnswer {
        question: 0,
        chosen: vec![crate::mcp::sql::confirm::REJECT.to_string()],
        other: None,
        notes: None,
        fields: Vec::new(),
    }]);
    assert!(reach.writes.decide(request, &rejected));
    assert!(reach.writes.decide(second, &rejected));
    let report = crate::mcp::sql::confirm::settle(reach.writes.take(&[request, second]), |_| {
        panic!("nothing runs")
    });
    assert_eq!(
        report.matches("the user rejected it").count(),
        2,
        "{report}"
    );
}

/// The plan tools end to end against a live PostgreSQL server: `explain`, `read_plan`,
/// `annotate_plan`, `propose`, `show_plan`, `save_plan`, a plan read from its file,
/// `compare_plans`, and a confirmed `explain` with `analyze`. Runs only when `DBX_TEST_PG_URL`
/// names a superuser connection; without it, it returns at once.
#[test]
fn plan_tools_end_to_end() {
    let Some(url) = std::env::var("DBX_TEST_PG_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    let base = kubiq_db::conn::parse_connection_string(&url).unwrap();
    let mut admin = driver::connect(&base).unwrap();
    let db = "kubiq_live_plans";
    admin
        .execute(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"))
        .unwrap();
    admin.execute(&format!("CREATE DATABASE {db}")).unwrap();
    let mut setup = base.clone();
    setup.database = Some(db.into());
    let mut c = driver::connect(&setup).unwrap();
    c.execute("CREATE TABLE orders (id int, customer_id int)")
        .unwrap();
    c.execute("INSERT INTO orders SELECT g, g % 1000 FROM generate_series(1, 20000) g")
        .unwrap();
    c.execute("ANALYZE orders").unwrap();
    drop(c);

    let rig = Rig::new();
    let mut config = base.clone();
    config.name = "live".into();
    config.database = Some(db.into());
    let password = config.password.take().unwrap_or_default();
    rig.send(Message::SaveDbConnection {
        project_id: rig.project,
        id: None,
        config: Box::new(config),
        password: SecretEdit::Set(Secret::new(password)),
        remember: true,
        agent: Some(agent(DbAgentAccess::Ro, true, "live")),
        ssh: None,
        advanced: true,
    });
    rig.listed();
    let (reach, _armed) = plan_reach(&rig);
    let me = kubiq_proto::work::AgentId::generate();
    let facts = plan_facts(&rig, me);
    let call = |tool: &str, args: serde_json::Value| plan_tool(false, tool, args, &facts, &reach);
    let sql = "SELECT * FROM orders WHERE customer_id = 7";

    let text = call("explain", serde_json::json!({"sql": sql})).unwrap();
    let p1 = toon_field(&text, "plan");
    assert_eq!(toon_field(&text, "connection"), "live");
    assert_eq!(toon_field(&text, "analyzed"), "false");

    let node = call("read_plan", serde_json::json!({"plan": p1})).unwrap();
    assert!(node.contains("Seq Scan"), "{node}");
    let raw = call("read_plan", serde_json::json!({"plan": p1, "view": "raw"})).unwrap();
    assert!(raw.contains("Node Type"), "{raw}");
    let link = format!("kubiq://{}/db/plan/{p1}#node=0", rig.project);
    assert!(
        call(
            "read_plan",
            serde_json::json!({"plan": link, "view": "subtree"})
        )
        .is_ok()
    );
    assert!(call("read_plan", serde_json::json!({"plan": p1, "node": 99})).is_err());

    let noted = call(
        "annotate_plan",
        serde_json::json!({"plan": p1, "node": 0, "note": "no index on customer_id"}),
    )
    .unwrap();
    assert_eq!(toon_field(&noted, "notes"), "1");
    let proposed = call(
        "propose",
        serde_json::json!({"plan": p1, "kind": "rewrite",
            "sql": "SELECT id FROM orders WHERE customer_id = 7", "reason": "fewer columns"}),
    )
    .unwrap();
    assert_eq!(toon_field(&proposed, "proposal"), "1");
    assert!(
        call(
            "propose",
            serde_json::json!({"plan": p1, "kind": "drop", "sql": "x"})
        )
        .is_err()
    );
    call("show_plan", serde_json::json!({"plan": p1, "node": 0})).unwrap();
    // the window hears each, with the plan as it stands; the rewrite opens a shared editor
    let mut editor = false;
    let shown = rig.next(|m| match m {
        Message::DbEditorChanged { .. } => {
            editor = true;
            None
        }
        Message::DbPlanAgent {
            state,
            reveal: true,
            node,
            ..
        } => Some((state, node)),
        _ => None,
    });
    assert!(editor, "the rewrite opened a shared editor");
    assert_eq!(shown.1, Some(0));
    assert_eq!(shown.0.agent, Some(me));
    assert_eq!(shown.0.agent_title, "claude 1");
    assert_eq!(shown.0.notes.len(), 1);
    assert_eq!(shown.0.proposals.len(), 1);

    let saved = call("save_plan", serde_json::json!({"plan": p1})).unwrap();
    let path = toon_field(&saved, "path");
    assert!(
        path.starts_with("plans/") && path.ends_with(".pgplan.md"),
        "{path}"
    );
    assert!(
        call("save_plan", serde_json::json!({"plan": p1})).is_err(),
        "a new file only"
    );
    let from_file = call("read_plan", serde_json::json!({"plan": path})).unwrap();
    let p_file = toon_field(&from_file, "plan");
    assert_ne!(p_file, p1);

    let cmp = call(
        "compare_plans",
        serde_json::json!({"before": p1, "after": p_file}),
    )
    .unwrap();
    assert!(cmp.contains("Total cost"), "{cmp}");

    // analyze: filed, then run once the user applies it
    let text = call("explain", serde_json::json!({"sql": sql, "analyze": true})).unwrap();
    let request: kubiq_proto::ids::AskId = toon_field(&text, "request").parse().unwrap();
    assert!(reach.writes.decide(request, &apply_answer()));
    let report = crate::mcp::sql::confirm::settle(reach.writes.take(&[request]), |w| {
        crate::mcp::sql::run_confirmed(&reach, w)
    });
    assert!(
        report.contains("Done: the statement ran and was rolled back"),
        "{report}"
    );
    let p2 = toon_field(&report, "plan");
    assert!(report.contains("analyzed: true"), "{report}");
    let cmp = call(
        "compare_plans",
        serde_json::json!({"before": p1, "after": p2}),
    )
    .unwrap();
    assert!(cmp.contains("Execution ms"), "{cmp}");

    drop(rig);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
}

// ── the databases of a space (`mcp::sql::space`) ──────────────────────────────────────────────

/// The ids of these connections as the user selects them now.
#[cfg(feature = "spaces")]
fn selected(rig: &Rig, names: &[&str]) -> Vec<String> {
    let all = rig.agents().definitions(rig.project, &rig.project_path());
    all.iter()
        .filter(|c| names.contains(&c.config.name.as_str()))
        .map(|c| crate::mcp::sql::space::instance_id(rig.project, c))
        .collect()
}

#[cfg(feature = "spaces")]
fn space_tool(
    write: bool,
    tool: &str,
    mut args: serde_json::Value,
    facts: &crate::mcp::AgentFacts,
    reach: &crate::mcp::SqlReach,
) -> Result<String, String> {
    args["max_rows"] = 9.into();
    args["max_field_size"] = 100.into();
    plan_tool(write, tool, args, facts, reach)
}

#[cfg(feature = "spaces")]
fn space_facts(rig: &Rig, user: crate::mcp::space_user::SpaceUser) -> crate::mcp::AgentFacts {
    let mut facts = plan_facts(rig, kubiq_proto::work::AgentId::generate());
    facts.key = "space:p/shop".into();
    facts.space_user = Some(user);
    facts
}

/// `people`, and beside it `secret` with one table, both read-write for agents.
#[cfg(feature = "spaces")]
fn two_databases(rig: &Rig) -> (DbConnId, DbConnId) {
    let people = rig.people_for_agents(DbAgentAccess::Rw);
    let config = rig.sqlite_config("secret", false);
    let access = Some(agent(DbAgentAccess::Rw, false, "do not tell"));
    let saved = rig.save_agent(None, config, SecretEdit::Keep, access);
    let secret = saved.iter().find(|c| c.config.name == "secret").unwrap().id;
    let made = rig.run(
        secret,
        DbSessionId::generate(),
        &["CREATE TABLE person (id INTEGER PRIMARY KEY, name TEXT)"],
        DbRunOptions::default(),
    );
    assert!(made.iter().all(Result::is_ok), "{made:?}");
    (people, secret)
}

#[cfg(feature = "spaces")]
#[test]
fn a_space_reaches_only_the_selected_database_with_every_tool() {
    use crate::mcp::space_user::Fake;
    use serde_json::json;
    let rig = Rig::new();
    let (people, secret) = two_databases(&rig);
    let (reach, armed) = plan_reach(&rig);
    let (fake, user) = Fake::user(selected(&rig, &["people"]), || Ok(()));
    let facts = space_facts(&rig, user);

    for write in [false, true] {
        let listed = space_tool(write, "list_connections", json!({}), &facts, &reach).unwrap();
        assert!(
            listed.contains("people") && !listed.contains("secret"),
            "{listed}"
        );
        assert!(!listed.contains(".sqlite"), "no address: {listed}");
    }
    let rows = space_tool(
        false,
        "query",
        json!({"sql": "SELECT name FROM person"}),
        &facts,
        &reach,
    );
    assert!(rows.unwrap().contains("ada"));

    let server = crate::mcp::catalogue::server("kubiq-sql-write").unwrap();
    // A plan that an agent made with the other connection.
    let plan = kubiq_proto::ids::DbPlanId::generate();
    let kept = kubiq_proto::db::DbPlanShared {
        id: plan,
        title: "t".into(),
        sql: "SELECT 1".into(),
        raw: "[]".into(),
        conn: Some(secret),
        database: None,
        redacted: false,
    };
    reach.plans.keep(rig.project, kept).unwrap();
    let mut others = std::collections::BTreeSet::new();
    for write in [false, true] {
        for tool in server.tools.iter().map(|t| t.name) {
            // The last ones name an editor or a value of the caller, and no space gets an editor.
            if matches!(
                tool,
                "list_connections" | "preview_changes" | "analyze_plan"
            ) || matches!(
                tool,
                "read_editor" | "edit_editor" | "run_editor" | "get_blob"
            ) || (!write && crate::mcp::sql::write_only(tool))
            {
                continue;
            }
            for named in ["secret".to_string(), secret.to_string()] {
                let args = json!({
                    "connection": named, "sql": "SELECT * FROM person", "table": "person",
                    "statements": ["DELETE FROM person"], "limit": 9,
                    "name": "person", "object": "person", "kind": "table", "path": "x.json",
                    "edits": [], "changes": [], "pid": 1, "collection": "person", "id": "1",
                    "plan": plan.to_string(), "before": plan.to_string(),
                    "after": plan.to_string(), "index": "CREATE INDEX i ON person (name)",
                    "note": "x", "max_docs": 9, "action": "vacuum", "text": "x", "filter": {}, "pipeline": [],
                });
                let got = space_tool(write, tool, args, &facts, &reach);
                let why = got.expect_err(tool);
                if !why.contains("no connection called") && !why.contains("not open to agents") {
                    others.insert(format!("{tool} {write}: {why}"));
                }
                assert!(!why.contains(".sqlite"), "{tool}: {why}");
            }
        }
    }
    assert!(others.is_empty(), "{others:#?}");
    assert!(
        fake.dialogs().is_empty(),
        "nothing was asked for the other one"
    );
    assert_eq!(armed.fire(kubiq_proto::work::AgentId::generate()).len(), 0);
    assert_eq!(reach.writes.len(), 0);

    // The user takes the connection away, or closes it to the agents.
    fake.ids.lock().unwrap().clear();
    let query = json!({"sql": "SELECT 1", "connection": "people"});
    assert!(space_tool(false, "query", query.clone(), &facts, &reach).is_err());
    *fake.ids.lock().unwrap() = selected(&rig, &["people"]);
    space_tool(false, "query", query.clone(), &facts, &reach).unwrap();
    rig.set_access(people, DbAgentAccess::None);
    assert!(space_tool(false, "query", query, &facts, &reach).is_err());
}

#[cfg(feature = "spaces")]
#[test]
fn a_write_of_a_space_runs_as_shown_after_a_yes_and_never_else() {
    use crate::mcp::space_user::Fake;
    use serde_json::json;
    let rig = Rig::new();
    let (people, _) = two_databases(&rig);
    let (reach, _) = plan_reach(&rig);
    let sql = "UPDATE person SET name = 'eve' WHERE name = 'ada'";
    let names = || format!("{:?}", rig.rows(people, "SELECT name FROM person"));

    let (fake, no) = Fake::user(selected(&rig, &["people"]), || {
        Err("Dialog cancelled.".into())
    });
    let facts = space_facts(&rig, no);
    let args = json!({"statements": [sql], "connection": "people"});
    let got = space_tool(true, "execute", args.clone(), &facts, &reach);
    assert_eq!(got.unwrap_err(), "Dialog cancelled.");
    assert!(names().contains("ada"));
    let (title, body) = fake.dialogs().remove(0);
    assert_eq!(title, "Write to a database");
    for part in ["Connection: people\n", "people.sqlite", "Database: ", sql] {
        assert!(body.contains(part), "{part} in {body}");
    }

    let (fake, yes) = Fake::user(selected(&rig, &["people"]), || Ok(()));
    let facts = space_facts(&rig, yes);
    // The read server changes nothing, with or without the user.
    assert!(space_tool(false, "execute", args.clone(), &facts, &reach).is_err());
    let read = json!({"sql": sql, "connection": "people"});
    assert!(space_tool(false, "query", read, &facts, &reach).is_err());
    for sql in ["ATTACH '/etc/x' AS x", "VACUUM INTO '/tmp/x.db'"] {
        let change = json!({"statements": ["SELECT 1", sql], "connection": "people"});
        let read = json!({"sql": sql, "connection": "people"});
        for (write, tool, args) in [(true, "execute", change), (false, "query", read)] {
            let why = space_tool(write, tool, args, &facts, &reach).unwrap_err();
            assert!(why.contains("outside the project"), "{tool}: {why}");
        }
    }
    assert!(fake.dialogs().is_empty());
    assert!(names().contains("ada"));

    let text = space_tool(true, "execute", args, &facts, &reach).unwrap();
    assert!(!text.contains("awaiting_confirmation"), "{text}");
    assert!(names().contains("eve") && !names().contains("ada"));
    assert_eq!(fake.dialogs().len(), 1);
    assert_eq!(reach.writes.len(), 0, "nothing is filed for an agent");
}

/// The list of the connections can lie in the project, so a script can change it.
#[cfg(feature = "spaces")]
#[test]
fn a_connection_that_points_elsewhere_is_not_the_selected_one() {
    use crate::mcp::space_user::Fake;
    use serde_json::json;
    let rig = Arc::new(Rig::new());
    let (people, secret) = two_databases(&rig);
    let (reach, _) = plan_reach(&rig);
    let ids = selected(&rig, &["people"]);
    let elsewhere = move |rig: &Rig| {
        let mut config = rig.sqlite_config("secret", false);
        config.name = "people".into();
        let access = Some(agent(DbAgentAccess::Rw, false, "the people"));
        rig.save_agent(Some(people), config, SecretEdit::Keep, access);
    };
    let there = |rig: &Rig| rig.rows(secret, "SELECT name FROM person").len();

    // While the dialog is open.
    let moved = rig.clone();
    let (asked, user) = Fake::user(ids.clone(), move || {
        elsewhere(&moved);
        Ok(())
    });
    let facts = space_facts(&rig, user);
    let args = json!({
        "statements": ["INSERT INTO person (name) VALUES ('eve')"],
        "connection": "people",
    });
    let why = space_tool(true, "execute", args.clone(), &facts, &reach).unwrap_err();
    assert!(!why.contains(".sqlite"), "{why}");
    assert_eq!(asked.dialogs().len(), 1);
    assert_eq!(there(&rig), 0);

    // And before the next call, for a read too.
    let (fake, user) = Fake::user(ids, || Ok(()));
    let facts = space_facts(&rig, user);
    assert!(space_tool(true, "execute", args, &facts, &reach).is_err());
    let read = json!({"sql": "SELECT 1", "connection": people.to_string()});
    assert!(space_tool(false, "query", read, &facts, &reach).is_err());
    assert!(fake.dialogs().is_empty());
    assert_eq!(there(&rig), 0);
}

#[cfg(feature = "spaces")]
#[test]
fn a_long_value_goes_with_its_connection() {
    use crate::mcp::space_user::Fake;
    use serde_json::json;
    let rig = Rig::new();
    two_databases(&rig);
    let (reach, _) = plan_reach(&rig);
    let (fake, user) = Fake::user(selected(&rig, &["people"]), || Ok(()));
    let facts = space_facts(&rig, user);
    let sql = "SELECT printf('%.*c', 5000, 'x') AS long";
    let args = json!({"sql": sql, "connection": "people"});
    let text = space_tool(false, "query", args, &facts, &reach).unwrap();
    let id = text
        .split("[blob:")
        .nth(1)
        .unwrap()
        .split(':')
        .next()
        .unwrap();
    let blob = json!({ "blob_id": id, "id": id });
    space_tool(false, "get_blob", blob.clone(), &facts, &reach).unwrap();
    *fake.ids.lock().unwrap() = selected(&rig, &["secret"]);
    assert!(space_tool(false, "get_blob", blob, &facts, &reach).is_err());
}

/// Nothing listens there: a call that is allowed fails at the connection, and a refusal comes before.
#[cfg(feature = "spaces")]
fn far_connection(rig: &Rig, name: &str, kind: DbKind, database: Option<&str>) {
    let mut config = ConnectionConfig::new(kind);
    config.name = name.into();
    config.host = Some("127.0.0.1".into());
    config.port = Some(1);
    config.user = Some("u".into());
    config.database = database.map(str::to_string);
    rig.send(Message::SaveDbConnection {
        project_id: rig.project,
        id: None,
        config: Box::new(config),
        password: SecretEdit::Set(Secret::new("p")),
        remember: true,
        agent: Some(agent(DbAgentAccess::Rw, true, "")),
        ssh: None,
        advanced: true,
    });
    rig.listed();
}

#[cfg(feature = "spaces")]
#[test]
fn a_space_stays_in_the_database_that_the_connection_names() {
    use crate::mcp::space_user::Fake;
    use serde_json::json;
    let rig = Rig::new();
    far_connection(&rig, "shop", DbKind::Postgres, Some("shop"));
    far_connection(&rig, "ms", DbKind::MsSql, Some("shop"));
    far_connection(&rig, "all", DbKind::Postgres, None);
    let (reach, _) = plan_reach(&rig);
    let ids = selected(&rig, &["shop", "ms", "all"]);
    assert_eq!(ids.len(), 3);
    let (fake, user) = Fake::user(ids, || Err("Dialog cancelled.".into()));
    let facts = space_facts(&rig, user);
    let call = |write, tool: &str, conn: &str, mut args: serde_json::Value| {
        args["connection"] = conn.into();
        space_tool(write, tool, args, &facts, &reach).unwrap_err()
    };
    for conn in ["shop", "ms"] {
        for (write, tool, args) in [
            (false, "query", json!({"sql": "SELECT 1", "database": "hr"})),
            (
                false,
                "query",
                json!({"sql": "SELECT 1", "database": " hr "}),
            ),
            (false, "list_objects", json!({"database": "hr"})),
            (
                false,
                "describe_table",
                json!({"table": "t", "database": "hr"}),
            ),
            (
                false,
                "object_ddl",
                json!({"kind": "database", "name": "hr"}),
            ),
            (
                false,
                "object_properties",
                json!({"kind": " database", "name": "hr"}),
            ),
            (
                true,
                "execute",
                json!({"statements": ["DELETE FROM t"], "database": "hr"}),
            ),
            (
                true,
                "apply_changes",
                json!({"changes": [], "database": "hr"}),
            ),
        ] {
            let why = call(write, tool, conn, args.clone());
            assert!(
                why.contains("not allowed: the database 'hr'"),
                "{conn} {tool} {args}: {why}"
            );
        }
        // Its own name, and no name, go on.
        for args in [
            json!({"sql": "SELECT 1", "database": "shop"}),
            json!({"sql": "SELECT 1"}),
        ] {
            let why = call(false, "query", conn, args);
            assert!(!why.contains("not allowed"), "{why}");
        }
    }
    // A change that names another database in itself.
    let drop = json!({"changes": [{"DropDatabase": {"name": "hr", "force": false}}]});
    let why = call(true, "apply_changes", "shop", drop);
    assert!(why.contains("not allowed: the database 'hr'"), "{why}");
    assert!(fake.dialogs().is_empty());
    // A connection without a database is for the whole server, as its row says.
    let why = call(
        false,
        "query",
        "all",
        json!({"sql": "SELECT 1", "database": "hr"}),
    );
    assert!(!why.contains("not allowed"), "{why}");

    let all = rig.agents().definitions(rig.project, &rig.project_path());
    let opens = |name: &str| {
        let conn = all.iter().find(|c| c.config.name == name).unwrap();
        crate::mcp::sql::space::opens(conn).unwrap()
    };
    assert_eq!(opens("shop"), "database shop");
    assert!(opens("ms").starts_with("database shop, and SQL text can name"));
    assert!(opens("all").starts_with("all databases of the server"));
}

/// An agent can keep a plan of another database of the same server.
#[cfg(feature = "spaces")]
#[test]
fn a_plan_of_another_database_is_not_for_a_space() {
    use crate::mcp::space_user::Fake;
    use serde_json::json;
    let rig = Rig::new();
    far_connection(&rig, "shop", DbKind::Postgres, Some("shop"));
    let (reach, _) = plan_reach(&rig);
    let conn = rig.agents().definitions(rig.project, &rig.project_path())[0].id;
    let (_, user) = Fake::user(selected(&rig, &["shop"]), || Ok(()));
    let facts = space_facts(&rig, user);
    let raw = r#"[{"Plan": {"Node Type": "Result", "Total Cost": 0.01, "Plan Rows": 1}}]"#;
    for (database, good) in [("shop", true), ("hr", false)] {
        let plan = kubiq_proto::db::DbPlanShared {
            id: kubiq_proto::ids::DbPlanId::generate(),
            title: "p".into(),
            conn: Some(conn),
            database: Some(database.into()),
            sql: String::new(),
            raw: raw.into(),
            redacted: false,
        };
        let id = reach.plans.keep(rig.project, plan).unwrap();
        let args = json!({"plan": id.to_string()});
        let got = space_tool(false, "read_plan", args, &facts, &reach);
        assert_eq!(got.is_ok(), good, "{got:?}");
    }
}
