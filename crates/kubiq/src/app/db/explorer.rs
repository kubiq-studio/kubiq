//! The explorer's handlers: a tree listing arriving, a row pressed, a menu raised and picked, the
//! keys, and the password prompt a `NeedsPassword` connection raises.
//!
//! Every request goes out through the helpers in `super`; what this file adds is the gesture that
//! decides which one. A node is fetched when it is first opened ([`DbTreeState::toggle`]), never
//! because the filter asked — the filter reads what is already loaded.

use super::*;
use crate::ext::SlotId;
use crate::state::MenuId;
use crate::state::db::item::ObjectFacet;
use crate::state::db::open_file::{SQLITE_HEADER, has_sqlite_header};
use crate::state::db::tree::{
    DbAction, DbKey, DbMenu, DbTreeState, NodeKind, Toggled, advanced_switch,
};
use crate::state::db::utility::UtilityKind;
use crate::state::db::{DbmlSink, SqliteOpen, SqliteStage, SqliteStep};
use chrono::{DateTime, Utc};
use gpui::ClipboardItem;
use kubiq_proto::db::{DbConnState, DbKeystore, DbKind, DbListing, SecretEdit};
use kubiq_proto::ids::DbExportId;

impl AppState {
    /// A `DbTreeListing`: file `result` under `node` of `conn`'s tree, or the failure on its row.
    pub(super) fn on_db_tree_listing(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        node: DbNode,
        result: Result<DbListing, DbFailure>,
        kept: Option<DateTime<Utc>>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(kind) = open.db.connection(conn).map(|c| c.config.kind) else {
            return;
        };
        for next in open.db.tree.apply(conn, kind, &node, result, kept) {
            self.ask_db_tree(project, conn, next, false);
        }
        cx.notify();
    }

    /// A `DbConnectionState`, after `receive_db` filed it: a connection that has just come up
    /// answers the open root that was waiting on it: a listing that failed for want of a password,
    /// or one from the kept structure.
    pub(super) fn on_db_connection_state(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if !matches!(open.db.state_of(conn), DbConnState::Connected { .. }) {
            return;
        }
        let Some(kind) = open.db.connection(conn).map(|c| c.config.kind) else {
            return;
        };
        if let Some(node) = open.db.tree.on_up(conn, kind) {
            self.ask_db_tree(project, conn, node, false);
        }
        cx.notify();
    }

    // ── Opening and fetching ────────────────────────────────────────

