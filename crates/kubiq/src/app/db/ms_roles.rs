//! The Logins and users panel's handlers (SQL Server advanced mode): the selection, every edit of
//! a login, a user or a role, the add dialogs, and the detail's text fields. The Pending strip,
//! Apply and its reply are the engine-neutral ones of `app/db/roles.rs`.
//!
//! An edit is never run: it becomes a [`MsChange`] in the panel's SQL Server batch
//! ([`crate::state::db::ms_principals`]). A database principal names the database the host read
//! the users from ([`MsPrincipals::database`]).

use super::*;
use crate::state::db::changes::ChangeBatch;
use crate::state::db::ms_principals::{self as ms, LoginFlag, MsEntry, MsKind};
use crate::state::db::roles::{RoleDialog, RoleDialogKind, Selection};
use crate::ui::db::roles::{MsInputs, RolesWidgets};
use gpui::Window;
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::mssql::MsPrincipals;
use kubiq_db::mssql::change::MsChange;

/// A text field of a principal's detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MsField {
    /// A login's default database, or a user's default schema.
    Default,
    /// A SQL login's new password.
    Password,
}

/// An empty text is `None`.
fn optional(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

impl AppState {
    /// Build the detail's text fields from the selected principal as it will be. The password
    /// field always starts empty.
    pub(super) fn refill_db_ms_principal(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.db_roles_mut(key, cx) else {
            return;
        };
        tab.refill = false;
        let value = tab.ms_selected_entry().and_then(|entry| {
            let p = tab.ms_principals()?;
            let text = match entry.kind {
                MsKind::Login => p
                    .logins
                    .iter()
                    .find(|l| l.name == entry.name)
                    .and_then(|l| ms::login_view(tab.batch.ms(), l).default_database),
                MsKind::User => p
                    .users
                    .iter()
                    .find(|u| u.name == entry.name)
                    .and_then(|u| ms::user_view(tab.batch.ms(), u).0),
                _ => None,
            };
            Some((entry, text.unwrap_or_default()))
        });
        let Some((entry, text)) = value else {
            if let Some(widgets) = RolesWidgets::of_mut(tab) {
                widgets.ms_detail = None;
            }
            cx.notify();
            return;
        };
        let mut subscriptions = Vec::new();
        let mut field = |field: MsField, value: String, cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .masked(field == MsField::Password)
            });
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.db_ms_roles_text(&tab_key, field, text, cx);
                    }
                },
            ));
            input
        };
        let text = field(MsField::Default, text, cx);
        let password = field(MsField::Password, String::new(), cx);
        let detail = MsInputs {
            entry: (entry.kind, entry.name.clone()),
            text,
            password,
            _subscriptions: subscriptions,
        };
        if let Some(widgets) = self
            .db_roles_mut(key, cx)
            .and_then(|tab| RolesWidgets::of_mut(tab))
        {
            widgets.ms_detail = Some(detail);
        }
        cx.notify();
    }

    pub(crate) fn db_ms_roles_select(
        &mut self,
        key: &str,
        kind: MsKind,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_roles_mut(key, cx) {
            tab.selected = Some(Selection::Ms(kind, name.to_string()));
            tab.member_menu = false;
            tab.refill = true;
            cx.notify();
        }
    }

    /// Run `f` on the SQL Server batch with the principals and the selected principal, unless
    /// the batch is running.
    fn db_ms_roles_edit(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ChangeBatch<MsChange>, &MsPrincipals, &MsEntry),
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
        let Some(entry) = tab.ms_selected_entry() else {
            return;
        };
        let Some(p) = tab.roles.as_ref().and_then(|r| r.as_ref().ok()?.as_ms()) else {
            return;
        };
        let Some(batch) = tab.batch.ms_mut() else {
            return;
        };
        f(batch, p, &entry);
        tab.batch_error = None;
        cx.notify();
    }

    fn db_ms_roles_text(
        &mut self,
        key: &str,
        field: MsField,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_roles_edit(key, cx, |batch, p, entry| {
            if entry.builtin || entry.new {
                return;
            }
            match (entry.kind, field) {
                (MsKind::Login, MsField::Password) => {
                    ms::set_login_password(batch, &entry.name, text)
                }
                (MsKind::Login, MsField::Default) => {
                    if let Some(login) = p.logins.iter().find(|l| l.name == entry.name) {
                        let mut form = ms::login_view(batch, login);
                        form.default_database = optional(&text);
                        ms::set_login(batch, login, &form);
                    }
                }
                (MsKind::User, MsField::Default) => {
                    if let Some(user) = p.users.iter().find(|u| u.name == entry.name) {
                        let (_, login) = ms::user_view(batch, user);
                        ms::set_user(batch, &p.database, user, optional(&text), login);
                    }
                }
                _ => {}
            }
        });
    }

    /// A check box of the selected login: enabled, password policy, password expiration.
    pub(crate) fn db_ms_roles_toggle_login(
        &mut self,
        key: &str,
        flag: LoginFlag,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_roles_edit(key, cx, |batch, p, entry| {
            let Some(login) = p.logins.iter().find(|l| l.name == entry.name) else {
                return;
            };
            if entry.builtin {
                return;
            }
            let mut form = ms::login_view(batch, login);
            match flag {
                LoginFlag::Enabled => form.enabled = !form.enabled,
                LoginFlag::Policy => {
                    let on = !form.check_policy.unwrap_or(false);
                    form.check_policy = Some(on);
                    // CHECK_EXPIRATION = ON needs CHECK_POLICY = ON
                    if !on && form.check_expiration == Some(true) {
                        form.check_expiration = Some(false);
                    }
                }
                LoginFlag::Expiration => {
                    let on = !form.check_expiration.unwrap_or(false);
                    form.check_expiration = Some(on);
                    if on {
                        form.check_policy = Some(true);
                    }
                }
            }
            ms::set_login(batch, login, &form);
        });
    }

    /// A membership box or a member's remove: `role` gains or loses `member`, or a pending change
    /// is taken back. `server` names a server role.
    pub(crate) fn db_ms_roles_toggle_member(
        &mut self,
        key: &str,
        role: &str,
        member: &str,
        server: bool,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_roles_edit(key, cx, |batch, p, _| {
            let held = if server {
                p.server_roles
                    .iter()
                    .any(|r| r.name == role && r.members.iter().any(|m| m == member))
            } else {
                p.database_roles
                    .iter()
                    .any(|r| r.name == role && r.members.iter().any(|m| m == member))
            };
            let database = (!server).then_some(p.database.as_str());
            ms::toggle_member(batch, database, role, member, held);
        });
    }

    /// A pick in the selected role's "Add member" list.
    pub(crate) fn db_ms_roles_add_member(
        &mut self,
        key: &str,
        member: String,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.db_roles(key, cx).and_then(|t| t.ms_selected_entry()) else {
            return;
        };
        let server = entry.kind == MsKind::ServerRole;
        self.db_ms_roles_toggle_member(key, &entry.name, &member, server, cx);
        self.db_roles_close_member_menu(key, cx);
    }

    /// A pick in the selected user's "Map to login" list: the user takes the login's SID.
    pub(crate) fn db_ms_roles_map_login(
        &mut self,
        key: &str,
        login: String,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_roles_edit(key, cx, |batch, p, entry| {
            if let Some(user) = p.users.iter().find(|u| u.name == entry.name) {
                let (schema, _) = ms::user_view(batch, user);
                ms::set_user(batch, &p.database, user, schema, Some(login));
            }
        });
        self.db_roles_close_member_menu(key, cx);
    }

    /// Drop the selected principal, or keep it when its drop is pending. A pending new principal
    /// goes from the batch.
    pub(crate) fn db_ms_roles_toggle_drop(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut gone = false;
        self.db_ms_roles_edit(key, cx, |batch, p, entry| {
            if entry.builtin {
                return;
            }
            ms::toggle_drop(batch, p, &p.database, entry);
            gone = entry.new;
        });
        if let Some(tab) = self.db_roles_mut(key, cx) {
            if gone {
                tab.selected = None;
                tab.ms_reselect();
            }
            tab.refill = true;
        }
    }

    /// Save of a SQL Server add dialog: the new principal becomes a pending create and is
    /// selected. The answer is what is missing, if anything.
    pub(super) fn db_ms_roles_dialog_save(
        &mut self,
        key: &str,
        dialog: &RoleDialog,
        text: &[String],
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let at = |i: usize| text.get(i).cloned().unwrap_or_default();
        let tab = self.db_roles_mut(key, cx)?;
        let database = tab.ms_principals()?.database.clone();
        let entries = tab.ms_entries();
        let name = at(0);
        let kind = match dialog.kind {
            RoleDialogKind::NewLogin => MsKind::Login,
            RoleDialogKind::NewServerRole => MsKind::ServerRole,
            RoleDialogKind::NewUser => MsKind::User,
            _ => MsKind::DatabaseRole,
        };
        if name.is_empty() {
            return Some(format!("A {} needs a name.", kind.noun()));
        }
        if ms::taken(&entries, kind, &name) {
            return Some(format!("A principal named {name} exists."));
        }
        let batch = tab.batch.ms_mut()?;
        match kind {
            MsKind::Login => {
                let password = at(1);
                if !dialog.flag && password.is_empty() {
                    return Some("A SQL login needs a password.".into());
                }
                ms::create_login(batch, &name, dialog.flag, password, optional(&at(2)));
            }
            MsKind::ServerRole => batch.set(MsChange::CreateServerRole {
                name: name.clone(),
                owner: None,
            }),
            MsKind::User => {
                ms::create_user(batch, &database, &name, optional(&at(1)), optional(&at(2)))
            }
            MsKind::DatabaseRole => batch.set(MsChange::CreateRole {
                database,
                name: name.clone(),
                owner: None,
            }),
        }
        tab.batch_error = None;
        tab.selected = Some(Selection::Ms(kind, name));
        tab.refill = true;
        None
    }
}
