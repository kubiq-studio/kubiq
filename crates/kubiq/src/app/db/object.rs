//! The object panel's handlers (PostgreSQL advanced mode): opening one from the explorer, its
//! properties arriving, every gesture in its views, and Apply.
//!
//! An edit is never run: it becomes a [`kubiq_db::pg::change::PgChange`] in the panel's batch
//! ([`crate::state::db::object`]). Apply sends the batch as one `DbAdminApply`, in the database
//! [`DbObjectTab::apply_database`] names. A batch with a drop or a revoke asks first. Success clears
//! the batch and reads the object again. A drop that ran closes the panel.

use super::*;
use crate::state::db::object::{
    CreateKind, DbCreatePrompt, DbObjectTab, ObjectField, ObjectFlag, ObjectReply, ObjectView,
    db_object_key, is_inside, moved_inside, moved_table, moves_container, object_ref, table_inside,
};
use crate::state::settings::Status;
use crate::ui::db::object::ObjectWidgets;
use gpui::{App, Window};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use kubiq_db::pg::objects::{PgObjectProps, PgObjectRef};
use kubiq_proto::db::DbEditFailure;

impl AppState {
    pub(super) fn db_object(&self, key: &str, cx: &App) -> Option<&DbObjectTab> {
        self.db(cx)?.object_tab(key)
    }

    pub(super) fn db_object_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbObjectTab> {
        self.db_mut(cx)?.object_tab_mut(key)
    }

    /// Whether the panel's connection is in the advanced mode.
    pub(crate) fn db_object_advanced(&self, key: &str, cx: &App) -> bool {
        let Some(db) = self.db(cx) else {
            return false;
        };
        db.object_tab(key)
            .and_then(|tab| db.connection(tab.conn))
            .is_some_and(|conn| conn.serves(kubiq_proto::db::AdminFeature::ObjectProps))
    }

    /// Ask the host for one object's properties. Answered with `DbObjectPropsResult`.
    pub fn ask_db_object_props(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        object: PgObjectRef,
    ) -> DbQueryId {
        let request = DbQueryId::generate();
        self.bus.send(Message::DbObjectProps {
            project_id: project,
            conn,
            request,
            object,
        });
        request
    }

