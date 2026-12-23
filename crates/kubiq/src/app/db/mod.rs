//! The database explorer's wire: what a gesture asks of the host, and where each reply lands.
//!
//! **Every request has one sender here**, so the shapes below are the only place a `Db*` message
//! is built; the packages that draw the explorer, a table tab and a SQL tab call these and never
//! reach `self.bus` for the family themselves. `receive_db` is the one place the replies arrive
//! ([`AppState::receive_db`], called from `app/wire.rs`): the list, the connection states and the
//! Test answers are filed on [`DbState`] here, and each of the others is handed to the handler its
//! package owns — `explorer.rs` the tree, `table.rs` the pages and edits, `table_props.rs` the
//! property views' batch, `roles.rs` the Roles panel, `tablespaces.rs` the Tablespaces panel,
//! `pg_settings.rs` the Settings panel, `activity.rs` the Activity panel and its
//! poll, `sql.rs` the statements, `docs.rs` the document tabs' pages, samples, edits and plans,
//! `settings.rs` the file creation.
//!
//! **A reply for a tab the user has closed is discarded by id** — the handlers look the session
//! up and do nothing when it is gone.

use super::*;
use crate::state::db::{DbState, db_sql_from_key, db_table_from_key};
use kubiq_proto::db::{
    ConnectionConfig, DbFailure, DbNode, DbOutcome, DbRun, DbRunOptions, RowEdit, SecretEdit,
    TableRef,
};
use kubiq_proto::ids::{DbConnId, DbProbeId, DbQueryId, DbSessionId};
use kubiq_proto::messages::Secret;

mod activity;
mod admin;
mod analyzer;
mod copy;
mod docs;
mod explorer;
mod item;
mod maintenance;
mod ms_props;
mod ms_roles;
mod object;
mod pg_settings;
mod queries;
mod roles;
mod settings;
mod sql;
mod table;
mod table_props;
mod tablespaces;
mod utility;
pub use utility::UtilityRun;

/// One page of a table: the structured request, never SQL. The host renders it with the same
/// `kubiq_db::edit` functions the preview used.
pub struct DbPageRequest {
    pub conn: DbConnId,
    pub session: DbSessionId,
    pub table: TableRef,
    /// The WHERE fragment; empty for none.
    pub filter: String,
    /// The ORDER BY fragment; empty for none.
    pub order_by: String,
    pub limit: u32,
    pub offset: u64,
    /// Also ask for the exact `count(*)`, which the first page does.
    pub count: bool,
    pub read_only: bool,
}

/// One SQL run: the statements already split, and how to limit them.
pub struct DbQueryRequest {
    pub conn: DbConnId,
    pub session: DbSessionId,
    pub database: Option<String>,
    pub statements: Vec<String>,
    pub run: DbRun,
    pub opts: DbRunOptions,
}

/// One `DbQueryResult`: the answer to one statement of a run.
pub struct DbQueryReply {
    pub session: DbSessionId,
    pub query: DbQueryId,
    /// The statement's place in the run's `statements`.
    pub index: u32,
    /// The run's final reply; a failure ends the run early and is `last`.
    pub last: bool,
    pub result: Result<Box<DbOutcome>, DbFailure>,
    pub elapsed_ms: u64,
}

impl AppState {
    /// The databases of the project on screen.
    pub fn db(&self, cx: &App) -> Option<&DbState> {
        self.open_project(cx).map(|open| &open.db)
    }

    pub fn db_mut(&mut self, cx: &App) -> Option<&mut DbState> {
        let id = self.project(cx)?;
        self.projects.get_mut(&id).map(|open| &mut open.db)
    }

    // ── Arrival and settings ────────────────────────────────────────

    /// What this project's connections are. Answered with `DbConnectionsListed`, which
    /// `receive_db` files on [`DbState::accept`].
    pub fn ask_db_connections(&mut self, project: ProjectId) {
        self.bus.send(Message::DbConnections {
            project_id: project,
        });
    }

    /// [`Self::ask_db_connections`], as DB mode's `on_enter` (`D184`) — once, until the host has
    /// answered.
    pub(crate) fn ask_db_connections_on_arrival(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if self
            .projects
            .get(&project)
            .is_some_and(|open| !open.db.loaded)
        {
            self.ask_db_connections(project);
        }
    }

