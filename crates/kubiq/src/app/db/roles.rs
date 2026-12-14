//! The Roles panel's handlers (PostgreSQL advanced mode): opening it, the roles arriving, every
//! gesture in the list and the detail, the add dialogs, and Apply.
//!
//! An edit is never run: it becomes a [`PgChange`] in the panel's batch
//! ([`crate::state::db::roles`]). Apply sends the batch as one `DbAdminApply` with no database
//! (roles belong to the cluster). A batch with a drop or a revoke asks first. Success clears the
//! batch, and the password with it, and reads the roles again. The Pending strip's gestures and
//! Apply serve both engines through [`DbRolesTab::pending`]; SQL Server's own edits are in
//! `app/db/ms_roles.rs`.

use super::*;
use crate::state::db::changes::ChangeBatch;
use crate::state::db::roles::{
    self as roles, DbRolesTab, RoleAttr, RoleDialog, RoleDialogKind, RoleEntry, RoleSection,
    RolesReply, Selection, db_roles_from_key, db_roles_key,
};
use crate::state::db::tree::AdminPanel;
use crate::state::settings::Status;
use crate::ui::db::roles::{RoleInputs, RolesWidgets};
use gpui::{App, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::pg::change::{PgChange, RoleAttrs};
use kubiq_proto::db::{AdminFeature, DbEditFailure, DbKind, Principals};

/// A text field of the General section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoleField {
    Name,
    Password,
    ValidUntil,
    Limit,
    Comment,
}

impl AppState {
    pub(super) fn db_roles(&self, key: &str, cx: &App) -> Option<&DbRolesTab> {
        self.db(cx)?.roles_tab(key)
    }

    pub(super) fn db_roles_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbRolesTab> {
        self.db_mut(cx)?.roles_tab_mut(key)
    }

    /// Whether the panel's connection is in the advanced mode. A panel that keeps a batch after
    /// the connection left the mode shows it and refuses edits and Apply.
    pub(crate) fn db_roles_advanced(&self, key: &str, cx: &App) -> bool {
        let Some(db) = self.db(cx) else {
            return false;
        };
        db.roles_tab(key)
            .and_then(|tab| db.connection(tab.conn))
            .is_some_and(|conn| conn.serves(AdminFeature::Principals))
    }