    /// Run a tree mutation that may need a `DbTree` sent, and send it.
    pub(super) fn with_db_tree(
        &mut self,
        conn: DbConnId,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut DbTreeState, DbKind) -> Toggled,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let Some(kind) = db.connection(conn).map(|c| c.config.kind) else {
            return;
        };
        let up = matches!(db.state_of(conn), DbConnState::Connected { .. });
        match act(&mut db.tree, kind) {
            Toggled::Done => {}
            Toggled::Ask(node) => self.ask_db_tree(project, conn, node, !up),
            Toggled::Fetch(node) => self.ask_db_tree(project, conn, node, false),
        }
        cx.notify();
    }

    /// Open or close a node; the twisty, and the row for a node that has nothing else to do.
    pub fn toggle_db_node(&mut self, conn: DbConnId, id: String, cx: &mut Context<Self>) {
        self.with_db_tree(conn, cx, |tree, kind| tree.toggle(conn, &id, kind));
    }

    /// Open a connection's root and ask for its databases — which is also what dials it.
    pub fn connect_db(&mut self, conn: DbConnId, cx: &mut Context<Self>) {
        self.with_db_tree(conn, cx, |tree, kind| tree.connect(conn, kind));
    }

    /// A press on a row. It selects; a relation opens its table on the second press and leaves its
    /// columns to the twisty, and anything else opens or closes on the first.
    pub fn click_db_row(
        &mut self,
        conn: DbConnId,
        id: String,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        db.tree.view.cursor = Some(id.clone());
        let Some(node) = db.tree.node(conn, &id) else {
            return;
        };
        let (relation, expandable) = (node.table_ref().is_some(), node.expandable());
        let admin = node.admin_panel();
        let collection = node
            .collection()
            .map(|(coll, info)| (coll, info.partition_key.clone()));
        // A sequence or a function has no table: a double-click opens its object panel.
        let leaf = (!relation
            && !expandable
            && db
                .tree
                .serves(conn, kubiq_proto::db::AdminFeature::ObjectProps))
        .then(|| crate::state::db::object::object_ref(node))
        .flatten();
        self.focus_db_tree(window, cx);
        if let Some(panel) = admin {
            self.open_db_admin_panel(conn, panel, window, cx);
            cx.notify();
            return;
        }
        if let Some((coll, partition_key)) = collection
            && clicks >= 2
        {
            self.open_db_docs(conn, coll, partition_key, cx);
            cx.notify();
            return;
        }
        if let Some(object) = leaf {
            if clicks >= 2 {
                self.open_db_object_structure(conn, object, cx);
            }
            cx.notify();
            return;
        }
        match relation {
            true if clicks >= 2 => self.open_db_node_table(conn, &id, cx),
            true => {}
            false if expandable && clicks < 2 => self.toggle_db_node(conn, id, cx),
            false => {}
        }
        cx.notify();
    }

    /// Run the `ext::db_admin` entry an Admin row stands for — the base's own open a panel.
    fn open_db_admin_panel(
        &mut self,
        conn: DbConnId,
        entry: SlotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = crate::ext::db_admin::entry(entry) else {
            return;
        };
        let target = crate::ext::db_admin::DbAdminTarget {
            project: self.project(cx),
            conn,
            label: entry.label.to_string(),
            database: None,
            table: None,
        };
        (entry.open)(self, target, window, cx);
    }

    /// Open the table or view a tree node stands for, and tell its tab what the tree knows that
    /// the tab does not: the estimated row count, and whether it is a table at all (a view or a
    /// synonym is forced read-only).
    pub(crate) fn open_db_node_table(&mut self, conn: DbConnId, id: &str, cx: &mut Context<Self>) {
        let Some((table, rows, editable)) = self
            .db(cx)
            .and_then(|db| db.tree.node(conn, id))
            .and_then(|node| match &node.kind {
                NodeKind::Object(obj) if obj.kind.is_relation() => {
                    Some((obj.table_ref(), obj.approx_rows, obj.kind.is_editable()))
                }
                _ => None,
            })
        else {
            return;
        };
        self.open_db_table(conn, table.clone(), cx);
        self.set_db_table_facts(conn, &table, rows, editable, cx);
        let key = crate::state::db::db_table_key(conn, &table);
        self.db_item_set_facet(&key, ObjectFacet::Data, cx);
    }

    /// Open an object's tab on Structure, or bring the open one forward on Structure.
    fn open_db_object_structure(
        &mut self,
        conn: DbConnId,
        object: kubiq_db::pg::objects::PgObjectRef,
        cx: &mut Context<Self>,
    ) {
        let key = crate::state::db::object::db_object_key(conn, &object);
        self.open_db_object(conn, object, cx);
        self.db_item_set_facet(&key, ObjectFacet::Structure, cx);
    }

    // ── The right-click menu ────────────────────────────────────────

    /// Raise the menu at the pointer. A row with nothing to offer (a group, a note) raises none.
    pub fn open_db_menu(
        &mut self,
        conn: DbConnId,
        id: String,
        at: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let state = db.state_of(conn).clone();
        let advanced = db.connection(conn).and_then(advanced_switch);
        let Some(row) = db.tree.menu_row(conn, &id, &state, advanced) else {
            return;
        };
        db.tree.view.cursor = Some(id.clone());
        db.menu_epoch = db.menu_epoch.wrapping_add(1);
        db.menu = Some(DbMenu {
            epoch: db.menu_epoch,
            x: at.0,
            y: at.1,
            conn,
            node: id,
            row,
        });
        self.workbench.open_menu = Some(MenuId::Db);
        cx.notify();
    }

    /// Take the menu down with the window's own `close_menu`, which peels every menu at once.
    pub(crate) fn drop_db_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.menu = None;
            db.row_menu = None;
        }
    }

    /// The menu's own outside click, carrying the menu it was drawn for: a dismiss for a menu
    /// already replaced by the right-click that raised the next one does nothing.
    pub fn dismiss_db_menu(&mut self, epoch: u64, cx: &mut Context<Self>) {
        let gone = match self.db_mut(cx) {
            Some(db) => {
                if db.menu.as_ref().is_some_and(|menu| menu.epoch == epoch) {
                    db.menu = None;
                }
                db.menu.is_none()
            }
            None => false,
        };
        if gone && self.workbench.open_menu == Some(MenuId::Db) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// Act on the entry the menu drew at `index` — an index into [`DbMenu::entries`], so the menu
    /// is taken down and read here rather than by whoever drew it.
    pub fn pick_db_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(menu) = self.db_mut(cx).and_then(|db| db.menu.take()) else {
            return;
        };
        self.workbench.open_menu = None;
        let Some(action) = menu.entries().get(index).copied() else {
            cx.notify();
            return;
        };
        let conn = menu.conn;
        let Some(node) = self
            .db(cx)
            .and_then(|db| db.tree.node(conn, &menu.node))
            .map(|node| {
                (
                    node.label.clone(),
                    node.database(),
                    node.table_ref(),
                    crate::state::db::object::object_ref(node),
                    node.collection()
                        .map(|(coll, info)| (coll, info.partition_key.clone())),
                )
            })
        else {
            cx.notify();
            return;
        };
        let (label, database, table, object, collection) = node;

        match action {
            DbAction::Connect => self.connect_db(conn, cx),
            // The tree stays: it is the structure as last read.
            DbAction::Disconnect => self.disconnect_db(project, conn),
            DbAction::NewSql => self.open_db_sql(conn, database, cx),
            // The editor opens with the table's first page as a `SELECT`, in the engine's own
            // dialect — the same builder the table tab pages with.
            DbAction::OpenInSql => {
                let kind = self
                    .db(cx)
                    .and_then(|db| db.connection(conn))
                    .map(|saved| saved.config.kind);
                let text = match (&table, kind) {
                    (Some(table), Some(kind)) => {
                        kubiq_db::edit::select_table(kind, table, None, "", "", 100, 0)
                    }
                    _ => String::new(),
                };
                self.open_db_sql_text(conn, database, text, cx);
            }
            // A collection fetches nothing of its own: its database lists it again, count included.
            DbAction::Refresh if collection.is_some() => {
                let id = menu.node.clone();
                self.with_db_tree(conn, cx, |tree, kind| {
                    tree.refresh_parent(conn, kind, |node| node.id == id)
                });
            }
            DbAction::Refresh | DbAction::RefreshCounts => {
                let id = menu.node.clone();
                self.with_db_tree(conn, cx, |tree, kind| tree.refresh(conn, &id, kind));
            }
            DbAction::OpenDocs => {
                if let Some((coll, partition_key)) = collection {
                    self.open_db_docs(conn, coll, partition_key, cx);
                }
            }
            DbAction::EditConnection => {
                self.open_db_settings(cx);
                self.open_db_conn_form(Some(conn), window, cx);
            }
            // The same save the form sends, with every stored value as it is and the password kept.
            DbAction::EnableAdvanced | DbAction::DisableAdvanced => {
                self.set_db_advanced(project, conn, action == DbAction::EnableAdvanced, cx);
            }
            // Removing is a question, asked in the footer of the connection's own page.
            DbAction::Remove => {
                self.open_db_settings(cx);
                self.open_db_conn_form(Some(conn), window, cx);
                self.detail_ask_delete(cx);
            }
            DbAction::OpenData => {
                if table.is_some() {
                    self.open_db_node_table(conn, &menu.node, cx);
                }
            }
            // Properties: the object tab on Structure. A database, a schema, a view, a sequence or
            // a function opens its object panel's tab, a table its table tab.
            DbAction::Properties => {
                if let Some(object) = object {
                    self.open_db_object_structure(conn, object, cx);
                } else if let Some(table) = &table {
                    self.open_db_node_table(conn, &menu.node, cx);
                    let key = crate::state::db::db_table_key(conn, table);
                    self.db_item_set_facet(&key, ObjectFacet::Structure, cx);
                }
            }
            // Copy DDL: ask for the properties. Their reply puts the DDL on the clipboard.
            DbAction::CopyDdl => {
                if let Some(object) = object {
                    let request = self.ask_db_object_props(project, conn, object);
                    if let Some(open) = self.projects.get_mut(&project) {
                        open.db.ddl_copies.push(request);
                    }
                } else if let Some(table) = table {
                    let request = self.ask_db_table_props(project, conn, table);
                    if let Some(open) = self.projects.get_mut(&project) {
                        open.db.ddl_copies.push(request);
                    }
                }
            }
            DbAction::CopyName => cx.write_to_clipboard(ClipboardItem::new_string(label)),
            DbAction::CopyDbml => self.export_dbml(conn, &menu.node, DbmlSink::Copy, cx),
            DbAction::OpenDbml => self.export_dbml(conn, &menu.node, DbmlSink::Open, cx),
            DbAction::Maintenance(kind) => self.open_db_maintenance(conn, &menu.node, kind, cx),
            DbAction::Copy(direction) => self.open_db_copy(conn, &menu.node, direction, cx),
            DbAction::Backup => self.open_db_utility(conn, &menu.node, UtilityKind::Backup, cx),
            DbAction::Restore => self.open_db_utility(conn, &menu.node, UtilityKind::Restore, cx),
            DbAction::NewDatabase => self.open_db_create(
                conn,
                crate::state::db::object::CreateKind::Database,
                None,
                menu.node.clone(),
                window,
                cx,
            ),
            DbAction::NewSchema => self.open_db_create(
                conn,
                crate::state::db::object::CreateKind::Schema,
                database,
                menu.node.clone(),
                window,
                cx,
            ),
            DbAction::Ext(index) => {
                if let Some(entry) = crate::ext::db_admin::menu_entries().get(index) {
                    let target = crate::ext::db_admin::DbAdminTarget {
                        project: Some(project),
                        conn,
                        label,
                        database,
                        table,
                    };
                    (entry.open)(self, target, window, cx);
                }
            }
            DbAction::Separator => {}
        }
        cx.notify();
    }

    /// Flip a saved connection's advanced switch. It saves through the form's path with the stored
    /// config, agent settings and SSH profile, and `SecretEdit::Keep` so no secret is re-sent. The
    /// open tree is forgotten, as after an edit: the host drops the connection's sessions.
    fn set_db_advanced(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        advanced: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let Some(saved) = db.connection(conn).cloned() else {
            return;
        };
        // `remember` only matters for a typed password, and there is none.
        let remember = !matches!(db.keystore, Some(DbKeystore::Unavailable(_)));
        db.tree.reset(conn);
        self.save_db_connection(
            project,
            Some(conn),
            saved.config,
            SecretEdit::Keep,
            remember,
            saved.agent,
            saved.ssh,
            advanced,
        );
    }

    /// Ask the host for the DBML of a tree node and remember what to do with the answer.
    pub fn export_dbml(
        &mut self,
        conn: DbConnId,
        id: &str,
        sink: DbmlSink,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let Some((label, (database, scope))) = db
            .tree
            .node(conn, id)
            .and_then(|node| Some((node.label.clone(), node.dbml_scope()?)))
        else {
            return;
        };
        let request = DbExportId::generate();
        db.dbml_pending
            .insert(request, (sink, format!("{label}.dbml")));
        self.bus.send(Message::DbExportDbml {
            project_id: project,
            conn,
            request,
            database,
            scope,
        });
    }

    /// A `DbDbmlReady`: copy the text, open it in a new untitled file, or say why not. A reply for
    /// a request this window did not make, or already answered, is dropped.
    pub(super) fn on_db_dbml_ready(
        &mut self,
        project: ProjectId,
        request: DbExportId,
        result: Result<String, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some((sink, name)) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.dbml_pending.remove(&request))
        else {
            return;
        };
        match (result, sink) {
            (Ok(text), DbmlSink::Copy) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.raise_notification(
                    NotificationRequest::info(Family::Kubiq, "DBML copied to the clipboard")
                        .with_category("db-dbml")
                        .quietly(),
                );
            }
            (Ok(text), DbmlSink::Open) => {
                self.open_untitled_named(&name, text, cx);
            }
            (Err(failure), _) => self.raise_notification(
                NotificationRequest::error(
                    Family::Kubiq,
                    format!("DBML export failed \u{2014} {}", failure.message),
                )
                .with_category("db-dbml"),
            ),
        }
        cx.notify();
    }

    // ── A project file opened as SQLite ─────────────────────────────

    /// Open a project file as a SQLite connection — the IDE explorer's double-click on a `.db` /
    /// `.sqlite*` row and its "Open as SQLite". The header is read first, through the file family
    /// with `max_bytes` at the header's length; [`Self::sqlite_header_arrived`] takes it from there.
    pub fn open_as_sqlite(&mut self, rel_path: String, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(root) = self
            .project_snapshot(cx)
            .map(|snap| snap.record.path.clone())
        else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let abs_path = absolute_path(&root, &rel_path);
        open.db.sqlite_open = Some(SqliteOpen::new(rel_path.clone(), abs_path));
        self.bus.send(Message::ReadProjectFile {
            project_id: project,
            rel_path,
            max_bytes: Some(SQLITE_HEADER.len() as u64),
        });
        cx.notify();
    }

    /// A `ProjectFileContents` the SQLite open may be waiting on. Answers whether the arrival was
    /// the header read alone — a prefix no editor tab wants, so the caller does not queue it. A
    /// longer read of the same path is a tab's, and the probe keeps waiting for its own.
    pub(crate) fn sqlite_header_arrived(
        &mut self,
        project: ProjectId,
        rel_path: &str,
        contents: &FileContents,
        cx: &mut Context<Self>,
    ) -> bool {
        let on_screen = self.project(cx) == Some(project);
        let Some(open) = self.projects.get_mut(&project) else {
            return false;
        };
        let Some(probe) = open.db.sqlite_open.as_mut().filter(|probe| {
            probe.stage == SqliteStage::Probing
                && probe.rel_path == rel_path
                && contents.bytes.len() <= SQLITE_HEADER.len()
        }) else {
            return false;
        };
        if !has_sqlite_header(&contents.bytes) {
            open.db.sqlite_open = None;
            self.workbench.file_dialog = Some(FileDialog::Failed {
                title: "Not opened".to_string(),
                message: format!("Not a SQLite database: {rel_path} has no SQLite header"),
            });
        } else if on_screen {
            probe.stage = SqliteStage::Verified;
            self.show_mode(RailMode::DB, cx);
            self.set_rail_mode(RailMode::DB, cx);
            self.settle_sqlite_open(project, cx);
        } else {
            // The window moved to another project while the header was on the wire.
            open.db.sqlite_open = None;
        }
        cx.notify();
        contents.truncated
    }

    /// A `ProjectFileError` for the file being opened as SQLite ends the open, said in a dialog.
    pub(crate) fn sqlite_header_failed(
        &mut self,
        project: ProjectId,
        rel_path: &str,
        error: &FileError,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if !open
            .db
            .sqlite_open
            .as_ref()
            .is_some_and(|probe| probe.stage == SqliteStage::Probing && probe.rel_path == rel_path)
        {
            return;
        }
        open.db.sqlite_open = None;
        self.workbench.file_dialog = Some(FileDialog::Failed {
            title: "Not opened".to_string(),
            message: format!("Reading {rel_path} failed: {}", describe(error)),
        });
        cx.notify();
    }

    /// Take the SQLite open one step on, once the header is verified and whenever the
    /// connection list lands: reveal the file's connection, or save one named after the file.
    pub(super) fn settle_sqlite_open(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        match open.db.sqlite_step() {
            SqliteStep::Wait => {}
            SqliteStep::Create(config) => self.save_db_connection(
                project,
                None,
                *config,
                SecretEdit::Keep,
                false,
                Default::default(),
                None,
                false,
            ),
            SqliteStep::Reveal(conn) => {
                if self.project(cx) == Some(project) {
                    if let Some(db) = self.db_mut(cx) {
                        db.tree.view.cursor = Some(conn.to_string());
                    }
                    self.connect_db(conn, cx);
                    self.reveal_db_cursor(cx);
                }
            }
            SqliteStep::Missing(rel_path) => {
                self.workbench.file_dialog = Some(FileDialog::Failed {
                    title: "Not opened".to_string(),
                    message: format!("Connection not created: {rel_path} is not in the list"),
                });
            }
        }
        cx.notify();
    }

    // ── The keyboard ────────────────────────────────────────────────

    /// Put the keyboard on the tree.
    pub fn focus_db_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.db(cx).and_then(|db| db.tree.view.focus.clone()) {
            window.focus(&focus, cx);
        }
    }

    /// Put the keyboard on the filter field.
    pub fn focus_db_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.db_filter.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Answer a key on the tree. `false` hands it back, so the filter field keeps the keys a field
    /// keeps (`left` and `right` mean a caret there).
    pub fn press_db_key(
        &mut self,
        key: DbKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(db) = self.db_mut(cx) else {
            return false;
        };
        let filtering = db.tree.view.is_filtering();
        match key {
            DbKey::Up | DbKey::Down => {
                db.tree.step(if key == DbKey::Up { -1 } else { 1 });
                self.reveal_db_cursor(cx);
                true
            }
            DbKey::Right => {
                let Some((conn, id, open)) = self.db_cursor(cx) else {
                    return false;
                };
                let expandable = self
                    .db(cx)
                    .and_then(|db| db.tree.node(conn, &id))
                    .is_some_and(|node| node.expandable());
                if expandable && !open && !filtering {
                    self.toggle_db_node(conn, id, cx);
                } else if let Some(db) = self.db_mut(cx) {
                    db.tree.step(1);
                    self.reveal_db_cursor(cx);
                }
                true
            }
            DbKey::Left => {
                let Some((conn, id, open)) = self.db_cursor(cx) else {
                    return false;
                };
                if open && !filtering {
                    self.toggle_db_node(conn, id, cx);
                } else if let Some(db) = self.db_mut(cx) {
                    match db.tree.parent_of_cursor() {
                        Some(parent) => db.tree.view.cursor = Some(parent),
                        None => return false,
                    }
                    self.reveal_db_cursor(cx);
                }
                true
            }
            DbKey::Enter => {
                // From the filter field with nothing chosen yet, Enter takes the first row the
                // query landed on, so a typed name is one key from its table.
                if db.tree.cursor_index().is_none() {
                    db.tree.step(1);
                }
                let Some((conn, id, _)) = self.db_cursor(cx) else {
                    return false;
                };
                let (relation, admin) = self
                    .db(cx)
                    .and_then(|db| db.tree.node(conn, &id))
                    .map_or((false, None), |node| {
                        (node.table_ref().is_some(), node.admin_panel())
                    });
                if let Some(panel) = admin {
                    self.open_db_admin_panel(conn, panel, window, cx);
                    self.reveal_db_cursor(cx);
                    return true;
                }
                match relation {
                    true => self.open_db_node_table(conn, &id, cx),
                    false => self.toggle_db_node(conn, id, cx),
                }
                self.reveal_db_cursor(cx);
                true
            }
            DbKey::Dismiss => {
                if !filtering {
                    return false;
                }
                db.tree.view.filter.clear();
                self.db_filter
                    .update(cx, |state, cx| state.set_value("", window, cx));
                cx.notify();
                true
            }
        }
    }

    /// The connection, node and openness of the row the keyboard is on.
    fn db_cursor(&self, cx: &App) -> Option<(DbConnId, String, bool)> {
        let tree = &self.db(cx)?.tree;
        let id = tree.view.cursor.clone()?;
        let rows = tree.rows();
        let row = rows.iter().find(|row| row.node.id == id)?;
        Some((row.node.conn, id, row.open))
    }

    fn reveal_db_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db(cx) {
            db.tree.view.reveal_index(db.tree.cursor_index());
        }
        cx.notify();
    }

    // ── The password prompt ─────────────────────────────────────────

    /// Send what was typed as the password the connection asked for.
    pub fn submit_db_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(db) = self.db(cx) else {
            return;
        };
        let (Some(prompt), Some(input)) =
            (db.password_prompt.clone(), db.tree.prompt_input.clone())
        else {
            return;
        };
        let typed = input.read(cx).value().to_string();
        if typed.is_empty() {
            return;
        }
        input.update(cx, |state, cx| state.set_value("", window, cx));
        self.send_db_password(project, prompt.conn, typed, prompt.remember, cx);
    }

    /// Take the prompt down without an answer; the connection stays as it was.
    pub fn cancel_db_password(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.password_prompt = None;
        }
        cx.notify();
    }

    /// Flip *Remember* on the prompt. Does nothing when the keystore cannot seal.
    pub fn toggle_db_password_remember(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx)
            && let Some(prompt) = db.password_prompt.as_mut()
            && !matches!(
                db.keystore,
                Some(kubiq_proto::db::DbKeystore::Unavailable(_))
            )
        {
            prompt.remember = !prompt.remember;
        }
        cx.notify();
    }
}
