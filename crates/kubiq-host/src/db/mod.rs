//! A project's databases, host side: the saved connection list, the sealed passwords, and the
//! sessions that run SQL against them.
//!
//! [`Db`] is a concrete service, [`crate::kb::Kb`]'s shape: the coordinator owns one and hands it
//! each message of the family with the addresses to answer to. **It never blocks the coordinator.**
//! A tab's work goes to that tab's own session thread ([`session`]); the connection list, which
//! reads files and the keychain, goes to one ordered admin thread; a Test and a file creation get
//! one-off threads. Replies leave through a [`Mailbox`] addressed to the asking window.
//!
//! - `store` — `db.toml` and the local `db-agents.toml`, no secrets
//! - `secrets` — the sealed passwords
//! - `session` — one worker thread per table or SQL tab, and one meta session per
//!   `(window, connection)` for the tree; the cancel registry
//! - `tunnel` — the SSH local forward a connection naming an SSH profile is dialled through
//! - `jobs` — each message turned into a job, and the three read-only layers
//! - `docs` — a document connection's jobs (MongoDB, Cosmos DB) and its read-only gate
//! - `maintenance` — a `VACUUM`, `ANALYZE`, `REINDEX` or `CLUSTER` job on the connection's admin
//!   session (`Key::Admin`), its notices streamed as `DbJobOutput`
//! - `copy` — an import or an export over `COPY`, the host streaming the file, on the same admin
//!   session, its progress streamed as `DbJobProgress`
//! - `utility` — a backup or a restore through `pg_dump`, `pg_restore` or `psql`, on a session of
//!   its own (`Key::Utility`), the tool's output streamed as `DbJobOutput`
//! - `agent` — [`AgentDb`], the blocking handle the SQL MCP servers reach the family through
//! - `reach` — [`DbReach`], the read-only handle an edition's extension handler dials a saved
//!   connection through, its sealed password and its tunnel included
//! - `kept` — the structure the tree last listed, for a connection that is not up
//! - `editors` — the shared query editors, in memory
//! - `queries` — the query store and its connection cache, in the project's data directory
//!
//! See `_docs/features/workbench-db.md`.

pub mod agent;
pub mod copy;
pub mod docs;
pub mod editors;
pub mod jobs;
pub mod kept;
pub mod maintenance;
pub mod queries;
pub mod reach;
pub mod secrets;
pub mod session;
pub mod store;
pub mod tunnel;
pub mod utility;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use chrono::{DateTime, Utc};
use kubiq_db::conn::ConnectionConfig;
use kubiq_db::driver;
use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::db::{
    DbAgentSettings, DbConnState, DbConnection, DbFailure, DbFailureKind, DbListing, DbNode,
    SecretEdit,
};
use kubiq_proto::ids::{DbConnId, DbProbeId, DbSessionId, ProjectId, SshProfileId};
use kubiq_proto::messages::Message;

use crate::connectors::store::Store;
use crate::store::project_dir::ProjectDirs;
pub use agent::{AgentConn, AgentDb, AgentRun, StmtResult};
pub use editors::{EditMode, EditedBy, EditorReport};
use editors::{Editors, UserEdit};
use jobs::Job;
pub use kubiq_db::driver::Connection;
pub use reach::{DbReach, Opened, ReachConn};
use secrets::{KeySource, Secrets};
pub use session::TokenLookup;
pub use session::Workspace;
use session::{Origin, Runs, Session};
use store::StoredConnection;
pub use tunnel::SshLookup;

/// Where to answer, and what the project's folder is: everything the coordinator knows that a
/// message of the family needs.
pub struct Ctx {
    pub client: ClientId,
    /// The window that asked.
    pub asker: Mailbox,
    /// Every window.
    pub everyone: Mailbox,
    /// The project's folder, or empty when the catalogue does not know it.
    pub project_path: PathBuf,
    /// The linked workspace the window shows, for the bindings `{workspace}` and `{branch}`.
    /// `None` for the main workspace.
    pub workspace: Option<Workspace>,
}

/// A session is a tab's (`Tab`) or a connection's tree (`Meta`), per window; or an agent's, per
/// connection (`Agent`, keyed by the agent's key), which no window owns.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Tab(ClientId, DbSessionId),
    Meta(ClientId, DbConnId),
    Agent(String, DbConnId),
    /// A connection's maintenance jobs, per window (`None`: the agents'). Never a tab's or the
    /// tree's session, so a long job does not hold up the tree or the Activity poll.
    Admin(Option<ClientId>, DbConnId),
    /// A connection's backups and restores, per window (`None`: the agents'). A session of its
    /// own, so a maintenance job never waits behind a tool that runs for an hour. Two backups of
    /// one window still run one after the other.
    Utility(Option<ClientId>, DbConnId),
    /// A connection's backend signals (Cancel, Terminate), per window. A session of its own, so a
    /// signal never waits behind a slow statement on the tree's or a tab's session. Closed once
    /// idle for [`SIGNAL_IDLE`].
    Signal(ClientId, DbConnId),
}

/// How long a signal session ([`Key::Signal`]) stays open with no signal. A signal is rare, and
/// the session holds a server connection while it is open.
const SIGNAL_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