    /// Open a connection's Roles panel, or bring forward the one already open.
    pub fn open_db_roles(&mut self, conn: DbConnId, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let key = db_roles_key(conn);
        if db.roles_tab(&key).is_none() {
            db.roles.push(DbRolesTab::new(conn));
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::DbRoles(key.clone())));
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbRoles(key)));
        cx.notify();
    }

    /// Read the roles again: on open and on Refresh.
    pub(crate) fn db_roles_reload(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.db_roles_reload_in(project, key, cx);
        }
    }

    /// [`Self::db_roles_reload`] for a panel of `project`, which need not be the one on screen: a
    /// reply to an Apply names the project it was sent for.
    fn db_roles_reload_in(&mut self, project: ProjectId, key: &str, cx: &mut Context<Self>) {
        let Some((conn, database)) = self.projects.get(&project).and_then(|open| {
            let conn = open.db.roles_tab(key)?.conn;
            // SQL Server's users and roles are per database: the panel opens from the
            // connection's Admin group, so it reads the connection's own database. PostgreSQL's
            // roles belong to the cluster.
            let database = open
                .db
                .connection(conn)
                .filter(|c| c.config.kind == DbKind::MsSql)
                .and_then(|c| c.config.database.clone());
            Some((conn, database))
        }) else {
            return;
        };
        let request = DbQueryId::generate();
        self.bus.send(Message::DbRoles {
            project_id: project,
            conn,
            request,
            database,
        });
        if let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.roles_tab_mut(key))
        {
            tab.request = Some(request);
            tab.requested = true;
        }
        cx.notify();
    }

    /// A `DbRolesResult`. The explorer's Roles row shows the count of roles that are not built in.
    pub(super) fn on_db_roles_result(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        request: DbQueryId,
        result: Result<Principals, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        // The count goes on the engine's own Admin row.
        let count = result.as_ref().ok().map(|principals| match principals {
            Principals::Pg(roles) => (
                AdminPanel::Roles,
                roles.iter().filter(|r| !r.builtin).count(),
            ),
            // the logins and the users that are not built in
            Principals::Ms(p) => (
                AdminPanel::Logins,
                crate::state::db::ms_principals::principal_count(p),
            ),
        });
        let Some(tab) = open.db.roles_tab_mut(&db_roles_key(conn)) else {
            return;
        };
        if !tab.accept_roles(request, result) {
            return;
        }
        let note = tab.revoke_note.take();
        if let Some((panel, count)) = count {
            open.db.tree.set_admin_count(conn, panel, count);
        }
        if let Some(note) = note {
            self.toast(Status::Warning, &note, cx);
        }
        cx.notify();
    }

    /// Whether a `DbAdminApply` was sent by a Roles panel.
    pub(super) fn db_roles_owns(&self, project: ProjectId, request: DbQueryId) -> bool {
        self.projects.get(&project).is_some_and(|open| {
            open.db
                .roles
                .iter()
                .any(|tab| tab.admin_request == Some(request))
        })
    }

    /// A `DbAdminApplied` for a Roles panel. Success: the batch goes and the roles are read again.
    pub(super) fn on_db_roles_applied(
        &mut self,
        project: ProjectId,
        request: DbQueryId,
        result: Result<u32, DbEditFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.projects.get_mut(&project).and_then(|open| {
            open.db
                .roles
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
                self.db_roles_reload_in(project, &key, cx);
            }
            Some(RolesReply::Failed) => cx.notify(),
            None => {}
        }
    }

    // ── Widgets ─────────────────────────────────────────────────────

    /// Build what the Roles panels need a `Window` for: the filter field, and the detail's fields
    /// whenever they must be filled again. A restored panel gets its state here, and every panel
    /// reads its roles once the connection list is known.
    pub(super) fn build_db_roles_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.restore_db_roles(project);
        let Some(db) = self.projects.get(&project).map(|open| &open.db) else {
            return;
        };
        let unbuilt: Vec<(String, &'static str)> = db
            .roles
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| {
                let ms = db
                    .connection(tab.conn)
                    .is_some_and(|c| c.config.kind == DbKind::MsSql);
                let hint = if ms {
                    "Filter logins and users…"
                } else {
                    "Filter roles…"
                };
                (tab.key.clone(), hint)
            })
            .collect();
        let due: Vec<String> = db
            .roles
            .iter()
            .filter(|tab| !tab.requested && db.loaded && db.connection(tab.conn).is_some())
            .map(|tab| tab.key.clone())
            .collect();
        for (key, hint) in unbuilt {
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let tab_key = key.clone();
            let subscription = cx.subscribe_in(
                &filter,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        if let Some(tab) = this.db_roles_mut(&tab_key, cx) {
                            tab.filter = text;
                            cx.notify();
                        }
                    }
                },
            );
            if let Some(tab) = self.db_roles_mut(&key, cx) {
                tab.widgets = Some(Box::new(RolesWidgets {
                    filter,
                    detail: None,
                    ms_detail: None,
                    dialog: Vec::new(),
                    _subscriptions: vec![subscription],
                }));
            }
        }
        for key in due {
            self.db_roles_reload(&key, cx);
        }
        let stale: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.db
                    .roles
                    .iter()
                    .filter(|tab| tab.refill && tab.widgets.is_some())
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in stale {
            self.refill_db_role(&key, window, cx);
        }
    }

    /// A saved layout names Roles panels this process has no state for: give each its state once
    /// the connection list is known. A panel whose connection is gone stays hidden.
    fn restore_db_roles(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.db.loaded {
            return;
        }
        let restored: Vec<DbConnId> = self
            .panels
            .keys()
            .filter_map(|kind| match kind {
                PanelKind::DbRoles(key) if open.db.roles_tab(key).is_none() => {
                    db_roles_from_key(key)
                }
                _ => None,
            })
            .filter(|conn| {
                open.db
                    .connection(*conn)
                    .is_some_and(|c| c.serves(AdminFeature::Principals))
            })
            .collect();
        if let Some(open) = self.projects.get_mut(&project) {
            for conn in restored {
                open.db.roles.push(DbRolesTab::new(conn));
            }
        }
    }

    /// Build the General fields from the selected role as it will be. The password field always
    /// starts empty.
    fn refill_db_role(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .db_roles(key, cx)
            .is_some_and(|tab| tab.ms_principals().is_some())
        {
            return self.refill_db_ms_principal(key, window, cx);
        }
        let Some(tab) = self.db_roles_mut(key, cx) else {
            return;
        };
        tab.refill = false;
        tab.limit_error = None;
        let Some(entry) = tab.selected_entry() else {
            if let Some(widgets) = RolesWidgets::of_mut(tab) {
                widgets.detail = None;
            }
            cx.notify();
            return;
        };
        let batch = tab.batch.pg();
        let form = roles::form_view(batch, &entry);
        let values = [
            (RoleField::Name, roles::name_view(batch, &entry), ""),
            (
                RoleField::Password,
                String::new(),
                "Leave empty to keep the current password",
            ),
            (
                RoleField::ValidUntil,
                form.valid_until.clone().unwrap_or_default(),
                "e.g.  2027-01-01",
            ),
            (RoleField::Limit, form.connection_limit.to_string(), "-1"),
            (
                RoleField::Comment,
                roles::comment_view(batch, &entry).unwrap_or_default(),
                "",
            ),
        ];
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for (field, value, placeholder) in values {
            let input = cx.new(|cx| {
                let state = InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value);
                if field == RoleField::Password {
                    state.masked(true)
                } else {
                    state
                }
            });
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.db_roles_text(&tab_key, field, text, cx);
                    }
                },
            ));
            inputs.push(input);
        }
        let mut it = inputs.into_iter();
        let mut next = || it.next().expect("five fields");
        let detail = RoleInputs {
            role: entry.role.name.clone(),
            name: next(),
            password: next(),
            valid_until: next(),
            limit: next(),
            comment: next(),
            _subscriptions: subscriptions,
        };
        if let Some(widgets) = self
            .db_roles_mut(key, cx)
            .and_then(|tab| RolesWidgets::of_mut(tab))
        {
            widgets.detail = Some(detail);
        }
        cx.notify();
    }

    // ── The list ────────────────────────────────────────────────────

    pub(crate) fn db_roles_select(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.selected = Some(Selection::Pg(name.to_string()));
            tab.member_menu = false;
            tab.refill = true;
            cx.notify();
        }
    }

    pub(crate) fn db_roles_set_section(
        &mut self,
        key: &str,
        section: RoleSection,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.section = section;
            tab.member_menu = false;
            cx.notify();
        }
    }

    pub(crate) fn db_roles_toggle_builtin(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.show_builtin = !tab.show_builtin;
            cx.notify();
        }
    }

    // ── Edits ───────────────────────────────────────────────────────

    /// Run `f` on the batch with the selected role, unless the batch is running. A built-in role
    /// is not edited.
    fn db_roles_edit(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ChangeBatch, &RoleEntry),
    ) {
        if !self.db_roles_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_roles_mut(key, cx) else {
            return;
        };
        if tab.applying() {
            return;
        }
        let Some(entry) = tab.selected_entry() else {
            return;
        };
        if entry.role.builtin {
            return;
        }
        let Some(batch) = tab.batch.pg_mut() else {
            return;
        };
        f(batch, &entry);
        tab.batch_error = None;
        cx.notify();
    }

    fn db_roles_text(&mut self, key: &str, field: RoleField, text: String, cx: &mut Context<Self>) {
        let mut limit_error = None;
        self.db_roles_edit(key, cx, |batch, entry| match field {
            RoleField::Name => roles::set_name(batch, entry, text.trim().to_string()),
            RoleField::Password => roles::set_password(batch, entry, text),
            RoleField::Comment => {
                let text = text.trim().to_string();
                roles::set_comment(batch, entry, (!text.is_empty()).then_some(text));
            }
            RoleField::ValidUntil => {
                let mut form = roles::form_view(batch, entry);
                let text = text.trim().to_string();
                form.valid_until = (!text.is_empty()).then_some(text);
                roles::set_form(batch, entry, &form);
            }
            RoleField::Limit => {
                let text = text.trim();
                let parsed = if text.is_empty() {
                    Ok(-1)
                } else {
                    text.parse::<i32>()
                };
                match parsed {
                    Ok(limit) if limit >= -1 => {
                        let mut form = roles::form_view(batch, entry);
                        form.connection_limit = limit;
                        roles::set_form(batch, entry, &form);
                    }
                    _ => limit_error = Some("Connection limit: not a number of -1 or more.".into()),
                }
            }
        });
        if field == RoleField::Limit
            && let Some(tab) = self.db_roles_mut(key, cx)
        {
            tab.limit_error = limit_error;
        }
    }

    pub(crate) fn db_roles_toggle_attr(
        &mut self,
        key: &str,
        attr: RoleAttr,
        cx: &mut Context<Self>,
    ) {
        self.db_roles_edit(key, cx, |batch, entry| {
            let mut form = roles::form_view(batch, entry);
            form.set(attr, !form.get(attr));
            roles::set_form(batch, entry, &form);
        });
    }

    /// Drop role, or Keep role for a pending drop.
    pub(crate) fn db_roles_toggle_drop(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut gone = false;
        self.db_roles_edit(key, cx, |batch, entry| {
            roles::toggle_drop(batch, entry);
            gone = entry.new;
        });
        if let Some(tab) = self.db_roles_mut(key, cx) {
            if gone {
                tab.selected = None;
            }
            tab.refill = true;
        }
    }

    pub(crate) fn db_roles_toggle_member(
        &mut self,
        key: &str,
        group: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_roles_edit(key, cx, |batch, entry| {
            roles::toggle_membership(batch, entry, group)
        });
    }

    pub(crate) fn db_roles_toggle_member_admin(
        &mut self,
        key: &str,
        group: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_roles_edit(key, cx, |batch, entry| {
            roles::toggle_admin(batch, entry, group)
        });
    }

    pub(crate) fn db_roles_toggle_member_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.member_menu = !tab.member_menu;
            cx.notify();
        }
    }

    pub(crate) fn db_roles_close_member_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.member_menu = false;
            cx.notify();
        }
    }

    pub(crate) fn db_roles_toggle_new_admin(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.member_admin = !tab.member_admin;
            cx.notify();
        }
    }

    /// A pick in the "Add to" list: the selected role becomes a member of `group`.
    pub(crate) fn db_roles_add_member(&mut self, key: &str, group: String, cx: &mut Context<Self>) {
        let admin = self.db_roles(key, cx).is_some_and(|tab| tab.member_admin);
        self.db_roles_edit(key, cx, |batch, entry| {
            roles::add_membership(batch, entry, &group, admin)
        });
        self.db_roles_close_member_menu(key, cx);
    }

    pub(crate) fn db_roles_toggle_param(
        &mut self,
        key: &str,
        name: &str,
        database: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.db_roles_edit(key, cx, |batch, entry| {
            roles::toggle_parameter(batch, entry, name, database)
        });
    }

    /// The Add parameter dialog's database choice list: open or shut.
    pub(crate) fn db_roles_toggle_db_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self
            .db_roles_mut(key, cx)
            .and_then(|tab| tab.dialog.as_mut())
        {
            dialog.db_menu = !dialog.db_menu;
            cx.notify();
        }
    }

    /// A pick in the database choice list. `None`: every database.
    pub(crate) fn db_roles_pick_db(
        &mut self,
        key: &str,
        database: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self
            .db_roles_mut(key, cx)
            .and_then(|tab| tab.dialog.as_mut())
        {
            dialog.database = database;
            dialog.db_menu = false;
            cx.notify();
        }
    }

    // ── Dialogs ─────────────────────────────────────────────────────

    pub(crate) fn db_roles_open_dialog(
        &mut self,
        key: &str,
        kind: RoleDialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholders: &[&str] = match kind {
            RoleDialogKind::NewRole => &["e.g.  reporter"],
            RoleDialogKind::AddParameter => &["e.g.  statement_timeout", "e.g.  30s"],
            RoleDialogKind::NewLogin => &["e.g.  report", "", "e.g.  shop"],
            RoleDialogKind::NewServerRole => &["e.g.  auditors"],
            RoleDialogKind::NewUser => &["e.g.  report", "e.g.  report", "e.g.  sales"],
            RoleDialogKind::NewDatabaseRole => &["e.g.  readers"],
        };
        // the new login's password is masked
        let masked = |ix: usize| kind.masked(ix);
        let inputs: Vec<Entity<InputState>> = placeholders
            .iter()
            .enumerate()
            .map(|(ix, placeholder)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(*placeholder)
                        .masked(masked(ix))
                })
            })
            .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |input, cx| input.focus(window, cx));
        }
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.dialog = Some(RoleDialog {
                kind,
                flag: kind == RoleDialogKind::NewRole,
                database: None,
                db_menu: false,
                error: None,
            });
            if let Some(widgets) = RolesWidgets::of_mut(tab) {
                widgets.dialog = inputs;
            }
        }
        cx.notify();
    }

    pub(crate) fn db_roles_close_dialog(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.dialog = None;
            if let Some(widgets) = RolesWidgets::of_mut(tab) {
                widgets.dialog.clear();
            }
            cx.notify();
        }
    }

    pub(crate) fn db_roles_dialog_flag(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self
            .db_roles_mut(key, cx)
            .and_then(|tab| tab.dialog.as_mut())
        {
            dialog.flag = !dialog.flag;
            cx.notify();
        }
    }

    /// Save: a new role becomes a pending `CreateRole` and is selected, a parameter a pending
    /// `ALTER ROLE … SET`. Otherwise the dialog says what is missing.
    pub(crate) fn db_roles_dialog_save(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.db_roles(key, cx) else {
            return;
        };
        let (Some(dialog), Some(widgets)) = (tab.dialog.clone(), RolesWidgets::of(tab)) else {
            return;
        };
        // a password is read as typed: never trimmed
        let text = dialog.kind.field_texts(
            widgets
                .dialog
                .iter()
                .map(|input| input.read(cx).value().to_string()),
        );
        let at = |i: usize| text.get(i).cloned().unwrap_or_default();
        let names = tab.names();
        // A Save while the batch runs keeps the dialog and what was typed in it.
        let blocked = if tab.applying() {
            Some("Cannot save: the batch is running.".to_string())
        } else if !self.db_roles_advanced(key, cx) {
            Some("Cannot save: the advanced mode is off for this connection.".to_string())
        } else {
            None
        };
        let error = match dialog.kind {
            _ if blocked.is_some() => blocked,
            RoleDialogKind::NewLogin
            | RoleDialogKind::NewServerRole
            | RoleDialogKind::NewUser
            | RoleDialogKind::NewDatabaseRole => {
                self.db_ms_roles_dialog_save(key, &dialog, &text, cx)
            }
            RoleDialogKind::NewRole => {
                let name = at(0);
                if name.is_empty() {
                    Some("A role needs a name.".to_string())
                } else if names.contains(&name) {
                    Some(format!("A role named {name} exists."))
                } else {
                    if let Some(tab) = self.db_roles_mut(key, cx)
                        && let Some(batch) = tab.batch.pg_mut()
                    {
                        let attrs = RoleAttrs {
                            login: dialog.flag.then_some(true),
                            ..RoleAttrs::default()
                        };
                        batch.set(PgChange::CreateRole {
                            name: name.clone(),
                            attrs,
                        });
                        tab.batch_error = None;
                        tab.selected = Some(Selection::Pg(name));
                        tab.section = RoleSection::General;
                        tab.refill = true;
                    }
                    None
                }
            }
            RoleDialogKind::AddParameter => {
                let (name, value) = (at(0), at(1));
                if name.is_empty() || value.is_empty() {
                    Some("A parameter needs a name and a value.".to_string())
                } else {
                    self.db_roles_edit(key, cx, |batch, entry| {
                        roles::set_parameter(batch, entry, &name, value, dialog.database.clone())
                    });
                    None
                }
            }
        };
        match error {
            Some(error) => {
                if let Some(dialog) = self
                    .db_roles_mut(key, cx)
                    .and_then(|tab| tab.dialog.as_mut())
                {
                    dialog.error = Some(error);
                }
                cx.notify();
            }
            None => self.db_roles_close_dialog(key, cx),
        }
    }

    // ── The pending strip ───────────────────────────────────────────

    pub(crate) fn db_roles_discard(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx)
            && !tab.applying()
        {
            tab.pending_mut().clear();
            tab.batch_error = None;
            if tab.selected_entry().is_none() {
                tab.selected = None;
            }
            tab.ms_reselect();
            tab.refill = true;
            cx.notify();
        }
    }

    pub(crate) fn db_roles_remove(&mut self, key: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_roles_mut(key, cx)
            && !tab.applying()
        {
            tab.pending_mut().remove(index);
            tab.batch_error = None;
            if tab.selected_entry().is_none() {
                tab.selected = None;
            }
            tab.ms_reselect();
            tab.refill = true;
            cx.notify();
        }
    }

    fn db_roles_sql(&self, key: &str, cx: &App) -> Option<String> {
        let tab = self.db_roles(key, cx)?;
        (!tab.pending().is_empty()).then(|| tab.pending().preview_sql())
    }

    pub(crate) fn db_roles_copy_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(sql) = self.db_roles_sql(key, cx) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql));
            self.toast(Status::Ok, "SQL copied.", cx);
        }
    }

    /// Open the batch's SQL (passwords masked) in a new SQL tab. The batch stays pending.
    pub(crate) fn db_roles_to_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sql) = self.db_roles_sql(key, cx) else {
            return;
        };
        let Some(conn) = self.db_roles(key, cx).map(|tab| tab.conn) else {
            return;
        };
        self.open_db_sql_text(conn, None, sql, cx);
    }

    /// The selected role's DDL, for the SQL section.
    fn db_role_ddl(&self, key: &str, cx: &App) -> Option<String> {
        let entry = self.db_roles(key, cx)?.selected_entry()?;
        Some(roles::role_ddl(&entry.role))
    }

    pub(crate) fn db_roles_copy_ddl(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(sql) = self.db_role_ddl(key, cx) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql));
            self.toast(Status::Ok, "SQL copied.", cx);
        }
    }

    pub(crate) fn db_roles_ddl_to_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sql) = self.db_role_ddl(key, cx) else {
            return;
        };
        let Some(conn) = self.db_roles(key, cx).map(|tab| tab.conn) else {
            return;
        };
        self.open_db_sql_text(conn, None, sql, cx);
    }

    /// Apply: send the batch. A batch with a drop or a revoke asks first.
    pub(crate) fn db_roles_apply(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.db_roles_mut(key, cx) else {
            return;
        };
        if tab.pending().is_empty() || tab.applying() {
            return;
        }
        if !tab.pending().destructive_targets().is_empty() {
            tab.confirm_apply = true;
            cx.notify();
            return;
        }
        self.db_roles_send(key, cx);
    }

    pub(crate) fn db_roles_confirm(&mut self, key: &str, yes: bool, cx: &mut Context<Self>) {
        let mut applying = false;
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.confirm_apply = false;
            applying = tab.applying();
        }
        if yes && !applying {
            self.db_roles_send(key, cx);
        }
        cx.notify();
    }

    fn db_roles_send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if !self.db_roles_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_roles(key, cx) else {
            return;
        };
        if tab.applying() || tab.pending().is_empty() {
            return;
        }
        if let Some(error) = tab.pending().render_error() {
            if let Some(tab) = self.db_roles_mut(key, cx) {
                tab.batch_error = Some(format!("Cannot apply: {error}"));
            }
            cx.notify();
            return;
        }
        let (conn, changes) = (tab.conn, tab.pending().wire());
        let request = self.apply_db_admin(project, conn, None, changes);
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.admin_request = Some(request);
            tab.batch_error = None;
        }
        cx.notify();
    }
}