    /// The same ask, as the Databases settings section's `on_show`: the section works in a project
    /// that has not opted into the mode, so nothing else will have asked.
    pub(crate) fn on_show_project_db(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.editing_project() else {
            return;
        };
        if self
            .projects
            .get(&project)
            .is_some_and(|open| !open.db.loaded)
        {
            self.ask_db_connections(project);
        }
        cx.notify();
    }

    /// Raise the project settings dialog open on the Databases section — `open_kb_settings`'s twin.
    pub fn open_db_settings(&mut self, cx: &mut Context<Self>) {
        self.open_edit_project(cx);
        let Some(settings) = self.workbench.project_settings.as_mut() else {
            return;
        };
        settings.nav = ProjectNav(ext_ids::PROJECT_DB);
        self.on_show_project_db(cx);
        cx.notify();
    }

    /// What the explorer's filter field now holds.
    pub(super) fn retype_db_filter(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.tree.view.filter = value;
            cx.notify();
        }
    }

    // ── Requests ────────────────────────────────────────────────────

    /// Create (`id` absent) or edit a connection. The password rides `password`; `config.password`
    /// is cleared here so nothing else can put one on the wire by accident. Answered with the list.
    #[allow(clippy::too_many_arguments)]
    pub fn save_db_connection(
        &mut self,
        project: ProjectId,
        id: Option<DbConnId>,
        mut config: ConnectionConfig,
        password: SecretEdit,
        remember: bool,
        agent: kubiq_proto::db::DbAgentSettings,
        ssh: Option<kubiq_proto::ids::SshProfileId>,
        advanced: bool,
    ) {
        config.password = None;
        self.bus.send(Message::SaveDbConnection {
            project_id: project,
            id,
            config: Box::new(config),
            password,
            remember,
            agent: Some(agent),
            ssh,
            advanced,
        });
    }

    /// Remove a connection; its sessions close here as well, so no tab outlives the connection it
    /// was reading. Answered with the list.
    pub fn delete_db_connection(&mut self, project: ProjectId, id: DbConnId) {
        self.close_db_tabs_of(project, id);
        self.bus.send(Message::DeleteDbConnection {
            project_id: project,
            id,
        });
    }

    /// Try a configuration without saving it, and answer with the probe to look the result up by
    /// in `DbState::probes`. `id` with `Keep` means the saved password, used host-side; `ssh` is
    /// the profile the host tunnels the Test through.
    pub fn test_db_connection(
        &mut self,
        project: ProjectId,
        id: Option<DbConnId>,
        mut config: ConnectionConfig,
        password: SecretEdit,
        ssh: Option<kubiq_proto::ids::SshProfileId>,
    ) -> DbProbeId {
        config.password = None;
        let probe = DbProbeId::generate();
        self.bus.send(Message::TestDbConnection {
            project_id: project,
            probe,
            id,
            config: Box::new(config),
            password,
            ssh,
        });
        probe
    }

    /// The password a `NeedsPassword` connection asked for. The prompt goes down at once; the
    /// answer is a `DbConnectionState`.
    pub fn send_db_password(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        password: String,
        remember: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.projects.get_mut(&project) {
            open.db.password_prompt = None;
        }
        self.bus.send(Message::DbPassword {
            project_id: project,
            conn,
            password: Secret::new(password),
            remember,
        });
        cx.notify();
    }

    /// The children of one node of a connection's tree. Answered with `DbTreeListing`. With
    /// `kept`, the structure the host keeps will do, and it dials only for what it does not hold.
    pub fn ask_db_tree(&mut self, project: ProjectId, conn: DbConnId, node: DbNode, kept: bool) {
        self.bus.send(Message::DbTree {
            project_id: project,
            conn,
            node,
            kept,
        });
    }

    /// One page of a table. Answers the run's id: the tab keeps it, and a reply naming any other
    /// is stale. Answered with `DbTablePageResult`.
    pub fn ask_db_table_page(&mut self, project: ProjectId, request: DbPageRequest) -> DbQueryId {
        let query = DbQueryId::generate();
        self.bus.send(Message::DbTablePage {
            project_id: project,
            conn: request.conn,
            session: request.session,
            query,
            table: Box::new(request.table),
            filter: request.filter,
            order_by: request.order_by,
            limit: request.limit,
            offset: request.offset,
            count: request.count,
            read_only: request.read_only,
        });
        query
    }

    /// A table's properties for the advanced mode's property views. Answers the request's id: the
    /// tab keeps it, and a reply naming any other is stale. Answered with `DbTablePropsResult`.
    pub fn ask_db_table_props(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        table: TableRef,
    ) -> DbQueryId {
        let request = DbQueryId::generate();
        self.bus.send(Message::DbTableProps {
            project_id: project,
            conn,
            request,
            table,
        });
        request
    }

    /// Run SQL. Answers the run's id, which `cancel_db_query` stops it by. Answered with one
    /// `DbQueryResult` per statement.
    pub fn run_db_query(&mut self, project: ProjectId, request: DbQueryRequest) -> DbQueryId {
        let query = DbQueryId::generate();
        self.bus.send(Message::DbQuery {
            project_id: project,
            conn: request.conn,
            session: request.session,
            query,
            database: request.database,
            statements: request.statements,
            run: request.run,
            opts: request.opts,
        });
        query
    }

    /// Apply a batch of row edits in one transaction. Answers the run's id; answered with
    /// `DbEditsApplied`.
    pub fn apply_db_edits(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        session: DbSessionId,
        table: TableRef,
        edits: Vec<RowEdit>,
    ) -> DbQueryId {
        let query = DbQueryId::generate();
        self.bus.send(Message::DbApplyEdits {
            project_id: project,
            conn,
            session,
            query,
            table: Box::new(table),
            edits,
        });
        query
    }

    /// Run a batch of advanced-mode changes as one unit, on a connection of the batch's engine.
    /// Answers the request's id: the tab keeps it. Answered with `DbAdminApplied`.
    pub fn apply_db_admin(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        database: Option<String>,
        changes: kubiq_proto::db::AdminBatch,
    ) -> DbQueryId {
        let request = DbQueryId::generate();
        self.bus.send(Message::DbAdminApply {
            project_id: project,
            conn,
            request,
            database,
            changes,
        });
        request
    }

    /// Stop a running statement. Nothing answers: the running reply ends `Cancelled`.
    pub fn cancel_db_query(&mut self, project: ProjectId, session: DbSessionId, query: DbQueryId) {
        self.bus.send(Message::DbCancel {
            project_id: project,
            session,
            query,
        });
    }

    /// Close a tab's session on the host. Nothing answers.
    pub fn close_db_session(&mut self, project: ProjectId, session: DbSessionId) {
        self.bus.send(Message::DbCloseSession {
            project_id: project,
            session,
        });
    }

    /// Drop every session of a connection. Answered with `DbConnectionState`.
    pub fn disconnect_db(&mut self, project: ProjectId, conn: DbConnId) {
        self.bus.send(Message::DbDisconnect {
            project_id: project,
            conn,
        });
    }

    /// Create an empty SQLite database at a host path the host-browse picker chose. Answered with
    /// `DbFileCreated` or `DbFileError`.
    pub fn create_db_file(&mut self, project: ProjectId, path: String) {
        self.bus.send(Message::CreateDbFile {
            project_id: project,
            path,
        });
    }

    // ── Tabs ────────────────────────────────────────────────────────

    /// A tab's × (or a removal by the dock, "close others", "close all"): its state goes, its panel
    /// with it, and the host is told to drop the session. Called from the panel's `on_removed`,
    /// like `closed_file_panel`.
    ///
    /// An object tab, an admin tab or a document tab that holds pending changes asks first, like a file tab: the
    /// panel comes back and the Unsaved-changes question is raised. Discard answers it through
    /// [`Self::discard_db_tab`].
    pub fn closed_db_panel(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(key) = kind.db_key().map(str::to_string) else {
            return;
        };
        let blocked = self
            .projects
            .get(&project)
            .is_some_and(|open| open.db.close_blocked(&key));
        if blocked {
            self.workbench.file_dialog = Some(FileDialog::DiscardChanges { key });
            self.pending_panels.push(PanelEdit::Open(kind.clone()));
            cx.notify();
            return;
        }
        self.drop_db_tab_state(project, &key);
        self.panels.remove(kind);
        cx.notify();
    }

    /// Close a database tab and lose what it holds: the answer Discard to the Unsaved-changes
    /// question, and the close of a table tab that is opened again under a new name. Its state
    /// goes first, so the close that follows asks nothing.
    pub fn discard_db_tab(&mut self, project: ProjectId, key: &str, cx: &mut Context<Self>) {
        self.drop_db_tab_state(project, key);
        let kind = if crate::state::db::db_admin_from_key(key).is_some() {
            PanelKind::DbAdmin(key.to_string())
        } else if crate::state::db::db_docs_from_key(key).is_some() {
            PanelKind::DbDocs(key.to_string())
        } else if crate::state::db::item::is_item_key(key) {
            PanelKind::DbItem(key.to_string())
        } else {
            PanelKind::DbSql(key.to_string())
        };
        self.pending_panels.push(PanelEdit::Close(kind));
        cx.notify();
    }

    /// Drop a database tab's state, and tell the host to drop its session. An admin tab holds no
    /// session: its pages' state goes, and with it any pending password.
    fn drop_db_tab_state(&mut self, project: ProjectId, key: &str) {
        if let Some(session) = crate::state::db::analyzer::db_plan_from_key(key) {
            if let Some(open) = self.projects.get_mut(&project) {
                // an agent's later note or proposal does not open it again (`D267`)
                let id = open
                    .db
                    .plans
                    .iter()
                    .find(|tab| tab.key == key)
                    .and_then(|tab| tab.plan_id);
                open.db.dismissed_plans.extend(id);
                open.db.plans.retain(|tab| tab.key != key);
            }
            self.close_db_session(project, session);
            return;
        }
        if let Some(conn) = crate::state::db::db_admin_from_key(key) {
            if let Some(open) = self.projects.get_mut(&project) {
                open.db.admins.retain(|tab| tab.key != key);
                open.db.drop_admin_pages(conn);
            }
            return;
        }
        if crate::state::db::object::db_object_from_key(key).is_some() {
            if let Some(open) = self.projects.get_mut(&project) {
                open.db.objects.retain(|tab| tab.key != key);
            }
            return;
        }
        if crate::state::db::db_docs_from_key(key).is_some() {
            let session = self.projects.get_mut(&project).and_then(|open| {
                let at = open.db.docs.iter().position(|tab| tab.key == key)?;
                Some(open.db.docs.remove(at).session)
            });
            if let Some(session) = session {
                self.close_db_session(project, session);
            }
            return;
        }
        let session = self.projects.get_mut(&project).and_then(|open| {
            match (db_table_from_key(key), db_sql_from_key(key)) {
                (Some(_), _) => open
                    .db
                    .tables
                    .iter()
                    .position(|tab| tab.key == key)
                    .map(|at| open.db.tables.remove(at).session),
                (_, Some(session)) => open
                    .db
                    .sqls
                    .iter()
                    .position(|tab| tab.session == session)
                    .map(|at| open.db.sqls.remove(at).session),
                _ => None,
            }
        });
        if let Some(session) = session {
            self.close_db_session(project, session);
        }
    }

    /// ⌘W over a database tab: close the displayed SQL or object tab. Returns whether one was the
    /// displayed panel, so the caller knows the key was answered.
    ///
    /// A SQL tab here is an agent's shared editor, and the host holds its text, so it closes at
    /// once. A query file's SQL tab is an item tab and does not close here. An object tab with
    /// pending row edits or a pending property batch asks first, on the file tabs' discard dialog.
    pub fn close_active_db_tab(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(
            kind @ (PanelKind::DbItem(_)
            | PanelKind::DbSql(_)
            | PanelKind::DbAdmin(_)
            | PanelKind::DbPlan(_)
            | PanelKind::DbDocs(_)),
        ) = self.workbench.active_panel.clone()
        else {
            return false;
        };
        let Some(key) = kind.db_key().map(str::to_string) else {
            return false;
        };
        let Some(project) = self.project(cx) else {
            return false;
        };
        let Some(open) = self.projects.get(&project) else {
            return false;
        };
        if open.db.close_blocked(&key) {
            self.workbench.file_dialog = Some(FileDialog::DiscardChanges { key });
            cx.notify();
            return true;
        }
        self.pending_panels.push(PanelEdit::Close(kind));
        cx.notify();
        true
    }

    /// Close every tab of one connection — it was removed or edited out from under them.
    fn close_db_tabs_of(&mut self, project: ProjectId, conn: DbConnId) {
        self.close_db_admin_panels_of(project, conn);
        self.close_db_plans_of(project, conn);
        self.close_db_objects_of(project, conn);
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let tables: Vec<_> = open
            .db
            .tables
            .iter()
            .filter(|tab| tab.conn == conn)
            .map(|tab| (tab.key.clone(), tab.session))
            .collect();
        let sqls: Vec<_> = open
            .db
            .sqls
            .iter()
            .filter(|tab| tab.conn == conn && tab.file.is_none())
            .map(|tab| (tab.key(), tab.session))
            .collect();
        open.db.tables.retain(|tab| tab.conn != conn);
        let docs: Vec<_> = open
            .db
            .docs
            .iter()
            .filter(|tab| tab.conn == conn)
            .map(|tab| (tab.key.clone(), tab.session))
            .collect();
        open.db.docs.retain(|tab| tab.conn != conn);
        // A query file's tab stays open: its session goes, and the next run opens a fresh one.
        let files: Vec<DbSessionId> = open
            .db
            .sqls
            .iter()
            .filter(|tab| tab.conn == conn && tab.file.is_some())
            .map(|tab| tab.session)
            .collect();
        open.db
            .sqls
            .retain(|tab| tab.conn != conn || tab.file.is_some());
        for session in files {
            self.close_db_session(project, session);
        }
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        open.db.drop_admin_pages(conn);
        self.settle_db_admin(project);
        for (key, session) in tables {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbItem(key)));
            self.close_db_session(project, session);
        }
        for (key, session) in sqls {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbSql(key)));
            self.close_db_session(project, session);
        }
        for (key, session) in docs {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbDocs(key)));
            self.close_db_session(project, session);
        }
    }

    /// Build the widgets the tabs and the connection form queued, in `render`, where there is a
    /// `Window`. Each package builds its own.
    pub(super) fn build_db_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.restore_db_admin(project);
        }
        self.build_db_table_widgets(window, cx);
        self.build_db_sql_widgets(window, cx);
        self.build_db_docs_widgets(window, cx);
        self.build_db_roles_widgets(window, cx);
        self.build_db_spaces_widgets(window, cx);
        self.build_db_object_widgets(window, cx);
        self.build_db_settings_widgets(window, cx);
        self.build_db_activity_widgets(window, cx);
        self.build_db_maintenance_widgets(window, cx);
        self.build_db_copy_widgets(window, cx);
        self.build_db_utility_widgets(window, cx);
        self.build_db_form_widgets(window, cx);
    }

    // ── Replies ─────────────────────────────────────────────────────

    /// The database family's replies.
    ///
    /// Every arm is guarded on the project still being held, the file family's rule: a reply can
    /// land after the window has stopped holding the project it names.
    ///
    /// Answers with the message when it belongs to another family.
    pub(super) fn receive_db(
        &mut self,
        _host: HostRef,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            message @ (Message::QueryFilesListed { .. }
            | Message::QueryFileCreated { .. }
            | Message::QueryFileEdited { .. }
            | Message::QueryFileText { .. }
            | Message::QueryFileFailed { .. }) => return self.receive_queries(message, cx),
            Message::DbConnectionsListed {
                project_id,
                connections,
                keystore,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.db.accept(connections, keystore);
                // A connection the list no longer holds takes its tabs with it.
                let gone: Vec<DbConnId> = open
                    .db
                    .tables
                    .iter()
                    .map(|tab| tab.conn)
                    // A query file's tab stays: it asks for a connection again instead.
                    .chain(
                        open.db
                            .sqls
                            .iter()
                            .filter(|tab| tab.file.is_none())
                            .map(|tab| tab.conn),
                    )
                    .chain(open.db.roles.iter().map(|tab| tab.conn))
                    .chain(open.db.docs.iter().map(|tab| tab.conn))
                    .chain(open.db.activity.iter().map(|tab| tab.conn))
                    .filter(|conn| open.db.connection(*conn).is_none())
                    .collect();
                // An Activity page holds nothing to lose: it goes with the advanced mode. The
                // admin tab closes once no page is left (`settle_db_admin`, from the prune below).
                let quiet: Vec<String> = open
                    .db
                    .activity
                    .iter()
                    .filter(|tab| {
                        open.db.connection(tab.conn).is_some_and(|conn| {
                            !conn.serves(kubiq_proto::db::AdminFeature::Activity)
                        })
                    })
                    .map(|tab| tab.key.clone())
                    .collect();
                open.db.activity.retain(|tab| !quiet.contains(&tab.key));
                // A connection that left the advanced mode takes its Roles page with it. A page
                // with pending changes stays: it shows them and refuses Apply until the mode is
                // back, so no edit is lost without a question.
                let plain: Vec<String> = open
                    .db
                    .roles
                    .iter()
                    .filter(|tab| {
                        tab.pending().is_empty()
                            && open.db.connection(tab.conn).is_some_and(|conn| {
                                !conn.serves(kubiq_proto::db::AdminFeature::Principals)
                            })
                    })
                    .map(|tab| tab.key.clone())
                    .collect();
                open.db.roles.retain(|tab| !plain.contains(&tab.key));
                for conn in gone {
                    self.close_db_tabs_of(project_id, conn);
                }
                if let Some(open) = self.projects.get_mut(&project_id) {
                    let known: Vec<DbConnId> = open.db.connections.iter().map(|c| c.id).collect();
                    for tab in open.db.sqls.iter_mut().filter(|tab| tab.file.is_some()) {
                        if !known.contains(&tab.conn) {
                            tab.unpicked = true;
                            if let Some(first) = known.first() {
                                tab.conn = *first;
                            }
                        }
                    }
                }
                self.prune_db_admin_panels(project_id);
                self.ask_db_editors_once(project_id);
                self.ask_query_files_once(project_id);
                self.migrate_db_sql_drafts(project_id);
                // A file being opened as SQLite was waiting on the list, or on its own save.
                self.settle_sqlite_open(project_id, cx);
                cx.notify();
            }

            Message::DbEditorsListed {
                project_id,
                editors,
            } => {
                for editor in editors {
                    self.on_db_editor(project_id, editor, false, cx);
                }
            }

            Message::DbEditorChanged {
                project_id,
                editor,
                reveal,
            } => self.on_db_editor(project_id, *editor, reveal, cx),

            Message::DbPlanAgent {
                project_id,
                state,
                reveal,
                node,
            } => self.on_db_plan_agent(project_id, *state, reveal, node, cx),

            Message::DbAgentRun {
                project_id,
                session,
                query,
                statements,
            } => self.on_db_agent_run(project_id, session, query, statements, cx),

            Message::DbConnectionState {
                project_id,
                conn,
                state,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.db.set_state(conn, state);
                self.on_db_activity_conn_state(project_id, conn);
                self.on_db_connection_state(project_id, conn, cx);
                cx.notify();
            }

            Message::DbTested {
                project_id,
                probe,
                result,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.db.probes.insert(probe, result);
                cx.notify();
            }

            Message::DbTreeListing {
                project_id,
                conn,
                node,
                result,
                kept,
            } => self.on_db_tree_listing(project_id, conn, node, result, kept, cx),

            Message::DbTablePageResult {
                project_id,
                session,
                query,
                result,
                elapsed_ms,
            } => self.on_db_table_page(project_id, session, query, result, elapsed_ms, cx),

            Message::DbTablePropsResult {
                project_id,
                request,
                result,
                ..
            } => self.on_db_table_props(project_id, request, result, cx),

            Message::DbObjectPropsResult {
                project_id,
                request,
                result,
                ..
            } => self.on_db_object_props(project_id, request, result, cx),

            Message::DbEditsApplied {
                project_id,
                session,
                query,
                result,
            } => self.on_db_edits_applied(project_id, session, query, result, cx),

            Message::DbAdminApplied {
                project_id,
                request,
                result,
                ..
            } => {
                if self.db_roles_owns(project_id, request) {
                    self.on_db_roles_applied(project_id, request, result, cx)
                } else if self.db_object_owns(project_id, request) {
                    self.on_db_object_applied(project_id, request, result, cx)
                } else if self.db_spaces_owns(project_id, request) {
                    self.on_db_spaces_applied(project_id, request, result, cx)
                } else if self.db_create_owns(project_id, request) {
                    self.on_db_create_applied(project_id, result, cx)
                } else {
                    self.on_db_admin_applied(project_id, request, result, cx)
                }
            }

            Message::DbTablespacesResult {
                project_id,
                conn,
                request,
                result,
            } => self.on_db_tablespaces_result(project_id, conn, request, result, cx),

            Message::DbSettingsResult {
                project_id,
                conn,
                request,
                result,
            } => self.on_db_settings_result(project_id, conn, request, result, cx),

            Message::DbRolesResult {
                project_id,
                conn,
                request,
                result,
            } => self.on_db_roles_result(project_id, conn, request, result, cx),

            Message::DbActivityResult {
                project_id,
                conn,
                request,
                result,
            } => {
                if self.db_object_terminate_owns(project_id, request) {
                    self.on_db_object_terminate_read(project_id, request, result, cx)
                } else {
                    self.on_db_activity_result(project_id, conn, request, result, cx)
                }
            }

            Message::DbBackendSignaled {
                project_id,
                conn,
                request,
                pid,
                terminate,
                result,
            } => self.on_db_backend_signaled(project_id, conn, request, pid, terminate, result, cx),

            Message::DbQueryResult {
                project_id,
                session,
                query,
                index,
                last,
                result,
                elapsed_ms,
            } => {
                let reply = DbQueryReply {
                    session,
                    query,
                    index,
                    last,
                    result,
                    elapsed_ms,
                };
                self.on_db_query_result(project_id, reply, cx)
            }

            Message::DbDocPage {
                project_id,
                session,
                request,
                result,
            } => self.on_db_doc_page(project_id, session, request, result, cx),

            Message::DbDocSchemaResult {
                project_id,
                session,
                request,
                result,
            } => self.on_db_doc_schema(project_id, session, request, result, cx),

            Message::DbDocApplied {
                project_id,
                session,
                request,
                result,
            } => self.on_db_doc_applied(project_id, session, request, result, cx),

            Message::DbDocExplained {
                project_id,
                session,
                request,
                result,
            } => self.on_db_doc_explained(project_id, session, request, result, cx),

            Message::DbFileCreated { project_id, path } => {
                self.on_db_file_created(project_id, path, cx)
            }

            Message::DbFileError {
                project_id,
                path,
                message,
            } => self.on_db_file_error(project_id, path, message, cx),

            Message::DbDbmlReady {
                project_id,
                request,
                result,
                ..
            } => self.on_db_dbml_ready(project_id, request, result, cx),

            Message::DbJobStarted {
                project_id,
                job,
                statement,
                ..
            } => self.on_db_job_started(project_id, job, statement, cx),

            Message::DbJobOutput {
                project_id,
                job,
                lines,
            } => self.on_db_job_output(project_id, job, lines, cx),

            Message::DbJobProgress {
                project_id,
                job,
                done,
                total,
            } => self.on_db_job_progress(project_id, job, done, total, cx),

            Message::DbJobFinished {
                project_id,
                job,
                result,
                elapsed_ms,
            } => self.on_db_job_finished(project_id, job, result, elapsed_ms, cx),

            Message::DbUtilityToolsFound {
                project_id,
                conn,
                tools,
            } => self.on_db_utility_tools(project_id, conn, tools, cx),

            Message::DbRestoreFileRead {
                project_id,
                conn,
                file,
                result,
            } => self.on_db_restore_file(project_id, conn, file, result, cx),

            other => return Some(other),
        }
        None
    }
}