impl Key {
    fn owner(&self) -> Option<ClientId> {
        match self {
            Key::Tab(owner, _) | Key::Meta(owner, _) | Key::Signal(owner, _) => Some(*owner),
            Key::Agent(..) => None,
            Key::Admin(owner, _) | Key::Utility(owner, _) => *owner,
        }
    }
}

type Admin = Box<dyn FnOnce(&Inner) + Send>;

/// The database family, as the coordinator holds it.
pub struct Db {
    inner: Arc<Inner>,
    /// The connection list's queue. One thread, so a save followed by a delete land in order.
    admin: flume::Sender<Admin>,
}

struct Inner {
    /// The config root.
    root: PathBuf,
    dirs: ProjectDirs,
    secrets: Arc<Secrets>,
    sessions: Mutex<HashMap<Key, Session>>,
    runs: Arc<Runs>,
    editors: Editors,
    /// The SSH profiles a connection may tunnel through, as the host's settings hold them.
    ssh: SshLookup,
    /// The Kubiq connections' tokens ([`Db::set_tokens`]). Unset: a Databricks connection that
    /// signs in through a Kubiq connection cannot dial.
    tokens: std::sync::OnceLock<TokenLookup>,
    /// The reach generation of each connection ([`reach`]).
    reaches: Mutex<HashMap<DbConnId, u64>>,
}

impl Db {
    /// The service under `root`, its key kept in the OS keychain through the connector family's
    /// secret store, its SSH profiles found through `ssh`. Constructing does no I/O.
    pub fn new(root: PathBuf, ssh: SshLookup) -> Self {
        let keys: Arc<dyn KeySource> = Arc::new(Store::open(&root));
        Self::with_parts(root, keys, ssh)
    }

    /// The same, with the key kept somewhere else — a test's, in memory — and no SSH profiles.
    pub fn with_keys(root: PathBuf, keys: Arc<dyn KeySource>) -> Self {
        Self::with_parts(root, keys, tunnel::no_profiles())
    }

    fn with_parts(root: PathBuf, keys: Arc<dyn KeySource>, ssh: SshLookup) -> Self {
        install_crypto_provider();
        let inner = Arc::new(Inner {
            root: root.clone(),
            dirs: ProjectDirs::new(root.clone()),
            secrets: Arc::new(Secrets::new(root, keys)),
            sessions: Mutex::new(HashMap::new()),
            runs: Arc::new(Runs::default()),
            editors: Editors::default(),
            ssh,
            tokens: std::sync::OnceLock::new(),
            reaches: Mutex::default(),
        });
        let (admin, queue) = flume::unbounded::<Admin>();
        let worker = inner.clone();
        let started = std::thread::Builder::new()
            .name("kubiq-db-admin".into())
            .spawn(move || {
                for job in queue {
                    job(&worker);
                }
            });
        if let Err(error) = started {
            tracing::warn!("the database connection list has no thread: {error}");
        }
        Self { inner, admin }
    }

    /// Give the sessions the Kubiq connections' tokens, for a Databricks or Cosmos DB connection
    /// that signs in through a Microsoft Entra connection. The first call wins.
    pub fn set_tokens(&self, tokens: TokenLookup) {
        let _ = self.inner.tokens.set(tokens);
    }

