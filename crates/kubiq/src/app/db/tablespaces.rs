//! The Tablespaces panel's handlers (PostgreSQL advanced mode): opening it, the list arriving,
//! every gesture in the list and the detail, the New tablespace dialog, and Apply.
//!
//! An edit is never run: it becomes a [`PgChange`] in the panel's batch
//! ([`crate::state::db::tablespaces`]). Apply sends the batch as one `DbAdminApply` with no
//! database (tablespaces belong to the cluster). A batch with a drop asks first. Success clears the
//! batch and reads the list again.
//!
//! The admin panels' shared upkeep is here too: what a connection leaving the list or the
//! advanced mode does to the Tablespaces and Settings panels ([`AppState::prune_db_admin_panels`]).

use super::*;
use crate::state::db::changes::ChangeBatch;
use crate::state::db::roles::RolesReply;
use crate::state::db::tablespaces::{
    self as spaces, DbTablespacesTab, TablespaceDialog, TablespaceEntry, db_tablespaces_from_key,
    db_tablespaces_key,
};
use crate::state::db::tree::AdminPanel;
use crate::state::db::{DbSettingsTab, db_settings_from_key};
use crate::state::settings::Status;
use crate::ui::db::tablespaces::{SpaceInputs, TablespacesWidgets};
use gpui::{App, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::pg::PgTablespaces;
use kubiq_db::pg::change::PgChange;
use kubiq_proto::db::DbEditFailure;

/// A text field of the detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpaceField {
    Name,
    Comment,
}

impl AppState {
    pub(super) fn db_spaces(&self, key: &str, cx: &App) -> Option<&DbTablespacesTab> {
        self.db(cx)?.tablespaces_tab(key)
    }

    pub(super) fn db_spaces_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbTablespacesTab> {
        self.db_mut(cx)?.tablespaces_tab_mut(key)
    }

    /// Whether the panel's connection is in the advanced mode.
    pub(crate) fn db_spaces_advanced(&self, key: &str, cx: &App) -> bool {
        let Some(db) = self.db(cx) else {
            return false;
        };
        db.tablespaces_tab(key)
            .and_then(|tab| db.connection(tab.conn))
            .is_some_and(|conn| conn.serves(kubiq_proto::db::AdminFeature::Tablespaces))
    }

