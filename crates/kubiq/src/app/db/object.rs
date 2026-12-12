//! The object panel's handlers (PostgreSQL advanced mode): opening one from the explorer, its
//! properties arriving, every gesture in its views, and Apply.
//!
//! An edit is never run: it becomes a [`kubiq_db::pg::change::PgChange`] in the panel's batch
//! ([`crate::state::db::object`]). Apply sends the batch as one `DbAdminApply`, in the database
//! [`DbObjectTab::apply_database`] names. A batch with a drop or a revoke asks first. Success clears
//! the batch and reads the object again. A drop that ran closes the panel.

use super::*;
use crate::state::db::object::{
    DbObjectTab, ObjectField, ObjectFlag, ObjectReply, ObjectView, db_object_key, is_inside,
    object_ref,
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
            .is_some_and(|conn| conn.is_advanced())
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
                .push(PanelEdit::Open(PanelKind::DbObject(key.clone())));
            self.db_object_reload(&key, cx);
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbObject(key)));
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
                    Some((object, view)) if object != before && on_screen => {
                        self.refresh_db_tree_around(conn, &before, cx);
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
                            .push(PanelEdit::Close(PanelKind::DbObject(key)));
                    }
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

    /// Close the object panels of one connection.
    pub(super) fn close_db_objects_of(&mut self, project: ProjectId, conn: DbConnId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        for tab in open.db.objects.iter().filter(|tab| tab.conn == conn) {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbObject(tab.key.clone())));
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
        let request = self.apply_db_admin(project, conn, database, changes);
        if let Some(tab) = self.db_object_mut(key, cx) {
            tab.admin_request = Some(request);
            tab.batch_error = None;
            tab.busy_hint = false;
        }
        cx.notify();
    }
}