    /// Answer one message of the family. Never blocks.
    pub fn handle(&self, ctx: Ctx, message: Message) {
        self.inner.reap_signals();
        match message {
            Message::DbConnections { project_id } => self.on_admin(move |db| {
                ctx.asker.send(db.listed(project_id, &ctx.project_path));
            }),
            Message::SaveDbConnection {
                project_id,
                id,
                config,
                password,
                remember,
                agent,
                ssh,
                advanced,
            } => self.on_admin(move |db| {
                let edit = Edit {
                    id,
                    config: *config,
                    password,
                    remember,
                    agent,
                    ssh,
                    advanced,
                };
                db.save(project_id, &ctx.project_path, edit);
                ctx.everyone.send(db.listed(project_id, &ctx.project_path));
            }),
            Message::DeleteDbConnection { project_id, id } => self.on_admin(move |db| {
                db.delete(project_id, &ctx.project_path, id);
                ctx.everyone.send(db.listed(project_id, &ctx.project_path));
            }),
            Message::TestDbConnection {
                project_id,
                probe,
                id,
                config,
                password,
                ssh,
            } => self.test(ctx, project_id, probe, id, *config, password, ssh),
            Message::DbPassword {
                project_id,
                conn,
                password,
                remember,
            } => self.on_admin(move |db| {
                let kept = db
                    .secrets
                    .remember(project_id, conn, password.expose(), remember);
                if let Err(error) = kept {
                    tracing::warn!("a database password could not be kept: {error}");
                    let _ = db
                        .secrets
                        .remember(project_id, conn, password.expose(), false);
                }
                let key = Key::Meta(ctx.client, conn);
                db.submit(&ctx, key, project_id, conn, None, Job::Connect);
            }),
            Message::DbTree {
                project_id,
                conn,
                node,
                kept: true,
            } => self.on_admin(move |db| match db.kept(&ctx, project_id, conn, &node) {
                Some((listing, at)) => {
                    ctx.asker.send(Message::DbTreeListing {
                        project_id,
                        conn,
                        node,
                        result: Ok(listing),
                        kept: Some(at),
                    });
                }
                None => {
                    let key = Key::Meta(ctx.client, conn);
                    db.submit(&ctx, key, project_id, conn, None, Job::Tree { node });
                }
            }),
            Message::DbTree {
                project_id,
                conn,
                node,
                kept: false,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::Tree { node },
            ),
            Message::DbExportDbml {
                project_id,
                conn,
                request,
                database,
                scope,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::Dbml {
                    request,
                    database,
                    scope,
                },
            ),
            Message::DbTableProps {
                project_id,
                conn,
                request,
                table,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::TableProps { request, table },
            ),
            Message::DbObjectProps {
                project_id,
                conn,
                request,
                object,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::ObjectProps { request, object },
            ),
            Message::DbRoles {
                project_id,
                conn,
                request,
                database,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::Roles { request, database },
            ),
            Message::DbTablespaces {
                project_id,
                conn,
                request,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::Tablespaces { request },
            ),
            Message::DbSettings {
                project_id,
                conn,
                request,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::Settings { request },
            ),
            Message::DbActivity {
                project_id,
                conn,
                request,
                database,
                top,
            } => self.inner.submit(
                &ctx,
                Key::Meta(ctx.client, conn),
                project_id,
                conn,
                None,
                Job::Activity {
                    request,
                    database,
                    top,
                },
            ),
            Message::DbSignalBackend {
                project_id,
                conn,
                request,
                pid,
                terminate,
                backend_start,
                database,
            } => {
                // The signal runs on its own session: it refuses the tree's, which reads the
                // Activity panel.
                let reader = self
                    .inner
                    .sessions()
                    .get(&Key::Meta(ctx.client, conn))
                    .and_then(Session::activity_pid);
                self.inner.submit(
                    &ctx,
                    Key::Signal(ctx.client, conn),
                    project_id,
                    conn,
                    None,
                    Job::Signal {
                        request,
                        pid,
                        terminate,
                        backend_start,
                        reader,
                        database: database.filter(|d| !d.is_empty()),
                    },
                )
            }
            Message::DbAdminApply {
                project_id,
                conn,
                request,
                database,
                changes,
            } => {
                self.inner
                    .runs
                    .begin(ctx.client, DbSessionId::generate(), request);
                self.inner.submit(
                    &ctx,
                    Key::Meta(ctx.client, conn),
                    project_id,
                    conn,
                    None,
                    Job::AdminApply {
                        request,
                        database,
                        changes,
                    },
                );
            }
            Message::DbTablePage {
                project_id,
                conn,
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
                self.inner.runs.begin(ctx.client, session, query);
                self.inner.submit(
                    &ctx,
                    Key::Tab(ctx.client, session),
                    project_id,
                    conn,
                    Some(session),
                    Job::Page {
                        session,
                        query,
                        table: *table,
                        filter,
                        order_by,
                        limit,
                        offset,
                        count,
                        read_only,
                    },
                );
            }
            Message::DbQuery {
                project_id,
                conn,
                session,
                query,
                database,
                statements,
                run,
                opts,
            } => {
                self.inner.runs.begin(ctx.client, session, query);
                self.inner.submit(
                    &ctx,
                    Key::Tab(ctx.client, session),
                    project_id,
                    conn,
                    Some(session),
                    Job::Query {
                        session,
                        query,
                        database,
                        statements,
                        run,
                        opts,
                    },
                );
            }
            Message::DbApplyEdits {
                project_id,
                conn,
                session,
                query,
                table,
                edits,
            } => {
                self.inner.runs.begin(ctx.client, session, query);
                self.inner.submit(
                    &ctx,
                    Key::Tab(ctx.client, session),
                    project_id,
                    conn,
                    Some(session),
                    Job::Edits {
                        session,
                        query,
                        table: *table,
                        edits,
                    },
                );
            }
            Message::DbDocQuery {
                project_id,
                conn,
                session,
                request,
                coll,
                query,
                page,
                read_only,
            } => {
                self.inner.runs.begin(ctx.client, session, request);
                let job = docs::DocJob::Query {
                    session,
                    request,
                    coll,
                    query: *query,
                    page,
                    read_only,
                };
                self.doc_job(&ctx, project_id, conn, session, job);
            }
            Message::DbDocSchema {
                project_id,
                conn,
                session,
                request,
                coll,
                sample,
            } => {
                let job = docs::DocJob::Schema {
                    session,
                    request,
                    coll,
                    sample,
                };
                self.doc_job(&ctx, project_id, conn, session, job);
            }
            Message::DbDocApply {
                project_id,
                conn,
                session,
                request,
                coll,
                edits,
            } => {
                self.inner.runs.begin(ctx.client, session, request);
                let job = docs::DocJob::Apply {
                    session,
                    request,
                    coll,
                    edits,
                };
                self.doc_job(&ctx, project_id, conn, session, job);
            }
            Message::DbDocExplain {
                project_id,
                conn,
                session,
                request,
                coll,
                query,
            } => {
                self.inner.runs.begin(ctx.client, session, request);
                let job = docs::DocJob::Explain {
                    session,
                    request,
                    coll,
                    query: *query,
                    read_only: false,
                };
                self.doc_job(&ctx, project_id, conn, session, job);
            }
            Message::DbMaintenance {
                project_id,
                conn,
                job,
                database,
                target,
                action,
            } => {
                let query = self.inner.runs.begin_job(Some(ctx.client), job);
                self.inner.submit(
                    &ctx,
                    Key::Admin(Some(ctx.client), conn),
                    project_id,
                    conn,
                    None,
                    Job::Maintenance(maintenance::Maintenance {
                        job,
                        query,
                        database,
                        target,
                        action,
                        timeout: None,
                        reply: None,
                    }),
                );
            }
            Message::DbCopy {
                project_id,
                conn,
                job,
                database,
                spec,
                path,
            } => {
                let path = match copy::resolve_path(&ctx.project_path, &path) {
                    Ok(path) => path,
                    Err(failure) => {
                        ctx.asker.send(Message::DbJobFinished {
                            project_id,
                            job,
                            result: Err(failure),
                            elapsed_ms: 0,
                        });
                        return;
                    }
                };
                let query = self.inner.runs.begin_job(Some(ctx.client), job);
                self.inner.submit(
                    &ctx,
                    Key::Admin(Some(ctx.client), conn),
                    project_id,
                    conn,
                    None,
                    Job::Copy(copy::Copy {
                        job,
                        query,
                        database,
                        spec,
                        path,
                        timeout: None,
                        reply: None,
                        digest: None,
                    }),
                );
            }
            Message::DbBackup {
                project_id,
                conn,
                job,
                database,
                file,
                options,
            } => self.utility(
                &ctx,
                project_id,
                conn,
                job,
                database,
                file,
                utility::Task::Backup(options),
            ),
            Message::DbRestore {
                project_id,
                conn,
                job,
                database,
                file,
                options,
            } => self.utility(
                &ctx,
                project_id,
                conn,
                job,
                database,
                file,
                utility::Task::Restore(options),
            ),
            // Both run the tools to read their versions or a file: a thread of their own each, one
            // in flight for each window and kind. A second ask while one runs is dropped for the
            // tools (the first answers), and refused for a file.
            Message::DbUtilityTools {
                project_id,
                conn,
                server,
            } => {
                let asker = ctx.asker.clone();
                one_off_for(ctx.client, "kubiq-db-tools", move || {
                    asker.send(Message::DbUtilityToolsFound {
                        project_id,
                        conn,
                        tools: utility::found_tools(server),
                    });
                });
            }
            Message::DbRestoreFile {
                project_id,
                conn,
                file,
            } => {
                let (asker, path, name) =
                    (ctx.asker.clone(), ctx.project_path.clone(), file.clone());
                let started = one_off_for(ctx.client, "kubiq-db-restore-file", move || {
                    let result = utility::read_restore_file(&path, &name);
                    asker.send(Message::DbRestoreFileRead {
                        project_id,
                        conn,
                        file: name,
                        result,
                    });
                });
                if !started {
                    ctx.asker.send(Message::DbRestoreFileRead {
                        project_id,
                        conn,
                        file,
                        result: Err(DbFailure::new(
                            DbFailureKind::Config,
                            "another file is still being read; try again when it is done",
                        )),
                    });
                }
            }
            Message::DbJobCancel { job, .. } => self.inner.runs.cancel_job(Some(ctx.client), job),
            Message::DbCancel { session, query, .. } => {
                self.inner.runs.cancel(ctx.client, session, query)
            }
            Message::DbCloseSession { session, .. } => {
                let client = ctx.client;
                self.inner
                    .drop_where(|key, _| *key == Key::Tab(client, session));
            }
            Message::DbDisconnect { project_id, conn } => {
                let client = ctx.client;
                self.inner
                    .drop_where(|key, held| held.conn == conn && key.owner() == Some(client));
                self.inner.close_reaches(conn);
                ctx.asker.send(Message::DbConnectionState {
                    project_id,
                    conn,
                    state: DbConnState::Idle,
                });
            }
            Message::CreateDbFile { project_id, path } => create_file(ctx, project_id, path),
            // The query store: file work, on the ordered admin thread.
            Message::QueryFiles { project_id } => self.on_admin(move |db| {
                ctx.asker.send(queries_listed(db, project_id));
            }),
            Message::ReadQueryFile { project_id, path } => self.on_admin(move |db| {
                let data = db.dirs.data(project_id);
                ctx.asker.send(match queries::read(&data, &path) {
                    Ok(Some(text)) => Message::QueryFileText {
                        project_id,
                        path,
                        text,
                    },
                    // A file that is gone answers as a delete, so its tab closes with no error.
                    Ok(None) => Message::QueryFileEdited {
                        project_id,
                        path,
                        to: None,
                    },
                    Err(message) => Message::QueryFileFailed {
                        project_id,
                        path,
                        message,
                    },
                });
            }),
            // The host chooses the name, so a create never lands on a file that exists. The
            // listing goes to every window of the project, not only to the asker.
            Message::CreateQueryFile {
                project_id,
                request,
                stem,
                text,
                conn,
                database,
                folder,
            } => self.on_admin(move |db| {
                let data = db.dirs.data(project_id);
                let result = queries::create(&data, &folder, &stem, &text, conn, database);
                let made = result.is_ok();
                ctx.asker.send(Message::QueryFileCreated {
                    project_id,
                    request,
                    result,
                });
                if made {
                    ctx.everyone.send(queries_listed(db, project_id));
                }
            }),
            Message::CreateQueryFolder { project_id, path } => self.on_admin(move |db| {
                let data = db.dirs.data(project_id);
                match queries::create_folder(&data, &path) {
                    Ok(()) => {
                        ctx.everyone.send(queries_listed(db, project_id));
                    }
                    Err(message) => {
                        ctx.asker.send(Message::QueryFileFailed {
                            project_id,
                            path,
                            message,
                        });
                    }
                }
            }),
            // Every window that shows the file takes the new text (`QueryFileText`).
            Message::WriteQueryFile {
                project_id,
                path,
                text,
            } => self.on_admin(move |db| {
                let data = db.dirs.data(project_id);
                let answer = match queries::write(&data, &path, &text) {
                    Ok(()) => (
                        &ctx.everyone,
                        Message::QueryFileText {
                            project_id,
                            path,
                            text,
                        },
                    ),
                    Err(message) => (
                        &ctx.asker,
                        Message::QueryFileFailed {
                            project_id,
                            path,
                            message,
                        },
                    ),
                };
                answer.0.send(answer.1);
            }),
            Message::EditQueryFile {
                project_id,
                path,
                to,
            } => self.on_admin(move |db| {
                let data = db.dirs.data(project_id);
                let done = match &to {
                    Some(to) => queries::rename(&data, &path, to),
                    None => queries::delete(&data, &path),
                };
                match done {
                    Ok(()) => {
                        ctx.everyone.send(Message::QueryFileEdited {
                            project_id,
                            path,
                            to,
                        });
                        ctx.everyone.send(queries_listed(db, project_id));
                    }
                    Err(message) => {
                        ctx.asker.send(Message::QueryFileFailed {
                            project_id,
                            path,
                            message,
                        });
                    }
                }
            }),
            Message::SetQueryConnection {
                project_id,
                address,
                conn,
                database,
            } => self.on_admin(move |db| {
                queries::set_connection(&db.dirs.data(project_id), &address, conn, database);
            }),
            Message::RekeyQueryConnections {
                project_id,
                from,
                to,
            } => self.on_admin(move |db| {
                queries::rekey(&db.dirs.data(project_id), &from, &to);
            }),
            // The shared editors are in memory: answered here, without a thread.
            Message::DbEditors { project_id } => {
                ctx.asker.send(Message::DbEditorsListed {
                    project_id,
                    editors: self.inner.editors.list(project_id),
                });
            }
            Message::DbEditorEdit {
                project_id,
                session,
                text,
                base_rev,
            } => match self
                .inner
                .editors
                .user_edit(project_id, session, text, base_rev)
            {
                UserEdit::Applied(editor) => {
                    ctx.everyone.send(Message::DbEditorChanged {
                        project_id,
                        editor: Box::new(editor),
                        reveal: false,
                    });
                }
                // An agent wrote since the edit's base: the window takes the editor as it stands.
                UserEdit::Stale(editor) => {
                    ctx.asker.send(Message::DbEditorChanged {
                        project_id,
                        editor: Box::new(editor),
                        reveal: false,
                    });
                }
                UserEdit::Unchanged => {}
                UserEdit::Unknown => {
                    tracing::warn!("an edit arrived for a query editor that is not there")
                }
            },
            other => tracing::warn!("the database family was sent {other:?}"),
        }
    }