    /// Open a connection's Tablespaces panel, or bring forward the one already open.
    pub fn open_db_tablespaces(&mut self, conn: DbConnId, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let key = db_tablespaces_key(conn);
        if db.tablespaces_tab(&key).is_none() {
            db.tablespaces.push(DbTablespacesTab::new(conn));
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::DbTablespaces(key.clone())));
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbTablespaces(key)));
        cx.notify();
    }

    /// Read the tablespaces again: on open and on Refresh.
    pub(crate) fn db_spaces_reload(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.db_spaces_reload_in(project, key, cx);
        }
    }

    fn db_spaces_reload_in(&mut self, project: ProjectId, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.tablespaces_tab_mut(key))
        else {
            return;
        };
        let request = DbQueryId::generate();
        tab.request = Some(request);
        tab.requested = true;
        let conn = tab.conn;
        self.bus.send(Message::DbTablespaces {
            project_id: project,
            conn,
            request,
        });
        cx.notify();
    }

    /// A `DbTablespacesResult`. The explorer's row shows the count.
    pub(super) fn on_db_tablespaces_result(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        request: DbQueryId,
        result: Result<PgTablespaces, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let count = result.as_ref().ok().map(|list| list.tablespaces.len());
        let Some(tab) = open.db.tablespaces_tab_mut(&db_tablespaces_key(conn)) else {
            return;
        };
        if !tab.accept(request, result) {
            return;
        }
        if let Some(count) = count {
            open.db
                .tree
                .set_admin_count(conn, AdminPanel::Tablespaces, count);
        }
        cx.notify();
    }

    /// Whether a `DbAdminApply` was sent by a Tablespaces panel.
    pub(super) fn db_spaces_owns(&self, project: ProjectId, request: DbQueryId) -> bool {
        self.projects.get(&project).is_some_and(|open| {
            open.db
                .tablespaces
                .iter()
                .any(|tab| tab.admin_request == Some(request))
        })
    }

    /// A `DbAdminApplied` for a Tablespaces panel. Success: the batch goes and the list is read
    /// again.
    pub(super) fn on_db_spaces_applied(
        &mut self,
        project: ProjectId,
        request: DbQueryId,
        result: Result<u32, DbEditFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.projects.get_mut(&project).and_then(|open| {
            open.db
                .tablespaces
                .iter_mut()
                .find(|tab| tab.admin_request == Some(request))
        }) else {
            return;
        };
        let key = tab.key.clone();
        match tab.accept_admin(request, result) {
            Some(RolesReply::Applied(n)) => {
                self.toast(
                    Status::Ok,
                    &format!("Applied {n} change{}.", if n == 1 { "" } else { "s" }),
                    cx,
                );
                self.db_spaces_reload_in(project, &key, cx);
            }
            Some(RolesReply::Failed) => cx.notify(),
            None => {}
        }
    }

    // ── Shared upkeep of the Tablespaces and Settings panels ────────

    /// The connections the list holds changed: a panel whose connection is gone closes, and so
    /// does one whose connection left the advanced mode, unless it holds pending changes.
    pub(super) fn prune_db_admin_panels(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let advanced = |conn: DbConnId, feature: kubiq_proto::db::AdminFeature| {
            open.db.connection(conn).is_some_and(|c| c.serves(feature))
        };
        let gone_conn = |conn: DbConnId| open.db.connection(conn).is_none();
        let spaces: Vec<String> = open
            .db
            .tablespaces
            .iter()
            .filter(|tab| {
                gone_conn(tab.conn)
                    || (!advanced(tab.conn, kubiq_proto::db::AdminFeature::Tablespaces)
                        && tab.batch.is_empty())
            })
            .map(|tab| tab.key.clone())
            .collect();
        let settings: Vec<String> = open
            .db
            .settings
            .iter()
            .filter(|tab| !advanced(tab.conn, kubiq_proto::db::AdminFeature::Settings))
            .map(|tab| tab.key.clone())
            .collect();
        open.db.tablespaces.retain(|tab| !spaces.contains(&tab.key));
        open.db.settings.retain(|tab| !settings.contains(&tab.key));
        for key in spaces {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbTablespaces(key)));
        }
        for key in settings {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbSettings(key)));
        }
    }

    /// Close the Tablespaces and Settings panels of one connection.
    pub(super) fn close_db_admin_panels_of(&mut self, project: ProjectId, conn: DbConnId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        for tab in open.db.tablespaces.iter().filter(|tab| tab.conn == conn) {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbTablespaces(tab.key.clone())));
        }
        for tab in open.db.settings.iter().filter(|tab| tab.conn == conn) {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbSettings(tab.key.clone())));
        }
        open.db.tablespaces.retain(|tab| tab.conn != conn);
        open.db.settings.retain(|tab| tab.conn != conn);
    }

    /// A saved layout names Tablespaces or Settings panels this process has no state for: give
    /// each its state once the connection list is known.
    pub(super) fn restore_db_admin_panels(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.db.loaded {
            return;
        }
        let advanced = |feature: kubiq_proto::db::AdminFeature| {
            move |conn: &DbConnId| open.db.connection(*conn).is_some_and(|c| c.serves(feature))
        };
        let mut spaces = Vec::new();
        let mut settings = Vec::new();
        for kind in self.panels.keys() {
            match kind {
                PanelKind::DbTablespaces(key) if open.db.tablespaces_tab(key).is_none() => spaces
                    .extend(
                        db_tablespaces_from_key(key)
                            .filter(advanced(kubiq_proto::db::AdminFeature::Tablespaces)),
                    ),
                PanelKind::DbSettings(key) if open.db.settings_tab(key).is_none() => settings
                    .extend(
                        db_settings_from_key(key)
                            .filter(advanced(kubiq_proto::db::AdminFeature::Settings)),
                    ),
                _ => {}
            }
        }
        if let Some(open) = self.projects.get_mut(&project) {
            open.db
                .tablespaces
                .extend(spaces.into_iter().map(DbTablespacesTab::new));
            open.db
                .settings
                .extend(settings.into_iter().map(DbSettingsTab::new));
        }
    }

    // ── Widgets ─────────────────────────────────────────────────────

    /// Build what the Tablespaces panels need a `Window` for, ask for every list not asked yet,
    /// and fill the detail again where it is due.
    pub(super) fn build_db_spaces_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.restore_db_admin_panels(project);
        let Some(db) = self.projects.get(&project).map(|open| &open.db) else {
            return;
        };
        let unbuilt: Vec<String> = db
            .tablespaces
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| tab.key.clone())
            .collect();
        let due: Vec<String> = db
            .tablespaces
            .iter()
            .filter(|tab| !tab.requested && db.loaded && db.connection(tab.conn).is_some())
            .map(|tab| tab.key.clone())
            .collect();
        for key in unbuilt {
            let filter =
                cx.new(|cx| InputState::new(window, cx).placeholder("Filter tablespaces…"));
            let tab_key = key.clone();
            let subscription = cx.subscribe_in(
                &filter,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        if let Some(tab) = this.db_spaces_mut(&tab_key, cx) {
                            tab.filter = text;
                            cx.notify();
                        }
                    }
                },
            );
            if let Some(tab) = self.db_spaces_mut(&key, cx) {
                tab.widgets = Some(Box::new(TablespacesWidgets {
                    filter,
                    detail: None,
                    dialog: Vec::new(),
                    _subscriptions: vec![subscription],
                }));
            }
        }
        for key in due {
            self.db_spaces_reload(&key, cx);
        }
        let stale: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.db
                    .tablespaces
                    .iter()
                    .filter(|tab| tab.refill && tab.widgets.is_some())
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in stale {
            self.refill_db_space(&key, window, cx);
        }
    }

    /// Build the detail's fields from the selected tablespace as it will be.
    fn refill_db_space(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.db_spaces_mut(key, cx) else {
            return;
        };
        tab.refill = false;
        let Some(entry) = tab.selected_entry() else {
            if let Some(widgets) = TablespacesWidgets::of_mut(tab) {
                widgets.detail = None;
            }
            cx.notify();
            return;
        };
        let values = [
            (SpaceField::Name, spaces::name_view(&tab.batch, &entry)),
            (
                SpaceField::Comment,
                spaces::comment_view(&tab.batch, &entry).unwrap_or_default(),
            ),
        ];
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for (field, value) in values {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.db_spaces_text(&tab_key, field, text, cx);
                    }
                },
            ));
            inputs.push(input);
        }
        let mut it = inputs.into_iter();
        let mut next = || it.next().expect("two fields");
        let detail = SpaceInputs {
            space: entry.space.name.clone(),
            name: next(),
            comment: next(),
            _subscriptions: subscriptions,
        };
        if let Some(widgets) = self
            .db_spaces_mut(key, cx)
            .and_then(|tab| TablespacesWidgets::of_mut(tab))
        {
            widgets.detail = Some(detail);
        }
        cx.notify();
    }

    // ── The list and the edits ──────────────────────────────────────

    pub(crate) fn db_spaces_select(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.selected = Some(name.to_string());
            tab.owner_menu = false;
            tab.refill = true;
            cx.notify();
        }
    }

    /// Run `f` on the batch with the selected tablespace, unless the batch is running. A built-in
    /// tablespace is not edited.
    fn db_spaces_edit(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ChangeBatch, &TablespaceEntry),
    ) {
        if !self.db_spaces_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_spaces_mut(key, cx) else {
            return;
        };
        if tab.applying() {
            return;
        }
        let Some(entry) = tab.selected_entry() else {
            return;
        };
        if entry.space.builtin {
            return;
        }
        f(&mut tab.batch, &entry);
        tab.batch_error = None;
        cx.notify();
    }

    fn db_spaces_text(
        &mut self,
        key: &str,
        field: SpaceField,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim().to_string();
        self.db_spaces_edit(key, cx, |batch, entry| match field {
            SpaceField::Name => spaces::set_name(batch, entry, text),
            SpaceField::Comment => {
                spaces::set_comment(batch, entry, (!text.is_empty()).then_some(text))
            }
        });
    }

    pub(crate) fn db_spaces_toggle_owner_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.owner_menu = !tab.owner_menu;
            cx.notify();
        }
    }

    pub(crate) fn db_spaces_close_owner_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.owner_menu = false;
            cx.notify();
        }
    }

    pub(crate) fn db_spaces_set_owner(&mut self, key: &str, owner: String, cx: &mut Context<Self>) {
        self.db_spaces_edit(key, cx, |batch, entry| {
            spaces::set_owner(batch, entry, owner)
        });
        self.db_spaces_close_owner_menu(key, cx);
    }

    /// Drop tablespace, or Keep tablespace for a pending drop.
    pub(crate) fn db_spaces_toggle_drop(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut gone = false;
        self.db_spaces_edit(key, cx, |batch, entry| {
            spaces::toggle_drop(batch, entry);
            gone = entry.new;
        });
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            if gone {
                tab.selected = None;
            }
            tab.refill = true;
        }
    }

    // ── The New tablespace dialog ───────────────────────────────────

    pub(crate) fn db_spaces_open_dialog(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholders = [
            "e.g.  fast",
            "e.g.  /mnt/ssd/pg",
            "e.g.  random_page_cost=1.1, seq_page_cost=1",
        ];
        let inputs: Vec<Entity<InputState>> = placeholders
            .iter()
            .map(|placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(*placeholder)))
            .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |input, cx| input.focus(window, cx));
        }
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.dialog = Some(TablespaceDialog::default());
            if let Some(widgets) = TablespacesWidgets::of_mut(tab) {
                widgets.dialog = inputs;
            }
        }
        cx.notify();
    }

    pub(crate) fn db_spaces_close_dialog(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.dialog = None;
            if let Some(widgets) = TablespacesWidgets::of_mut(tab) {
                widgets.dialog.clear();
            }
            cx.notify();
        }
    }

    /// Save: the new tablespace becomes a pending `CreateTablespace` and is selected.
    pub(crate) fn db_spaces_dialog_save(&mut self, key: &str, cx: &mut Context<Self>) {
        let advanced = self.db_spaces_advanced(key, cx);
        let Some(tab) = self.db_spaces(key, cx) else {
            return;
        };
        let Some(widgets) = TablespacesWidgets::of(tab) else {
            return;
        };
        let text: Vec<String> = widgets
            .dialog
            .iter()
            .map(|input| input.read(cx).value().trim().to_string())
            .collect();
        let at = |i: usize| text.get(i).cloned().unwrap_or_default();
        let (name, location) = (at(0), at(1));
        let options: Vec<String> = at(2)
            .split(',')
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect();
        let error = if tab.applying() {
            Some("Cannot save: the batch is running.".to_string())
        } else if !advanced {
            Some("Cannot save: the advanced mode is off for this connection.".to_string())
        } else if name.is_empty() || location.is_empty() {
            Some("A tablespace needs a name and a location.".to_string())
        } else if let Some(error) = tab.new_name_error(&name) {
            Some(error)
        } else if let Some(bad) = options.iter().find(|o| !o.contains('=')) {
            Some(format!("Option {bad}: not key=value."))
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(dialog) = self
                .db_spaces_mut(key, cx)
                .and_then(|tab| tab.dialog.as_mut())
            {
                dialog.error = Some(error);
            }
            cx.notify();
            return;
        }
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.batch.set(PgChange::CreateTablespace {
                name: name.clone(),
                owner: None,
                location,
                options,
            });
            tab.batch_error = None;
            tab.selected = Some(name);
            tab.refill = true;
        }
        self.db_spaces_close_dialog(key, cx);
    }

    // ── The pending strip ───────────────────────────────────────────

    pub(crate) fn db_spaces_discard(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_spaces_mut(key, cx)
            && !tab.applying()
        {
            tab.batch.clear();
            tab.batch_error = None;
            if tab.selected_entry().is_none() {
                tab.selected = None;
            }
            tab.refill = true;
            cx.notify();
        }
    }

    pub(crate) fn db_spaces_remove(&mut self, key: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_spaces_mut(key, cx)
            && !tab.applying()
        {
            tab.batch.remove(index);
            tab.batch_error = None;
            if tab.selected_entry().is_none() {
                tab.selected = None;
            }
            tab.refill = true;
            cx.notify();
        }
    }

    pub(crate) fn db_spaces_copy_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sql) = self
            .db_spaces(key, cx)
            .filter(|tab| !tab.batch.is_empty())
            .map(|tab| tab.batch.preview_sql())
        else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql));
        self.toast(Status::Ok, "SQL copied.", cx);
    }

    /// The selected tablespace's DDL, to the clipboard.
    pub(crate) fn db_spaces_copy_ddl(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.db_spaces(key, cx).and_then(|tab| tab.selected_entry()) else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(spaces::ddl(&entry.space)));
        self.toast(Status::Ok, "SQL copied.", cx);
    }

    /// Open the batch's SQL in a new SQL tab. The batch stays pending.
    pub(crate) fn db_spaces_to_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((conn, sql)) = self
            .db_spaces(key, cx)
            .filter(|tab| !tab.batch.is_empty())
            .map(|tab| (tab.conn, tab.batch.preview_sql()))
        else {
            return;
        };
        self.open_db_sql_text(conn, None, sql, cx);
    }

    /// Apply: send the batch. A batch with a drop asks first.
    pub(crate) fn db_spaces_apply(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.db_spaces_mut(key, cx) else {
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
        self.db_spaces_send(key, cx);
    }

    pub(crate) fn db_spaces_confirm(&mut self, key: &str, yes: bool, cx: &mut Context<Self>) {
        let mut applying = false;
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.confirm_apply = false;
            applying = tab.applying();
        }
        if yes && !applying {
            self.db_spaces_send(key, cx);
        }
        cx.notify();
    }

    fn db_spaces_send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if !self.db_spaces_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_spaces(key, cx) else {
            return;
        };
        if tab.applying() || tab.batch.is_empty() {
            return;
        }
        if let Some(error) = tab.batch.render_error() {
            if let Some(tab) = self.db_spaces_mut(key, cx) {
                tab.batch_error = Some(format!("Cannot apply: {error}"));
            }
            cx.notify();
            return;
        }
        let (conn, changes) = (tab.conn, kubiq_proto::db::AdminBatch::Pg(tab.batch.batch()));
        let request = self.apply_db_admin(project, conn, None, changes);
        if let Some(tab) = self.db_spaces_mut(key, cx) {
            tab.admin_request = Some(request);
            tab.batch_error = None;
        }
        cx.notify();
    }
}