    /// Open an object's panel, or bring forward the one already open.
    pub fn open_db_object(&mut self, conn: DbConnId, object: PgObjectRef, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let key = db_object_key(conn, &object);
        if db.object_tab(&key).is_none() {
            db.objects.push(DbObjectTab::new(conn, object));
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::DbItem(key.clone())));
            self.db_object_reload(&key, cx);
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbItem(key)));
        cx.notify();
    }

    /// Read the object again: on open, on Refresh and after Apply.
    pub(crate) fn db_object_reload(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some((conn, object)) = self
            .db_object(key, cx)
            .map(|tab| (tab.conn, tab.object.clone()))
        else {
            return;
        };
        let request = self.ask_db_object_props(project, conn, object);
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.request = Some(request);
        }
        cx.notify();
    }

    /// A `DbObjectPropsResult`: for the explorer's Copy DDL, or for a panel.
    pub(super) fn on_db_object_props(
        &mut self,
        project: ProjectId,
        request: DbQueryId,
        result: Result<Box<PgObjectProps>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if let Some(at) = open.db.ddl_copies.iter().position(|r| *r == request) {
            open.db.ddl_copies.remove(at);
            match result {
                Ok(props) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(props.ddl));
                    self.toast(Status::Ok, "DDL copied.", cx);
                }
                Err(failure) => self.toast(
                    Status::Error,
                    &format!(
                        "Copy DDL failed: {}",
                        crate::state::db::table::describe_failure(&failure)
                    ),
                    cx,
                ),
            }
            return;
        }
        if let Some(tab) = open
            .db
            .objects
            .iter_mut()
            .find(|tab| tab.request == Some(request))
            && tab.accept(request, result)
        {
            cx.notify();
        }
    }

    /// Whether a `DbAdminApply` was sent by an object panel.
    pub(super) fn db_object_owns(&self, project: ProjectId, request: DbQueryId) -> bool {
        self.projects.get(&project).is_some_and(|open| {
            open.db
                .objects
                .iter()
                .any(|tab| tab.admin_request == Some(request))
        })
    }

    /// A `DbAdminApplied` for an object panel.
    pub(super) fn on_db_object_applied(
        &mut self,
        project: ProjectId,
        request: DbQueryId,
        result: Result<u32, DbEditFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.projects.get_mut(&project).and_then(|open| {
            open.db
                .objects
                .iter_mut()
                .find(|tab| tab.admin_request == Some(request))
        }) else {
            return;
        };
        let key = tab.key.clone();
        let (conn, before) = (tab.conn, tab.object.clone());
        match tab.accept_admin(request, result) {
            Some(ObjectReply::Applied(n)) => {
                self.toast(
                    Status::Ok,
                    &format!("Applied {n} change{}.", if n == 1 { "" } else { "s" }),
                    cx,
                );
                let after = self
                    .projects
                    .get(&project)
                    .and_then(|open| open.db.object_tab(&key))
                    .map(|tab| (tab.object.clone(), tab.view));
                let on_screen = self.project(cx) == Some(project);
                match after {
                    // A rename opens the panel again under the new name, so its key names it.
                    Some((object, view)) if object != before => {
                        // the panels and the table tabs inside a renamed database or schema open
                        // again under the new name too. Apply refused while one held work.
                        let (inner, tables): (Vec<(String, PgObjectRef, ObjectView)>, Vec<_>) =
                            self.projects
                                .get(&project)
                                .map(|open| {
                                    let inner = open
                                        .db
                                        .objects
                                        .iter()
                                        .filter(|tab| tab.conn == conn)
                                        .filter_map(|tab| {
                                            moved_inside(&tab.object, &before, &object)
                                                .map(|moved| (tab.key.clone(), moved, tab.view))
                                        })
                                        .collect();
                                    let tables = open
                                        .db
                                        .tables
                                        .iter()
                                        .filter(|tab| tab.conn == conn)
                                        .filter_map(|tab| {
                                            moved_table(&tab.table, &before, &object)
                                                .map(|moved| (tab.key.clone(), moved, tab.view))
                                        })
                                        .collect();
                                    (inner, tables)
                                })
                                .unwrap_or_default();
                        if !on_screen {
                            // a project off screen opens no panel: they close, and the explorer
                            // opens them again under the new names
                            let keys = inner
                                .iter()
                                .map(|(k, ..)| k)
                                .chain(tables.iter().map(|(k, ..)| k));
                            for k in keys.cloned().collect::<Vec<_>>() {
                                self.discard_db_tab(project, &k, cx);
                            }
                            self.discard_db_tab(project, &key, cx);
                            return;
                        }
                        self.refresh_db_tree_around(conn, &before, cx);
                        for (table_key, moved, table_view) in tables {
                            self.discard_db_tab(project, &table_key, cx);
                            self.open_db_table(conn, moved.clone(), cx);
                            let moved_key = crate::state::db::db_table_key(conn, &moved);
                            if let Some(tab) = self.db_tab_mut(&moved_key, cx) {
                                tab.view = table_view;
                            }
                        }
                        for (inner_key, moved, inner_view) in inner {
                            self.discard_db_tab(project, &inner_key, cx);
                            let moved_key = db_object_key(conn, &moved);
                            self.open_db_object(conn, moved, cx);
                            if let Some(tab) = self.db_object_mut(&moved_key, cx) {
                                tab.view = inner_view;
                            }
                        }
                        self.discard_db_tab(project, &key, cx);
                        let new_key = db_object_key(conn, &object);
                        self.open_db_object(conn, object, cx);
                        if let Some(tab) = self.db_object_mut(&new_key, cx) {
                            tab.view = view;
                        }
                    }
                    _ => self.db_object_reload(&key, cx),
                }
            }
            Some(ObjectReply::Dropped) => {
                self.toast(Status::Ok, "Dropped.", cx);
                // the panel closes, and so do the panels of the objects inside what was dropped
                if let Some(open) = self.projects.get_mut(&project) {
                    let gone: Vec<String> = open
                        .db
                        .objects
                        .iter()
                        .filter(|tab| {
                            tab.key == key || (tab.conn == conn && is_inside(&tab.object, &before))
                        })
                        .map(|tab| tab.key.clone())
                        .collect();
                    open.db.objects.retain(|tab| !gone.contains(&tab.key));
                    for key in gone {
                        self.pending_panels
                            .push(PanelEdit::Close(PanelKind::DbItem(key)));
                    }
                }
                // the table tabs inside close too, their sessions with them
                let tables: Vec<String> = self
                    .projects
                    .get(&project)
                    .map(|open| {
                        open.db
                            .tables
                            .iter()
                            .filter(|tab| tab.conn == conn && table_inside(&tab.table, &before))
                            .map(|tab| tab.key.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                for table in tables {
                    self.discard_db_tab(project, &table, cx);
                }
                if self.project(cx) == Some(project) {
                    self.refresh_db_tree_around(conn, &before, cx);
                }
                cx.notify();
            }
            Some(ObjectReply::Failed) => cx.notify(),
            None => {}
        }
    }

    /// Fetch again the explorer node that lists `object`, so a rename or a drop shows there.
    fn refresh_db_tree_around(
        &mut self,
        conn: DbConnId,
        object: &PgObjectRef,
        cx: &mut Context<Self>,
    ) {
        self.with_db_tree(conn, cx, |tree, kind| {
            tree.refresh_parent(conn, kind, |node| object_ref(node).as_ref() == Some(object))
        });
    }

    /// The first panel inside the database or schema `outer` that a rename or a drop of `outer`
    /// would lose work in: an object panel or a table tab with a pending batch, pending row edits,
    /// or an apply in flight. Named as the user reads it.
    fn db_container_blocker(
        &self,
        project: ProjectId,
        conn: DbConnId,
        outer: &PgObjectRef,
    ) -> Option<String> {
        let db = &self.projects.get(&project)?.db;
        let object = db
            .objects
            .iter()
            .filter(|tab| tab.conn == conn && is_inside(&tab.object, outer))
            .find(|tab| !tab.batch.is_empty() || tab.applying())
            .map(|tab| {
                format!(
                    "the panel of {} {}",
                    tab.object.kind_word(),
                    tab.object.label()
                )
            });
        object.or_else(|| {
            db.tables
                .iter()
                .filter(|tab| tab.conn == conn && table_inside(&tab.table, outer))
                .find(|tab| tab.close_blocked() || tab.applying || tab.batch_applying())
                .map(|tab| {
                    let schema = tab
                        .table
                        .schema
                        .as_deref()
                        .map(|s| format!("{s}."))
                        .unwrap_or_default();
                    format!("the table tab {schema}{}", tab.table.name)
                })
        })
    }

    /// Close the object panels of one connection.
    pub(super) fn close_db_objects_of(&mut self, project: ProjectId, conn: DbConnId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        for tab in open.db.objects.iter().filter(|tab| tab.conn == conn) {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbItem(tab.key.clone())));
        }
        open.db.objects.retain(|tab| tab.conn != conn);
    }

    // ── Widgets ─────────────────────────────────────────────────────

    /// Build the text fields of every object panel that is due: new, or read again.
    pub(super) fn build_db_object_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let due: Vec<String> = self
            .db(cx)
            .map(|db| {
                db.objects
                    .iter()
                    .filter(|tab| tab.refill && tab.read().is_some())
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in due {
            self.refill_db_object(&key, window, cx);
        }
    }

    /// Build the text fields from the object as it will be.
    fn refill_db_object(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.db_object_mut(key, cx) else {
            return;
        };
        tab.refill = false;
        let mut fields = vec![ObjectField::Name, ObjectField::Comment];
        fields.extend(tab.extra_fields());
        let values: Vec<(ObjectField, String)> = fields
            .into_iter()
            .map(|field| (field, tab.field_value(field)))
            .collect();
        let definition_text = tab
            .definition_editable()
            .then(|| tab.field_value(ObjectField::Definition));
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        let definition = definition_text.map(|text| {
            let area = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(8, 40)
                    .default_value(text)
            });
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                &area,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.db_object_text(&tab_key, ObjectField::Definition, text, cx);
                    }
                },
            ));
            area
        });
        for (field, value) in values {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.db_object_text(&tab_key, field, text, cx);
                    }
                },
            ));
            inputs.push((field, input));
        }
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.widgets = Some(Box::new(ObjectWidgets {
                inputs,
                definition,
                _subscriptions: subscriptions,
            }));
        }
        cx.notify();
    }

    // ── The edits ───────────────────────────────────────────────────

    /// Run `f` on the panel, unless the batch is running or the mode is off.
    fn db_object_edit(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut DbObjectTab),
    ) {
        if !self.db_object_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_object_mut(key, cx) else {
            return;
        };
        if tab.applying() {
            return;
        }
        f(tab);
        cx.notify();
    }

    fn db_object_text(
        &mut self,
        key: &str,
        field: ObjectField,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.edit_text(field, &text));
    }

    pub(crate) fn db_object_set_view(
        &mut self,
        key: &str,
        view: ObjectView,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.view = view;
            cx.notify();
        }
    }

    pub(crate) fn db_object_toggle_flag(
        &mut self,
        key: &str,
        flag: ObjectFlag,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.toggle_flag(flag));
    }

    pub(crate) fn db_object_toggle_owner_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.owner_menu = !tab.owner_menu;
            cx.notify();
        }
    }

    pub(crate) fn db_object_close_menus(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.owner_menu = false;
            tab.grantee_menu = false;
            tab.tablespace_menu = false;
            tab.type_menu = false;
            cx.notify();
        }
    }

    pub(crate) fn db_object_set_owner(&mut self, key: &str, owner: String, cx: &mut Context<Self>) {
        self.db_object_edit(key, cx, |tab| tab.set_owner(owner));
        self.db_object_close_menus(key, cx);
    }

    pub(crate) fn db_object_toggle_grantee_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.grantee_menu = !tab.grantee_menu;
            cx.notify();
        }
    }

    pub(crate) fn db_object_add_grantee(
        &mut self,
        key: &str,
        grantee: String,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.add_grantee(grantee));
    }

    pub(crate) fn db_object_toggle_privilege(
        &mut self,
        key: &str,
        grantee: &str,
        privilege: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.toggle_privilege(grantee, privilege));
    }

    pub(crate) fn db_object_toggle_refresh(
        &mut self,
        key: &str,
        concurrently: bool,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.toggle_refresh(concurrently));
    }

    pub(crate) fn db_object_toggle_drop(&mut self, key: &str, cx: &mut Context<Self>) {
        self.db_object_edit(key, cx, |tab| tab.toggle_drop());
    }

    /// The failure said other sessions use the database: open the connection's Activity panel.
    pub(crate) fn db_object_open_activity(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(conn) = self.db_object(key, cx).map(|tab| tab.conn) {
            self.open_db_activity(conn, cx);
        }
    }

    pub(crate) fn db_object_toggle_drop_option(&mut self, key: &str, cx: &mut Context<Self>) {
        self.db_object_edit(key, cx, |tab| tab.toggle_drop_option());
    }

    pub(crate) fn db_object_toggle_tablespace_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.tablespace_menu = !tab.tablespace_menu;
            cx.notify();
        }
    }

    pub(crate) fn db_object_set_tablespace(
        &mut self,
        key: &str,
        tablespace: String,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.set_tablespace(tablespace));
    }

    pub(crate) fn db_object_toggle_type_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.type_menu = !tab.type_menu;
            cx.notify();
        }
    }

    pub(crate) fn db_object_set_sequence_type(
        &mut self,
        key: &str,
        data_type: String,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.set_sequence_type(data_type));
    }

    pub(crate) fn db_object_toggle_grant_option(
        &mut self,
        key: &str,
        grantee: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_object_edit(key, cx, |tab| tab.toggle_grant_option(grantee));
    }

    /// *Terminate the sessions*: read the other sessions on the busy database, then ask.
    pub(crate) fn db_object_terminate(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_object_mut(key, cx) else {
            return;
        };
        let Some(database) = tab.busy_database().map(str::to_string) else {
            return;
        };
        let request = DbQueryId::generate();
        tab.terminate_request = Some(request);
        let conn = tab.conn;
        self.bus.send(Message::DbActivity {
            project_id: project,
            conn,
            request,
            database: Some(database),
            top: None,
        });
        cx.notify();
    }

    /// Whether a `DbActivityResult` answers an object panel's *Terminate the sessions*.
    pub(super) fn db_object_terminate_owns(&self, project: ProjectId, request: DbQueryId) -> bool {
        self.projects.get(&project).is_some_and(|open| {
            open.db
                .objects
                .iter()
                .any(|tab| tab.terminate_request == Some(request))
        })
    }

    pub(super) fn on_db_object_terminate_read(
        &mut self,
        project: ProjectId,
        request: DbQueryId,
        result: Result<Box<kubiq_db::pg::activity::PgActivity>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.projects.get_mut(&project).and_then(|open| {
            open.db
                .objects
                .iter_mut()
                .find(|tab| tab.terminate_request == Some(request))
        }) {
            tab.accept_terminate_read(request, result);
            cx.notify();
        }
    }

    /// The answer to the *Terminate the sessions* confirm. Yes ends each session the read
    /// listed, through the Activity panel's guarded signal: a pid that names another session
    /// by now is left alone.
    pub(crate) fn db_object_terminate_confirm(
        &mut self,
        key: &str,
        yes: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_object_mut(key, cx) else {
            return;
        };
        let Some(targets) = tab.terminate_targets.take() else {
            return;
        };
        let conn = tab.conn;
        let database = tab.busy_database().map(str::to_string);
        if yes {
            tab.busy_hint = false;
            tab.batch_error = None;
            let n = targets.len();
            for (pid, backend_start) in targets {
                self.bus.send(Message::DbSignalBackend {
                    project_id: project,
                    conn,
                    request: DbQueryId::generate(),
                    pid,
                    terminate: true,
                    backend_start,
                    database: database.clone(),
                });
            }
            self.toast(
                Status::Ok,
                &format!(
                    "Asked the server to end {n} session{}. Apply again.",
                    if n == 1 { "" } else { "s" }
                ),
                cx,
            );
        }
        cx.notify();
    }

    // ── The pending strip ───────────────────────────────────────────

    pub(crate) fn db_object_discard(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx)
            && !tab.applying()
        {
            tab.batch.clear();
            tab.batch_error = None;
            tab.busy_hint = false;
            tab.invalid.clear();
            tab.added_grantees.clear();
            tab.refill = true;
            cx.notify();
        }
    }

    pub(crate) fn db_object_remove(&mut self, key: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_object_mut(key, cx)
            && !tab.applying()
        {
            tab.batch.remove(index);
            tab.batch_error = None;
            tab.refill = true;
            cx.notify();
        }
    }

    pub(crate) fn db_object_copy_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sql) = self
            .db_object(key, cx)
            .filter(|tab| !tab.batch.is_empty())
            .map(|tab| tab.batch.preview_sql())
        else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql));
        self.toast(Status::Ok, "SQL copied.", cx);
    }

    pub(crate) fn db_object_copy_ddl(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(ddl) = self
            .db_object(key, cx)
            .and_then(|tab| tab.read())
            .map(|props| props.ddl.clone())
        else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(ddl));
        self.toast(Status::Ok, "DDL copied.", cx);
    }

    /// Open the batch's SQL, or with no batch the object's DDL, in a new SQL tab.
    pub(crate) fn db_object_to_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((conn, database, sql)) = self.db_object(key, cx).and_then(|tab| {
            let sql = if tab.batch.is_empty() {
                tab.read()?.ddl.clone()
            } else {
                tab.batch.preview_sql()
            };
            Some((tab.conn, tab.apply_database(), sql))
        }) else {
            return;
        };
        self.open_db_sql_text(conn, database, sql, cx);
    }

    /// Apply: send the batch. A batch with a drop or a revoke asks first.
    pub(crate) fn db_object_apply(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.db_object_mut(key, cx) else {
            return;
        };
        if tab.batch.is_empty() || tab.applying() {
            return;
        }
        if !tab.batch.destructive_targets().is_empty() {
            tab.confirm_apply = true;
            cx.notify();
            return;
        }
        self.db_object_send(key, cx);
    }

    pub(crate) fn db_object_confirm(&mut self, key: &str, yes: bool, cx: &mut Context<Self>) {
        let mut applying = false;
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.confirm_apply = false;
            applying = tab.applying();
        }
        if yes && !applying {
            self.db_object_send(key, cx);
        }
        cx.notify();
    }

    fn db_object_send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if !self.db_object_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_object(key, cx) else {
            return;
        };
        if tab.applying() || tab.batch.is_empty() {
            return;
        }
        if let Some(error) = tab.batch.render_error() {
            if let Some(tab) = self.db_object_mut(key, cx) {
                tab.batch_error = Some(format!("Cannot apply: {error}"));
            }
            cx.notify();
            return;
        }
        let (conn, database, changes) = (tab.conn, tab.apply_database(), tab.batch.batch());
        if moves_container(&changes)
            && let Some(blocker) = self.db_container_blocker(project, conn, &tab.object)
        {
            if let Some(tab) = self.db_object_mut(key, cx) {
                tab.batch_error = Some(format!(
                    "Cannot apply: {blocker} has changes that are pending or running. Apply or \
                     discard them first, then apply again."
                ));
            }
            cx.notify();
            return;
        }
        let changes = kubiq_proto::db::AdminBatch::Pg(changes);
        let request = self.apply_db_admin(project, conn, database, changes);
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.admin_request = Some(request);
            tab.batch_error = None;
            tab.busy_hint = false;
        }
        cx.notify();
    }

    // ── New database, New schema ────────────────────────────────────

    /// The explorer's *New database…* or *New schema…*: ask for the name.
    pub(super) fn open_db_create(
        &mut self,
        conn: DbConnId,
        kind: CreateKind,
        database: Option<String>,
        node: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => this.confirm_db_create(cx),
                    // the statement in the note follows the text
                    _ => cx.notify(),
                },
            );
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        if let Some(db) = self.db_mut(cx) {
            db.create = Some(DbCreatePrompt {
                conn,
                kind,
                database,
                node,
                input,
                request: None,
                error: None,
                _subscription: subscription,
            });
        }
        cx.notify();
    }

    pub(crate) fn close_db_create(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.create = None;
        }
        cx.notify();
    }

    /// Create: send the one change. The question stays up until the reply.
    pub(crate) fn confirm_db_create(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(prompt) = self.db(cx).and_then(|db| db.create.as_ref()) else {
            return;
        };
        if prompt.request.is_some() {
            return;
        }
        let name = prompt.input.read(cx).value().to_string();
        let Some((change, database, _)) = prompt.plan(&name) else {
            return;
        };
        let conn = prompt.conn;
        let changes = kubiq_proto::db::AdminBatch::Pg(vec![change]);
        let request = self.apply_db_admin(project, conn, database, changes);
        if let Some(prompt) = self.db_mut(cx).and_then(|db| db.create.as_mut()) {
            prompt.request = Some(request);
            prompt.error = None;
        }
        cx.notify();
    }

    /// Whether a `DbAdminApplied` answers the create question.
    pub(super) fn db_create_owns(&self, project: ProjectId, request: DbQueryId) -> bool {
        self.projects
            .get(&project)
            .and_then(|open| open.db.create.as_ref())
            .is_some_and(|prompt| prompt.request == Some(request))
    }

    /// The create ran: fetch the explorer row again and open the new object's panel. A failure
    /// stays in the question.
    pub(super) fn on_db_create_applied(
        &mut self,
        project: ProjectId,
        result: Result<u32, DbEditFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.create.as_mut())
        else {
            return;
        };
        prompt.request = None;
        if let Err(failure) = result {
            prompt.error = Some(
                crate::state::db::changes::batch_failure(&failure)
                    .unwrap_or_else(|| crate::state::db::table::describe_failure(&failure.failure)),
            );
            cx.notify();
            return;
        }
        let name = prompt.input.read(cx).value().to_string();
        let (conn, kind, node) = (prompt.conn, prompt.kind, prompt.node.clone());
        let object = prompt.plan(&name).map(|(_, _, object)| object);
        if let Some(open) = self.projects.get_mut(&project) {
            open.db.create = None;
        }
        if self.project(cx) != Some(project) {
            return;
        }
        self.toast(Status::Ok, "Created.", cx);
        let refresh = match kind {
            CreateKind::Database => self
                .db(cx)
                .and_then(|db| db.tree.root(conn))
                .map(|root| root.id.clone()),
            CreateKind::Schema => Some(node),
        };
        if let Some(id) = refresh {
            self.with_db_tree(conn, cx, |tree, kind| tree.refresh(conn, &id, kind));
        }
        if let Some(object) = object {
            self.open_db_object(conn, object, cx);
        }
        cx.notify();
    }
}