    /// The handle the SQL MCP servers reach the family through; `everyone` is where the shared
    /// editors and the runs shown in them are broadcast.
    pub fn agent_handle(&self, everyone: Mailbox) -> AgentDb {
        AgentDb::new(self.inner.clone(), everyone)
    }

    /// The read-only handle an edition's extension handler reaches the saved connections through
    /// ([`reach`]). Host side only.
    pub fn reach(&self) -> DbReach {
        DbReach::new(self.inner.clone())
    }

    /// A window has gone: its sessions go, and what they were running is stopped.
    pub fn client_gone(&self, client: ClientId) {
        self.inner.drop_where(|key, _| key.owner() == Some(client));
    }

    fn on_admin(&self, job: impl FnOnce(&Inner) + Send + 'static) {
        if self.admin.send(Box::new(job)).is_err() {
            tracing::warn!("the database connection list has no thread to run on");
        }
    }

    /// A Test dials on a thread of its own: it may take as long as a connect does, and must not
    /// queue the connection list behind it. A named SSH profile tunnels it, and the tunnel goes
    /// with the thread.
    #[allow(clippy::too_many_arguments)]
    fn test(
        &self,
        ctx: Ctx,
        project: ProjectId,
        probe: DbProbeId,
        id: Option<DbConnId>,
        mut config: ConnectionConfig,
        edit: SecretEdit,
        ssh: Option<SshProfileId>,
    ) {
        let secrets = self.inner.secrets.clone();
        let lookup = self.inner.ssh.clone();
        let config_root = self.inner.root.clone();
        let tokens = self.inner.tokens.get().cloned();
        let spawned = std::thread::Builder::new()
            .name("kubiq-db-test".into())
            .spawn(move || {
                let pasted = store::scrub(&mut config);
                config.password = match edit {
                    SecretEdit::Set(secret) => Some(secret.expose().to_string()),
                    SecretEdit::Keep => id.and_then(|id| secrets.password(project, id)).or(pasted),
                    SecretEdit::Clear => None,
                };
                let root = Some(ctx.project_path.as_path()).filter(|p| !p.as_os_str().is_empty());
                store::absolutise(&mut config, root);
                session::bind_workspace(&mut config, ctx.workspace.as_ref(), &ctx.project_path);
                let result =
                    tunnel::route(&mut config, ssh, &lookup, &config_root).and_then(|_tunnel| {
                        let token = session::entra_token(tokens.as_ref(), &config)?;
                        if config.kind.is_document() {
                            return driver::connect_doc(&config, token)
                                .and_then(|mut conn| conn.ping())
                                .map(|()| config.kind.display_name().to_string())
                                .map_err(|e| jobs::failure(&e));
                        }
                        match token {
                            Some(token) => driver::connect_with_token(&config, token),
                            None => driver::connect(&config),
                        }
                        .and_then(|mut conn| conn.ping().map(|()| session::version(&mut *conn)))
                        .map_err(|e| jobs::failure(&e))
                    });
                ctx.asker.send(Message::DbTested {
                    project_id: project,
                    probe,
                    result,
                });
            });
        if let Err(error) = spawned {
            tracing::warn!("a database test could not start a thread: {error}");
        }
    }

    /// Queue a document job on the tab's session.
    fn doc_job(
        &self,
        ctx: &Ctx,
        project_id: ProjectId,
        conn: DbConnId,
        session: DbSessionId,
        job: docs::DocJob,
    ) {
        self.inner.submit(
            ctx,
            Key::Tab(ctx.client, session),
            project_id,
            conn,
            Some(session),
            Job::Doc(job),
        );
    }

    #[cfg(test)]
    fn session_count(&self) -> usize {
        self.inner.sessions().len()
    }
}

/// Run `work` on a thread of its own, named `name`.
fn one_off(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(work) {
        tracing::warn!("{name} could not start a thread: {error}");
    }
}

/// The [`one_off_for`] threads running, by window and name.
static IN_FLIGHT: std::sync::LazyLock<Mutex<std::collections::HashSet<(ClientId, &'static str)>>> =
    std::sync::LazyLock::new(Default::default);

/// [`one_off`], at most one for each window and `name`. Answers false, and runs nothing, while
/// one is in flight.
fn one_off_for(client: ClientId, name: &'static str, work: impl FnOnce() + Send + 'static) -> bool {
    let in_flight = || {
        IN_FLIGHT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if !in_flight().insert((client, name)) {
        return false;
    }
    /// Takes the entry out when the work ends, or when the thread could not start.
    struct Done(ClientId, &'static str);
    impl Drop for Done {
        fn drop(&mut self) {
            IN_FLIGHT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&(self.0, self.1));
        }
    }
    let done = Done(client, name);
    one_off(name, move || {
        let _done = done;
        work();
    });
    true
}

/// The query store's listing and the connection cache, as one answer.
fn queries_listed(db: &Inner, project_id: ProjectId) -> Message {
    let data = db.dirs.data(project_id);
    let cache = queries::cache(&data);
    let (files, folders) = queries::listing(&data);
    Message::QueryFilesListed {
        project_id,
        files,
        folders,
        connections: cache.connections,
        databases: cache.databases,
    }
}

/// Create an empty SQLite file at a host path, on a thread of its own: it touches disk.
fn create_file(ctx: Ctx, project_id: ProjectId, path: String) {
    let spawned = std::thread::Builder::new()
        .name("kubiq-db-create".into())
        .spawn(move || {
            let reply = match driver::create_sqlite_database(Path::new(&path)) {
                Ok(()) => Message::DbFileCreated { project_id, path },
                Err(error) => Message::DbFileError {
                    project_id,
                    path,
                    message: error.to_string(),
                },
            };
            ctx.asker.send(reply);
        });
    if let Err(error) = spawned {
        tracing::warn!("a database file could not start a thread: {error}");
    }
}

impl Inner {
    fn sessions(&self) -> MutexGuard<'_, HashMap<Key, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The reach generation of `conn` ([`reach`]): an [`Opened`] dialled at another one is closed.
    fn reach_generation(&self, conn: DbConnId) -> u64 {
        let gens = self.reaches.lock().unwrap_or_else(|e| e.into_inner());
        gens.get(&conn).copied().unwrap_or(0)
    }

    /// Close the signal sessions idle for [`SIGNAL_IDLE`]. Runs on every message of the family
    /// and on every agent job, so no timer is needed.
    fn reap_signals(&self) {
        self.drop_where(|key, held| {
            matches!(key, Key::Signal(..)) && held.used.elapsed() > SIGNAL_IDLE
        });
    }

    /// Close every [`Opened`] of `conn`: the saved connection was edited, deleted or disconnected.
    fn close_reaches(&self, conn: DbConnId) {
        let mut gens = self.reaches.lock().unwrap_or_else(|e| e.into_inner());
        *gens.entry(conn).or_default() += 1;
    }

    /// Queue a job on a session, starting the session if it is not there. A session whose thread
    /// has died is replaced once; past that the asker is told rather than left waiting.
    fn submit(
        &self,
        ctx: &Ctx,
        key: Key,
        project: ProjectId,
        conn: DbConnId,
        session: Option<DbSessionId>,
        job: Job,
    ) {
        // A window's session binds the workspace the window shows.
        self.submit_in(
            &ctx.asker,
            &ctx.project_path,
            ctx.workspace.clone(),
            key,
            project,
            conn,
            session,
            None,
            job,
        );
    }

    /// [`Self::submit`], answering to `reply` rather than to a window that asked.
    #[allow(clippy::too_many_arguments)]
    fn submit_to(
        &self,
        reply: &Mailbox,
        project_path: &Path,
        key: Key,
        project: ProjectId,
        conn: DbConnId,
        session: Option<DbSessionId>,
        job: Job,
    ) {
        self.submit_in(
            reply,
            project_path,
            None,
            key,
            project,
            conn,
            session,
            None,
            job,
        );
    }

    /// [`Self::submit_to`] in one workspace. A session whose dial bound a workspace serves that
    /// workspace only: a job from another one closes it, and the next dial binds again (§11). A new
    /// session with a `pin` dials only a connection that still has this definition.
    #[allow(clippy::too_many_arguments)]
    fn submit_in(
        &self,
        reply: &Mailbox,
        project_path: &Path,
        workspace: Option<Workspace>,
        key: Key,
        project: ProjectId,
        conn: DbConnId,
        session: Option<DbSessionId>,
        pin: Option<Box<store::StoredConnection>>,
        mut job: Job,
    ) {
        let folder = workspace.as_ref().map(|ws| ws.folder.clone());
        let announce = !matches!(key, Key::Admin(..) | Key::Utility(..) | Key::Signal(..));
        let origin = |this: &Self| Origin {
            project,
            conn,
            session,
            reply: reply.clone(),
            project_path: project_path.to_path_buf(),
            files: this.files(project),
            secrets: this.secrets.clone(),
            runs: this.runs.clone(),
            ssh: this.ssh.clone(),
            config_root: this.root.clone(),
            tokens: this.tokens.get().cloned(),
            closed: Default::default(),
            announce,
            dialled: None,
            identity: None,
            activity_pid: Default::default(),
            ms_server: Default::default(),
            workspace: workspace.clone(),
            bound: Default::default(),
            pin: pin.clone(),
        };
        for _ in 0..2 {
            let sent = {
                let mut sessions = self.sessions();
                if sessions
                    .get(&key)
                    .is_some_and(|held| held.conn != conn || !held.serves(folder.as_deref()))
                {
                    sessions.remove(&key);
                }
                let held = sessions
                    .entry(key.clone())
                    .or_insert_with(|| Session::spawn(origin(self)));
                held.used = Instant::now();
                held.send(job)
            };
            match sent {
                Ok(()) => return,
                Err(back) => {
                    self.sessions().remove(&key);
                    job = *back;
                }
            }
        }
        if let Some(message) = job.refuse(
            &origin(self),
            DbFailure::new(
                DbFailureKind::Disconnected,
                "the database session could not be started",
            ),
        ) {
            reply.send(message);
        }
    }

    /// Close the sessions `pred` picks, and stop what a tab among them was running.
    fn drop_where(&self, mut pred: impl FnMut(&Key, &Session) -> bool) {
        let gone: Vec<Key> = {
            let mut sessions = self.sessions();
            let keys: Vec<Key> = sessions
                .iter()
                .filter(|(key, held)| pred(key, held))
                .map(|(key, _)| key.clone())
                .collect();
            for key in &keys {
                sessions.remove(key);
            }
            keys
        };
        for key in gone {
            if let Key::Tab(client, session) = key {
                self.runs.forget_session(client, session);
            }
        }
    }

    /// The project's connections, each with where its password stands.
    fn listed(&self, project: ProjectId, project_path: &Path) -> Message {
        let stored = self.load(project, project_path);
        let ids: Vec<DbConnId> = stored.iter().map(|c| c.id).collect();
        let states = self.secrets.states(project, &ids);
        Message::DbConnectionsListed {
            project_id: project,
            connections: stored
                .into_iter()
                .zip(states)
                .map(|(stored, password)| DbConnection {
                    id: stored.id,
                    config: stored.config,
                    password,
                    agent: stored.agent,
                    ssh: stored.ssh,
                    advanced: stored.advanced,
                })
                .collect(),
            keystore: self.secrets.keystore(),
        }
    }

    /// The kept listing of a node, if the connection's definition is still the one it was read
    /// through.
    fn kept(
        &self,
        ctx: &Ctx,
        project: ProjectId,
        conn: DbConnId,
        node: &DbNode,
    ) -> Option<(DbListing, DateTime<Utc>)> {
        let mut stored = self
            .load(project, &ctx.project_path)
            .into_iter()
            .find(|c| c.id == conn)?;
        session::bind_workspace(
            &mut stored.config,
            ctx.workspace.as_ref(),
            &ctx.project_path,
        );
        let identity = kept::identity(&stored.config, stored.ssh);
        kept::read(&self.files(project).structure, conn, &identity, node)
    }

    fn files(&self, project: ProjectId) -> store::Files {
        store::Files::of(&self.root, &self.dirs, project)
    }

    fn load(&self, project: ProjectId, project_path: &Path) -> Vec<StoredConnection> {
        let files = self.files(project);
        store::load(&files, root_of(project_path)).unwrap_or_else(|error| {
            tracing::warn!("the database connections of project {project} are unreadable: {error}");
            Vec::new()
        })
    }

    fn write(&self, project: ProjectId, project_path: &Path, list: &[StoredConnection]) {
        let files = self.files(project);
        if let Err(error) = store::save(&files, root_of(project_path), list) {
            // The list the window is answered with is what it sees whether or not it is durable,
            // the knowledge base's own degradation.
            tracing::warn!(
                "the database connections of project {project} could not be written: {error}"
            );
        }
    }

    fn save(&self, project: ProjectId, project_path: &Path, edit: Edit) {
        let Edit {
            id,
            mut config,
            password,
            remember,
            agent,
            ssh,
            advanced,
        } = edit;
        let existing = id.is_some();
        let id = id.unwrap_or_else(DbConnId::generate);
        // A connection string pasted with a password in it: the password goes where passwords go.
        let pasted = store::scrub(&mut config);
        let mut list = self.load(project, project_path);
        let before = list.iter().find(|c| c.id == id).cloned();
        let index = match list.iter().position(|c| c.id == id) {
            Some(index) => {
                list[index].config = config;
                index
            }
            None => {
                list.push(StoredConnection::new(id, config));
                list.len() - 1
            }
        };
        // `None` keeps what is saved — the form that does not edit agent settings.
        if let Some(agent) = agent {
            list[index].agent = agent;
        }
        list[index].ssh = ssh;
        list[index].advanced = advanced;
        // The saved one's invariants first, so a default it cannot hold clears nobody else's.
        store::normalise(std::slice::from_mut(&mut list[index]));
        if list[index].agent.default {
            for (other, connection) in list.iter_mut().enumerate() {
                if other != index {
                    connection.agent.default = false;
                }
            }
        }
        self.write(project, project_path, &list);
        let secret_kept = matches!(password, SecretEdit::Keep) && pasted.is_none();
        let advanced_only = secret_kept
            && before
                .as_ref()
                .is_some_and(|before| advanced_only(before, &list[index]));
        let typed = match password {
            SecretEdit::Set(secret) => Some(secret.expose().to_string()),
            SecretEdit::Keep => pasted,
            SecretEdit::Clear => {
                if let Err(error) = self.secrets.forget(project, id) {
                    tracing::warn!("a database password could not be forgotten: {error}");
                }
                None
            }
        };
        if let Some(typed) = typed.filter(|p| !p.is_empty()) {
            let kept = self.secrets.remember(project, id, &typed, remember);
            if let Err(error) = kept {
                tracing::warn!("a database password could not be kept: {error}");
                let _ = self.secrets.remember(project, id, &typed, false);
            }
        }
        if advanced_only {
            // Only the advanced mode changed: a tab's session, and the transaction it may hold,
            // stays. The sessions that serve the mode's panels and jobs redial.
            self.drop_where(|key, held| {
                held.conn == id && !matches!(key, Key::Tab(..) | Key::Agent(..))
            });
            self.close_reaches(id);
        } else if existing {
            self.drop_where(|_, held| held.conn == id);
            self.close_reaches(id);
        }
    }

    fn delete(&self, project: ProjectId, project_path: &Path, id: DbConnId) {
        self.drop_where(|_, held| held.conn == id);
        self.close_reaches(id);
        if let Err(error) = self.secrets.forget(project, id) {
            tracing::warn!("a database password could not be forgotten: {error}");
        }
        let mut list = self.load(project, project_path);
        list.retain(|c| c.id != id);
        kept::forget(&self.files(project).structure, id);
        self.write(project, project_path, &list);
    }
}

/// Whether a save changed nothing but the advanced mode: same definition, agent settings and SSH
/// profile. The password is the caller's to check.
fn advanced_only(before: &StoredConnection, after: &StoredConnection) -> bool {
    before.config == after.config && before.agent == after.agent && before.ssh == after.ssh
}

/// One `SaveDbConnection`, unpacked.
struct Edit {
    id: Option<DbConnId>,
    config: ConnectionConfig,
    password: SecretEdit,
    remember: bool,
    agent: Option<DbAgentSettings>,
    ssh: Option<SshProfileId>,
    advanced: bool,
}

fn root_of(project_path: &Path) -> Option<&Path> {
    Some(project_path).filter(|p| !p.as_os_str().is_empty())
}

/// `mysql` calls `ClientConfig::builder()`, which panics when two providers are compiled in and
/// none is installed; `tiberius` honours an installed default. Install the connector family's
/// `aws-lc-rs`, once, so both drivers offer the post-quantum key exchange. `sqlx-postgres` names
/// `ring` itself and ignores the default.
fn install_crypto_provider() {
    crate::connectors::tls::install_default();
}
