//! The principals panel of an advanced connection: the principals the host read (`DbRoles`), the
//! list's filter and selection, and the pending batch of role changes. The principals are an
//! engine enum ([`Principals`]). What is below is the PostgreSQL view of every role. SQL Server's
//! principals have their own list and edits ([`super::ms_principals`]). The panel's batch and its
//! selection are one engine's ([`TabBatch`], [`Selection`]), set when the principals arrive; the
//! panel's frame, its Pending strip and Apply serve both through [`DbRolesTab::pending`].
//!
//! **One panel per connection**, keyed `dbroles:<conn>`. Every edit is a [`PgChange`] in the
//! panel's [`ChangeBatch`], keyed by its [`Slot`], exactly as in a table tab's property views: an
//! edit back to the original value removes the change. Attributes go into one `AlterRole` with only
//! the changed attributes set. A password is an `AlterRole` of its own. A new role is a pending
//! `CreateRole`: it shows in the list as "not created yet", and its General edits change the
//! `CreateRole` itself.
//!
//! **A password is never shown, kept or written down.** It is in the batch only, as a
//! [`RolePassword`], whose `Debug` and preview are masked. The batch goes on Apply and on Discard.

use std::any::Any;

use kubiq_db::admin::Principals;
use kubiq_db::pg::change::{PgChange, Render, RoleAttrs, RolePassword, render};
use kubiq_db::pg::{PgRole, RoleMembership};
use kubiq_proto::ids::{DbConnId, DbQueryId};

use super::changes::{ChangeBatch, PendingBatch, Slot, TabBatch, apply_failure, slot};
use super::ms_principals::{self as ms, MsEntry, MsKind};
use super::table::describe_failure;

/// What every Roles panel key starts with.
const ROLES_PREFIX: &str = "dbroles:";

/// The panel key of one connection's Roles panel: `dbroles:<conn>`.
pub fn db_roles_key(conn: DbConnId) -> String {
    format!("{ROLES_PREFIX}{conn}")
}

/// The connection a Roles panel key names.
pub fn db_roles_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(ROLES_PREFIX)?.parse::<DbConnId>().ok()
}

/// The sections of a role's detail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoleSection {
    #[default]
    General,
    Membership,
    Parameters,
    Sql,
}

impl RoleSection {
    pub const ALL: [RoleSection; 4] = [
        RoleSection::General,
        RoleSection::Membership,
        RoleSection::Parameters,
        RoleSection::Sql,
    ];
}

/// One attribute of the General section, in the order it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleAttr {
    Login,
    Inherit,
    CreateDb,
    CreateRole,
    Replication,
    BypassRls,
    Superuser,
}

impl RoleAttr {
    pub const ALL: [RoleAttr; 7] = [
        RoleAttr::Login,
        RoleAttr::Inherit,
        RoleAttr::CreateDb,
        RoleAttr::CreateRole,
        RoleAttr::Replication,
        RoleAttr::BypassRls,
        RoleAttr::Superuser,
    ];

    pub fn keyword(self) -> &'static str {
        match self {
            RoleAttr::Login => "LOGIN",
            RoleAttr::Inherit => "INHERIT",
            RoleAttr::CreateDb => "CREATEDB",
            RoleAttr::CreateRole => "CREATEROLE",
            RoleAttr::Replication => "REPLICATION",
            RoleAttr::BypassRls => "BYPASSRLS",
            RoleAttr::Superuser => "SUPERUSER",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            RoleAttr::Login => "Can connect. Without it the role is a group.",
            RoleAttr::Inherit => "Uses the privileges of the roles it belongs to.",
            RoleAttr::CreateDb => "Can create databases.",
            RoleAttr::CreateRole => "Can create, alter and drop other roles.",
            RoleAttr::Replication => "Can stream WAL and take base backups.",
            RoleAttr::BypassRls => "Ignores row-level security policies.",
            RoleAttr::Superuser => "Skips every permission check.",
        }
    }
}

/// What the General section edits, apart from the name, the password and the comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleForm {
    pub login: bool,
    pub superuser: bool,
    pub createdb: bool,
    pub createrole: bool,
    pub inherit: bool,
    pub replication: bool,
    pub bypassrls: bool,
    pub connection_limit: i32,
    pub valid_until: Option<String>,
}

impl Default for RoleForm {
    /// What `CREATE ROLE` gives with no attribute named.
    fn default() -> Self {
        Self {
            login: false,
            superuser: false,
            createdb: false,
            createrole: false,
            inherit: true,
            replication: false,
            bypassrls: false,
            connection_limit: -1,
            valid_until: None,
        }
    }
}

impl RoleForm {
    pub fn of(role: &PgRole) -> Self {
        Self {
            login: role.login,
            superuser: role.superuser,
            createdb: role.createdb,
            createrole: role.createrole,
            inherit: role.inherit,
            replication: role.replication,
            bypassrls: role.bypassrls,
            connection_limit: role.connection_limit,
            valid_until: role.valid_until.clone(),
        }
    }

    pub fn get(&self, attr: RoleAttr) -> bool {
        match attr {
            RoleAttr::Login => self.login,
            RoleAttr::Inherit => self.inherit,
            RoleAttr::CreateDb => self.createdb,
            RoleAttr::CreateRole => self.createrole,
            RoleAttr::Replication => self.replication,
            RoleAttr::BypassRls => self.bypassrls,
            RoleAttr::Superuser => self.superuser,
        }
    }

    pub fn set(&mut self, attr: RoleAttr, on: bool) {
        let field = match attr {
            RoleAttr::Login => &mut self.login,
            RoleAttr::Inherit => &mut self.inherit,
            RoleAttr::CreateDb => &mut self.createdb,
            RoleAttr::CreateRole => &mut self.createrole,
            RoleAttr::Replication => &mut self.replication,
            RoleAttr::BypassRls => &mut self.bypassrls,
            RoleAttr::Superuser => &mut self.superuser,
        };
        *field = on;
    }

    /// The attributes that take `from` to `self`, the others `None`. No password.
    fn diff(&self, from: &RoleForm) -> RoleAttrs {
        let flag = |to: bool, was: bool| (to != was).then_some(to);
        RoleAttrs {
            login: flag(self.login, from.login),
            superuser: flag(self.superuser, from.superuser),
            createdb: flag(self.createdb, from.createdb),
            createrole: flag(self.createrole, from.createrole),
            inherit: flag(self.inherit, from.inherit),
            replication: flag(self.replication, from.replication),
            bypassrls: flag(self.bypassrls, from.bypassrls),
            connection_limit: (self.connection_limit != from.connection_limit)
                .then_some(self.connection_limit),
            valid_until: (self.valid_until != from.valid_until).then(|| self.valid_until.clone()),
            password: None,
        }
    }

    /// `form` with the attributes `attrs` names laid on it.
    fn with(mut self, attrs: &RoleAttrs) -> Self {
        let pairs = [
            (attrs.login, RoleAttr::Login),
            (attrs.superuser, RoleAttr::Superuser),
            (attrs.createdb, RoleAttr::CreateDb),
            (attrs.createrole, RoleAttr::CreateRole),
            (attrs.inherit, RoleAttr::Inherit),
            (attrs.replication, RoleAttr::Replication),
            (attrs.bypassrls, RoleAttr::BypassRls),
        ];
        for (value, attr) in pairs {
            if let Some(on) = value {
                self.set(attr, on);
            }
        }
        if let Some(limit) = attrs.connection_limit {
            self.connection_limit = limit;
        }
        if let Some(until) = &attrs.valid_until {
            self.valid_until = until.clone();
        }
        self
    }
}

fn is_empty(attrs: &RoleAttrs) -> bool {
    *attrs == RoleAttrs::default()
}

/// A role as the list and the detail show it: from the host, or a pending `CreateRole`.
#[derive(Clone, Debug, PartialEq)]
pub struct RoleEntry {
    pub role: PgRole,
    /// A pending `CreateRole`, not on the server yet.
    pub new: bool,
}

/// What an add dialog of the panel makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleDialogKind {
    /// A new role: its name, and whether it can log in.
    NewRole,
    /// A parameter of the selected role: its name and value.
    AddParameter,
    /// SQL Server: a login, by name, with a password or from Windows (`flag`), and a default
    /// database.
    NewLogin,
    /// SQL Server: a server role, by name.
    NewServerRole,
    /// SQL Server: a user of the database, by name, for a login or without one, with a default
    /// schema.
    NewUser,
    /// SQL Server: a role of the database, by name.
    NewDatabaseRole,
}

impl RoleDialogKind {
    /// Whether the dialog's field `ix` is masked: the new login's password.
    pub fn masked(self, ix: usize) -> bool {
        self == RoleDialogKind::NewLogin && ix == 1
    }

    /// The dialog's field texts as Save reads them: trimmed, but a masked field as typed. A
    /// password keeps its spaces.
    pub fn field_texts(self, raw: impl IntoIterator<Item = String>) -> Vec<String> {
        raw.into_iter()
            .enumerate()
            .map(|(ix, text)| {
                if self.masked(ix) {
                    text
                } else {
                    text.trim().to_string()
                }
            })
            .collect()
    }

    pub fn title(self) -> &'static str {
        match self {
            RoleDialogKind::NewRole => "New role",
            RoleDialogKind::AddParameter => "Add parameter",
            RoleDialogKind::NewLogin => "Add login",
            RoleDialogKind::NewServerRole => "Add server role",
            RoleDialogKind::NewUser => "Add user",
            RoleDialogKind::NewDatabaseRole => "Add database role",
        }
    }
}

/// The open dialog's own values. Its text fields are widgets, in the interface's box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleDialog {
    pub kind: RoleDialogKind,
    /// New role: LOGIN. New login: from Windows.
    pub flag: bool,
    /// Add parameter: the database it is for. `None`: every database.
    pub database: Option<String>,
    /// Add parameter: the database choice list is open.
    pub db_menu: bool,
    pub error: Option<String>,
}

/// What a wanted `DbAdminApplied` did.
#[derive(Debug, PartialEq, Eq)]
pub enum RolesReply {
    /// It ran: the count of changes it held, now cleared.
    Applied(usize),
    Failed,
}

/// The selected principal of a Roles panel: a PostgreSQL role by its original name (a new role by
/// its pending name), or a SQL Server principal by its kind and name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Pg(String),
    Ms(MsKind, String),
}

/// One connection's Roles panel.
pub struct DbRolesTab {
    pub key: String,
    pub conn: DbConnId,
    /// The `DbRoles` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    /// Whether the roles were asked for at all. A restored panel asks once the list arrives.
    pub requested: bool,
    /// The server's principals (PostgreSQL: its roles), or why they could not be read.
    pub roles: Option<Result<Principals, String>>,
    /// The list's filter, lowercase-matched against the name and the comment.
    pub filter: String,
    /// Built-in `pg_*` roles are listed.
    pub show_builtin: bool,
    /// The selected principal, of the panel's engine.
    pub selected: Option<Selection>,
    pub section: RoleSection,
    /// The pending changes, one engine's: PostgreSQL's roles, or SQL Server's logins, users and
    /// roles. The engine is the principals' ([`Self::accept_roles`]).
    pub batch: TabBatch,
    /// The `DbAdminApply` whose reply is still wanted; `Some` while the batch runs.
    pub admin_request: Option<DbQueryId>,
    pub batch_error: Option<String>,
    /// The destructive-batch question is up.
    pub confirm_apply: bool,
    /// The detail's text fields are built again from the role as it will be.
    pub refill: bool,
    /// Why the Connection limit text is not a number.
    pub limit_error: Option<String>,
    /// The Membership section's "Add to" choice list is open.
    pub member_menu: bool,
    /// New memberships carry the admin option.
    pub member_admin: bool,
    pub dialog: Option<RoleDialog>,
    /// The membership revokes the last Apply ran: the group, the member, and whether only the
    /// admin option went. The next read checks them ([`Self::accept_roles`]).
    pub revoke_checks: Vec<(String, String, bool)>,
    /// What the read after an Apply found still held, for a warning toast. The app takes it.
    pub revoke_note: Option<String>,
    /// The widgets this panel owns, built in `render`. Opaque here.
    pub widgets: Option<Box<dyn Any>>,
}

impl DbRolesTab {
    pub fn new(conn: DbConnId) -> Self {
        Self {
            key: db_roles_key(conn),
            conn,
            request: None,
            requested: false,
            roles: None,
            filter: String::new(),
            show_builtin: false,
            selected: None,
            section: RoleSection::General,
            batch: TabBatch::default(),
            admin_request: None,
            batch_error: None,
            confirm_apply: false,
            refill: true,
            limit_error: None,
            member_menu: false,
            member_admin: false,
            dialog: None,
            revoke_checks: Vec::new(),
            revoke_note: None,
            widgets: None,
        }
    }

    pub fn loading(&self) -> bool {
        self.request.is_some()
    }

    pub fn applying(&self) -> bool {
        self.admin_request.is_some()
    }

    /// The SQL Server principals, once they have arrived.
    pub fn ms_principals(&self) -> Option<&kubiq_db::mssql::MsPrincipals> {
        self.roles.as_ref()?.as_ref().ok()?.as_ms()
    }

    /// The pending batch, whatever its engine.
    pub fn pending(&self) -> &dyn PendingBatch {
        self.batch.pending()
    }

    pub fn pending_mut(&mut self) -> &mut dyn PendingBatch {
        self.batch.pending_mut()
    }

    /// PostgreSQL: the selected role's name.
    pub fn pg_selected(&self) -> Option<&str> {
        match &self.selected {
            Some(Selection::Pg(name)) => Some(name),
            _ => None,
        }
    }

    /// SQL Server: the selected principal's kind and name.
    pub fn ms_selected(&self) -> Option<(MsKind, &str)> {
        match &self.selected {
            Some(Selection::Ms(kind, name)) => Some((*kind, name)),
            _ => None,
        }
    }

    /// Closing the panel loses the pending batch.
    pub fn close_blocked(&self) -> bool {
        !self.pending().is_empty()
    }

    /// SQL Server: every principal, read and pending ([`ms::entries`]).
    pub fn ms_entries(&self) -> Vec<MsEntry> {
        self.ms_principals()
            .map(|p| ms::entries(p, self.batch.ms()))
            .unwrap_or_default()
    }

    /// SQL Server: the list as drawn: built-in principals only when asked, then the filter.
    pub fn ms_listed(&self) -> Vec<MsEntry> {
        let needle = self.filter.trim().to_lowercase();
        self.ms_entries()
            .into_iter()
            .filter(|e| self.show_builtin || !e.builtin)
            .filter(|e| needle.is_empty() || e.name.to_lowercase().contains(&needle))
            .collect()
    }

    pub fn ms_selected_entry(&self) -> Option<MsEntry> {
        let (kind, name) = self.ms_selected()?;
        self.ms_entries()
            .into_iter()
            .find(|e| e.kind == kind && e.name == name)
    }

    /// SQL Server: keep the selection on a principal that exists, else select the first listed.
    pub fn ms_reselect(&mut self) {
        if self.ms_selected_entry().is_none() {
            self.selected = self
                .ms_listed()
                .first()
                .map(|e| Selection::Ms(e.kind, e.name.clone()));
        }
    }

    /// Take a `DbRolesResult`. A reply naming any other request is stale.
    pub fn accept_roles(
        &mut self,
        request: DbQueryId,
        result: Result<Principals, kubiq_proto::db::DbFailure>,
    ) -> bool {
        if self.request != Some(request) {
            return false;
        }
        self.request = None;
        if let Ok(principals) = &result {
            self.batch.engine(principals.as_ms().is_some());
        }
        self.roles = Some(result.map_err(|failure| describe_failure(&failure)));
        let checks = std::mem::take(&mut self.revoke_checks);
        if let Some(Ok(Principals::Pg(roles))) = &self.roles {
            self.revoke_note = still_held(roles, &checks);
        }
        if self.ms_principals().is_some() {
            self.ms_reselect();
            self.refill = true;
            return true;
        }
        if self.selected_entry().is_none() {
            self.selected = self
                .listed()
                .first()
                .map(|e| Selection::Pg(e.role.name.clone()));
        }
        self.refill = true;
        true
    }

    /// Take a `DbAdminApplied`. Success clears the batch (and with it any password). Failure keeps
    /// the batch and names the failing statement, as the preview shows it: the host's own text of
    /// a password statement is never shown.
    pub fn accept_admin(
        &mut self,
        request: DbQueryId,
        result: Result<u32, kubiq_proto::db::DbEditFailure>,
    ) -> Option<RolesReply> {
        if self.admin_request != Some(request) {
            return None;
        }
        self.admin_request = None;
        if let TabBatch::Ms(_) = self.batch {
            return Some(self.accept_ms_admin(result));
        }
        let batch = self.batch.pg();
        match result {
            Ok(_) => {
                let n = batch.len();
                // The selection follows a renamed role.
                let renamed = batch.changes().iter().find_map(|c| match c {
                    PgChange::RenameRole { from, to } if self.pg_selected() == Some(from) => {
                        Some(to.clone())
                    }
                    _ => None,
                });
                self.revoke_checks = batch
                    .batch()
                    .into_iter()
                    .filter_map(|c| match c {
                        PgChange::RevokeMembership { role, member, .. } => {
                            Some((role, member, false))
                        }
                        PgChange::RevokeAdminOption { role, member, .. } => {
                            Some((role, member, true))
                        }
                        _ => None,
                    })
                    .collect();
                if let Some(to) = renamed {
                    self.selected = Some(Selection::Pg(to));
                }
                self.pending_mut().clear();
                self.batch_error = None;
                self.refill = true;
                Some(RolesReply::Applied(n))
            }
            Err(failure) => {
                // The host names the change by its place in the batch as sent.
                self.batch_error = Some(apply_failure(&failure, batch.transactional(), |at| {
                    batch.preview_at(at)
                }));
                Some(RolesReply::Failed)
            }
        }
    }

    /// [`Self::accept_admin`] for a SQL Server batch: success clears it (and with it any
    /// password), failure keeps it and names the failing change by its preview.
    fn accept_ms_admin(
        &mut self,
        result: Result<u32, kubiq_proto::db::DbEditFailure>,
    ) -> RolesReply {
        match result {
            Ok(_) => {
                let n = self.pending().len();
                self.pending_mut().clear();
                self.batch_error = None;
                self.refill = true;
                RolesReply::Applied(n)
            }
            Err(failure) => {
                let batch = self.batch.ms();
                self.batch_error = Some(apply_failure(&failure, batch.transactional(), |at| {
                    batch.preview_at(at)
                }));
                RolesReply::Failed
            }
        }
    }

    /// Every role the host read, then the pending new ones.
    pub fn entries(&self) -> Vec<RoleEntry> {
        let mut out: Vec<RoleEntry> = match &self.roles {
            Some(Ok(Principals::Pg(roles))) => roles
                .iter()
                .map(|role| RoleEntry {
                    role: role.clone(),
                    new: false,
                })
                .collect(),
            _ => Vec::new(),
        };
        out.extend(self.batch.pg().changes().iter().filter_map(|c| match c {
            PgChange::CreateRole { name, attrs } => Some(RoleEntry {
                role: new_role(name, attrs),
                new: true,
            }),
            _ => None,
        }));
        out
    }

    pub fn entry(&self, name: &str) -> Option<RoleEntry> {
        self.entries().into_iter().find(|e| e.role.name == name)
    }

    /// The list as drawn: built-in roles only when asked, then the filter.
    pub fn listed(&self) -> Vec<RoleEntry> {
        let needle = self.filter.trim().to_lowercase();
        self.entries()
            .into_iter()
            .filter(|e| self.show_builtin || !e.role.builtin)
            .filter(|e| {
                needle.is_empty()
                    || e.role.name.to_lowercase().contains(&needle)
                    || e.role
                        .comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(&needle))
            })
            .collect()
    }

    pub fn selected_entry(&self) -> Option<RoleEntry> {
        self.entry(self.pg_selected()?)
    }

    /// Every role name, read and pending.
    pub fn names(&self) -> Vec<String> {
        self.entries().into_iter().map(|e| e.role.name).collect()
    }
}

/// The revokes that `roles`, read after an Apply, still show held, as one note. A revoke
/// removes only the grants it names: another grantor's grant can keep the membership or the
/// admin option. `None`: every revoke took.
fn still_held(roles: &[PgRole], checks: &[(String, String, bool)]) -> Option<String> {
    let by = |grantors: &[String]| {
        if grantors.is_empty() {
            "a grant remains".to_string()
        } else {
            format!("a grant by {} remains", grantors.join(", "))
        }
    };
    let lines: Vec<String> = checks
        .iter()
        .filter_map(|(group, member, admin_only)| {
            let m = roles
                .iter()
                .find(|r| r.name == *member)?
                .member_of
                .iter()
                .find(|m| m.role == *group)?;
            match admin_only {
                false => Some(format!(
                    "{member} is still a member of {group}: {}.",
                    by(&m.grantors)
                )),
                true if m.admin => Some(format!(
                    "{member} still has the admin option in {group}: {}.",
                    by(&m.admin_grantors)
                )),
                true => None,
            }
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// A pending new role as the panel shows it.
fn new_role(name: &str, attrs: &RoleAttrs) -> PgRole {
    let form = RoleForm::default().with(attrs);
    PgRole {
        name: name.to_string(),
        login: form.login,
        superuser: form.superuser,
        createdb: form.createdb,
        createrole: form.createrole,
        inherit: form.inherit,
        replication: form.replication,
        bypassrls: form.bypassrls,
        connection_limit: form.connection_limit,
        valid_until: form.valid_until,
        ..PgRole::default()
    }
}

// ── The edits, on a panel's batch ───────────────────────────────────

/// The attributes `entry` will have.
pub fn form_view(batch: &ChangeBatch, entry: &RoleEntry) -> RoleForm {
    let form = RoleForm::of(&entry.role);
    match batch.get(&Slot::RoleAttrs(entry.role.name.clone())) {
        Some(PgChange::AlterRole { attrs, .. }) if !entry.new => form.with(attrs),
        _ => form,
    }
}

/// Make `entry`'s attributes read as `wanted`. A new role's `CreateRole` is changed in place.
pub fn set_form(batch: &mut ChangeBatch, entry: &RoleEntry, wanted: &RoleForm) {
    let name = entry.role.name.clone();
    if entry.new {
        let password = match batch.get(&Slot::CreateRole(name.clone())) {
            Some(PgChange::CreateRole { attrs, .. }) => attrs.password.clone(),
            _ => return,
        };
        let mut attrs = wanted.diff(&RoleForm::default());
        attrs.password = password;
        batch.set(PgChange::CreateRole { name, attrs });
        return;
    }
    let attrs = wanted.diff(&RoleForm::of(&entry.role));
    batch.put(
        Slot::RoleAttrs(name.clone()),
        (!is_empty(&attrs)).then_some(PgChange::AlterRole { name, attrs }),
    );
}

/// Set (non-empty) or forget (empty) the new password of `entry`.
pub fn set_password(batch: &mut ChangeBatch, entry: &RoleEntry, password: String) {
    let name = entry.role.name.clone();
    let password = (!password.is_empty()).then_some(RolePassword(password));
    if entry.new {
        if let Some(PgChange::CreateRole { attrs, .. }) =
            batch.get(&Slot::CreateRole(name.clone())).cloned()
        {
            let attrs = RoleAttrs { password, ..attrs };
            batch.set(PgChange::CreateRole { name, attrs });
        }
        return;
    }
    batch.put(
        Slot::RolePassword(name.clone()),
        password.map(|password| PgChange::AlterRole {
            name,
            attrs: RoleAttrs {
                password: Some(password),
                ..RoleAttrs::default()
            },
        }),
    );
}

/// Whether a new password is pending for `entry`.
pub fn password_pending(batch: &ChangeBatch, entry: &RoleEntry) -> bool {
    let name = entry.role.name.clone();
    match batch.get(&Slot::CreateRole(name.clone())) {
        Some(PgChange::CreateRole { attrs, .. }) => attrs.password.is_some(),
        _ => batch.has(&Slot::RolePassword(name)),
    }
}

/// The comment `entry` will have.
pub fn comment_view(batch: &ChangeBatch, entry: &RoleEntry) -> Option<String> {
    match batch.get(&Slot::RoleComment(entry.role.name.clone())) {
        Some(PgChange::SetRoleComment { comment, .. }) => comment.clone(),
        _ => entry.role.comment.clone(),
    }
}

pub fn set_comment(batch: &mut ChangeBatch, entry: &RoleEntry, comment: Option<String>) {
    let name = entry.role.name.clone();
    batch.put(
        Slot::RoleComment(name.clone()),
        (comment != entry.role.comment).then_some(PgChange::SetRoleComment { name, comment }),
    );
}

/// The name `entry` will have.
pub fn name_view(batch: &ChangeBatch, entry: &RoleEntry) -> String {
    match batch.get(&Slot::RoleName(entry.role.name.clone())) {
        Some(PgChange::RenameRole { to, .. }) => to.clone(),
        _ => entry.role.name.clone(),
    }
}

/// Rename an existing role. A new role keeps the name it was created with.
pub fn set_name(batch: &mut ChangeBatch, entry: &RoleEntry, to: String) {
    if entry.new {
        return;
    }
    let from = entry.role.name.clone();
    batch.put(
        Slot::RoleName(from.clone()),
        (!to.is_empty() && to != from).then_some(PgChange::RenameRole { from, to }),
    );
}

/// Whether a change names the role `name` anywhere: as itself, as a group or as a member.
fn names_role(change: &PgChange, name: &str) -> bool {
    match change {
        PgChange::CreateRole { name: n, .. }
        | PgChange::AlterRole { name: n, .. }
        | PgChange::DropRole { name: n }
        | PgChange::SetRoleComment { name: n, .. } => n == name,
        PgChange::RenameRole { from, .. } => from == name,
        PgChange::GrantMembership { role, member, .. }
        | PgChange::RevokeMembership { role, member, .. }
        | PgChange::RevokeAdminOption { role, member, .. } => role == name || member == name,
        PgChange::SetRoleParameter { role, .. } => role == name,
        _ => false,
    }
}

/// Drop `entry`, or take a pending drop back. A drop takes the role's other pending changes with
/// it. A new role's drop is the removal of its `CreateRole` and everything that names it.
pub fn toggle_drop(batch: &mut ChangeBatch, entry: &RoleEntry) {
    let name = entry.role.name.clone();
    let slot = Slot::DropRole(name.clone());
    if batch.has(&slot) {
        batch.unset(&slot);
        return;
    }
    let keep: Vec<PgChange> = batch
        .changes()
        .iter()
        .filter(|c| !names_role(c, &name))
        .cloned()
        .collect();
    batch.clear();
    for change in keep {
        batch.set(change);
    }
    if !entry.new {
        batch.set(PgChange::DropRole { name });
    }
}

pub fn drop_pending(batch: &ChangeBatch, entry: &RoleEntry) -> bool {
    batch.has(&Slot::DropRole(entry.role.name.clone()))
}

/// One membership row of the Membership section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRow {
    pub group: String,
    pub admin: bool,
    /// A membership the batch adds.
    pub added: bool,
    /// A membership the batch revokes.
    pub revoked: bool,
    /// The admin option is turned on by the batch.
    pub admin_added: bool,
    /// The admin option is taken back by the batch (`REVOKE ADMIN OPTION FOR`).
    pub admin_revoked: bool,
}

/// The groups `entry` will be a member of, the pending grants and revokes marked.
pub fn membership_view(batch: &ChangeBatch, entry: &RoleEntry) -> Vec<MemberRow> {
    let member = entry.role.name.as_str();
    let pending = |group: &str| batch.get(&Slot::Membership(group.to_string(), member.to_string()));
    let admin_pending =
        |group: &str| batch.has(&Slot::AdminOption(group.to_string(), member.to_string()));
    let mut rows: Vec<MemberRow> = entry
        .role
        .member_of
        .iter()
        .map(|RoleMembership { role, admin, .. }| {
            let (revoked, admin_added, admin_revoked) = match pending(role) {
                Some(PgChange::RevokeMembership { .. }) => (true, false, false),
                Some(PgChange::GrantMembership { admin: true, .. }) => (false, !admin, false),
                _ => (false, false, *admin && admin_pending(role)),
            };
            MemberRow {
                group: role.clone(),
                admin: (*admin || admin_added) && !admin_revoked,
                added: false,
                revoked,
                admin_added,
                admin_revoked,
            }
        })
        .collect();
    for change in batch.changes() {
        if let PgChange::GrantMembership {
            role,
            member: m,
            admin,
        } = change
            && m == member
            && !entry.role.member_of.iter().any(|x| x.role == *role)
        {
            rows.push(MemberRow {
                group: role.clone(),
                admin: *admin,
                added: true,
                revoked: false,
                admin_added: false,
                admin_revoked: false,
            });
        }
    }
    rows
}

/// Add `entry` to `group`. A pending revoke of the same membership is taken back instead.
pub fn add_membership(batch: &mut ChangeBatch, entry: &RoleEntry, group: &str, admin: bool) {
    let member = entry.role.name.clone();
    let slot = Slot::Membership(group.to_string(), member.clone());
    if entry.role.member_of.iter().any(|x| x.role == group) {
        batch.unset(&slot);
        return;
    }
    batch.set(PgChange::GrantMembership {
        role: group.to_string(),
        member,
        admin,
    });
}

/// The row's ×: revoke a membership, take a pending revoke back, or drop a pending grant. The
/// revoke names every grantor the read found (PostgreSQL 16), so every grant goes. A pending
/// revoke of the admin option stays in its own slot, and the undo gives it back.
pub fn toggle_membership(batch: &mut ChangeBatch, entry: &RoleEntry, group: &str) {
    let member = entry.role.name.clone();
    let slot = Slot::Membership(group.to_string(), member.clone());
    let held = entry.role.member_of.iter().find(|x| x.role == group);
    match batch.get(&slot) {
        Some(PgChange::RevokeMembership { .. }) => batch.unset(&slot),
        Some(PgChange::GrantMembership { .. }) if held.is_none() => batch.unset(&slot),
        _ => batch.set(PgChange::RevokeMembership {
            role: group.to_string(),
            member,
            grantors: held.map(|x| x.grantors.clone()).unwrap_or_default(),
        }),
    }
}

/// The row's admin box. A held membership gains the option with a grant and loses it with
/// `REVOKE ADMIN OPTION FOR`, which names every grantor whose grant has the option
/// (PostgreSQL 16). A pending revoke of the whole membership leaves the box alone.
pub fn toggle_admin(batch: &mut ChangeBatch, entry: &RoleEntry, group: &str) {
    let member = entry.role.name.clone();
    let slot = Slot::Membership(group.to_string(), member.clone());
    let admin_slot = Slot::AdminOption(group.to_string(), member.clone());
    let held = entry.role.member_of.iter().find(|x| x.role == group);
    if held.is_some_and(|x| x.admin) {
        if matches!(batch.get(&slot), Some(PgChange::RevokeMembership { .. })) {
            return;
        }
        if batch.has(&admin_slot) {
            batch.unset(&admin_slot);
        } else {
            batch.set(PgChange::RevokeAdminOption {
                role: group.to_string(),
                member,
                grantors: held.map(|x| x.admin_grantors.clone()).unwrap_or_default(),
            });
        }
        return;
    }
    match (held, batch.get(&slot).cloned()) {
        (Some(_), Some(PgChange::GrantMembership { .. })) => batch.unset(&slot),
        (Some(_), Some(_)) => {}
        (Some(_), None) => batch.set(PgChange::GrantMembership {
            role: group.to_string(),
            member,
            admin: true,
        }),
        (None, Some(PgChange::GrantMembership { admin, .. })) => {
            batch.set(PgChange::GrantMembership {
                role: group.to_string(),
                member,
                admin: !admin,
            })
        }
        (None, _) => {}
    }
}

/// One parameter row of the Parameters section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamRow {
    pub name: String,
    pub value: String,
    /// The database the setting is for. `None`: every database.
    pub database: Option<String>,
    /// Set or changed by the batch.
    pub set: bool,
    /// Reset by the batch.
    pub reset: bool,
}

/// `name=value` split at the first `=`.
fn split_param(text: &str) -> (String, String) {
    match text.split_once('=') {
        Some((name, value)) => (name.to_string(), value.to_string()),
        None => (text.to_string(), String::new()),
    }
}

/// The parameters `entry` will have, the pending sets and resets marked.
pub fn parameters_view(batch: &ChangeBatch, entry: &RoleEntry) -> Vec<ParamRow> {
    let role = entry.role.name.clone();
    let mut rows: Vec<ParamRow> = held_parameters(&entry.role)
        .into_iter()
        .map(|(database, name, value)| {
            let slot = Slot::RoleParameter(role.clone(), name.clone(), database.clone());
            let (value, set, reset) = match batch.get(&slot) {
                Some(PgChange::SetRoleParameter { value: Some(v), .. }) => (v.clone(), true, false),
                Some(PgChange::SetRoleParameter { value: None, .. }) => (value, false, true),
                _ => (value, false, false),
            };
            ParamRow {
                name,
                value,
                database,
                set,
                reset,
            }
        })
        .collect();
    for change in batch.changes() {
        if let PgChange::SetRoleParameter {
            role: r,
            name,
            value: Some(value),
            database,
        } = change
            && *r == role
            && !rows
                .iter()
                .any(|row| row.name == *name && row.database == *database)
        {
            rows.push(ParamRow {
                name: name.clone(),
                value: value.clone(),
                database: database.clone(),
                set: true,
                reset: false,
            });
        }
    }
    rows
}

/// Every setting `role` holds: its own, then each database's, as (database, name, value).
fn held_parameters(role: &PgRole) -> Vec<(Option<String>, String, String)> {
    let own = role.parameters.iter().map(|text| {
        let (name, value) = split_param(text);
        (None, name, value)
    });
    let per_db = role.db_parameters.iter().map(|p| {
        let (name, value) = split_param(&p.setting);
        (Some(p.database.clone()), name, value)
    });
    own.chain(per_db).collect()
}

/// The value `role` holds for `name` in `database`, if it holds one.
fn held_value(role: &PgRole, name: &str, database: Option<&str>) -> Option<String> {
    held_parameters(role)
        .into_iter()
        .find(|(d, n, _)| n == name && d.as_deref() == database)
        .map(|(_, _, v)| v)
}

/// Set a parameter of `entry`, in `database` or (`None`) in every database. A value equal to the
/// one it has leaves nothing pending.
pub fn set_parameter(
    batch: &mut ChangeBatch,
    entry: &RoleEntry,
    name: &str,
    value: String,
    database: Option<String>,
) {
    let role = entry.role.name.clone();
    let held = held_value(&entry.role, name, database.as_deref());
    batch.put(
        Slot::RoleParameter(role.clone(), name.to_string(), database.clone()),
        (held.as_deref() != Some(value.as_str())).then(|| PgChange::SetRoleParameter {
            role,
            name: name.to_string(),
            value: Some(value),
            database,
        }),
    );
}

/// The row's ×: reset a held parameter, take a pending reset back, or drop a pending set.
pub fn toggle_parameter(
    batch: &mut ChangeBatch,
    entry: &RoleEntry,
    name: &str,
    database: Option<String>,
) {
    let role = entry.role.name.clone();
    let slot = Slot::RoleParameter(role.clone(), name.to_string(), database.clone());
    let held = held_value(&entry.role, name, database.as_deref()).is_some();
    match batch.get(&slot) {
        Some(PgChange::SetRoleParameter { value: None, .. }) => batch.unset(&slot),
        Some(_) if !held => batch.unset(&slot),
        _ if held => batch.set(PgChange::SetRoleParameter {
            role,
            name: name.to_string(),
            value: None,
            database,
        }),
        _ => {}
    }
}

/// Whether any pending change edits `entry` (the list's dirty mark).
pub fn role_dirty(batch: &ChangeBatch, entry: &RoleEntry) -> bool {
    let name = entry.role.name.as_str();
    batch.changes().iter().any(|c| match slot(c) {
        Slot::Membership(_, member) => member == name,
        _ => names_role(c, name),
    })
}

/// The role's reverse-engineered DDL: `CREATE ROLE` with every attribute, its memberships, its
/// parameters and its comment, rendered as the preview renders. No password is ever in it.
pub fn role_ddl(role: &PgRole) -> String {
    let f = RoleForm::of(role);
    let attrs = RoleAttrs {
        login: Some(f.login),
        superuser: Some(f.superuser),
        createdb: Some(f.createdb),
        createrole: Some(f.createrole),
        inherit: Some(f.inherit),
        replication: Some(f.replication),
        bypassrls: Some(f.bypassrls),
        connection_limit: (f.connection_limit != -1).then_some(f.connection_limit),
        valid_until: f.valid_until.clone().map(Some),
        password: None,
    };
    let mut changes = vec![PgChange::CreateRole {
        name: role.name.clone(),
        attrs,
    }];
    for m in &role.member_of {
        changes.push(PgChange::GrantMembership {
            role: m.role.clone(),
            member: role.name.clone(),
            admin: m.admin,
        });
    }
    for (database, name, value) in held_parameters(role) {
        changes.push(PgChange::SetRoleParameter {
            role: role.name.clone(),
            name,
            value: Some(value),
            database,
        });
    }
    if role.comment.is_some() {
        changes.push(PgChange::SetRoleComment {
            name: role.name.clone(),
            comment: role.comment.clone(),
        });
    }
    changes
        .iter()
        .flat_map(|c| match render(c, Render::Preview) {
            Ok(stmts) => stmts.into_iter().map(|s| format!("{s};")).collect(),
            Err(error) => vec![format!("-- {error}")],
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(name: &str) -> PgRole {
        PgRole {
            name: name.into(),
            login: true,
            inherit: true,
            connection_limit: -1,
            member_of: vec![RoleMembership {
                role: "readers".into(),
                ..RoleMembership::default()
            }],
            parameters: vec!["statement_timeout=5s".into()],
            db_parameters: vec![kubiq_db::pg::RoleDbParameter {
                database: "shop".into(),
                setting: "search_path=\"$user\", app".into(),
            }],
            ..PgRole::default()
        }
    }

    fn held(name: &str) -> RoleEntry {
        RoleEntry {
            role: role(name),
            new: false,
        }
    }

    #[test]
    fn a_key_reads_back_to_its_connection() {
        let conn = DbConnId::generate();
        assert_eq!(db_roles_from_key(&db_roles_key(conn)), Some(conn));
        assert_eq!(db_roles_from_key("db:x"), None);
    }

    #[test]
    fn a_failed_apply_names_the_statement_as_the_preview_shows_it() {
        let mut tab = DbRolesTab::new(DbConnId::generate());
        let entry = held("app");
        set_password(tab.batch.pg_mut().unwrap(), &entry, "s3cret".into());
        let request = DbQueryId::generate();
        tab.admin_request = Some(request);
        let failure = kubiq_proto::db::DbEditFailure {
            index: 0,
            statement: "ALTER ROLE app WITH PASSWORD 's3cret'".into(),
            failure: kubiq_proto::db::DbFailure::new(
                kubiq_proto::db::DbFailureKind::Query,
                "permission denied",
            ),
        };
        assert_eq!(
            tab.accept_admin(request, Err(failure)),
            Some(RolesReply::Failed)
        );
        let error = tab.batch_error.clone().unwrap();
        assert!(!error.contains("s3cret"));
        assert!(error.contains("PASSWORD 'xxxxxx'"));
        tab.admin_request = Some(request);
        assert_eq!(
            tab.accept_admin(request, Ok(1)),
            Some(RolesReply::Applied(1))
        );
        assert!(tab.pending().is_empty() && !tab.close_blocked());
    }

    #[test]
    fn an_attribute_edit_alters_only_what_changed_and_an_edit_back_leaves_nothing() {
        let mut batch = ChangeBatch::default();
        let entry = held("app");
        let mut wanted = form_view(&batch, &entry);
        wanted.createdb = true;
        wanted.connection_limit = 5;
        set_form(&mut batch, &entry, &wanted);
        assert_eq!(
            batch.changes(),
            &[PgChange::AlterRole {
                name: "app".into(),
                attrs: RoleAttrs {
                    createdb: Some(true),
                    connection_limit: Some(5),
                    ..RoleAttrs::default()
                },
            }]
        );
        assert_eq!(form_view(&batch, &entry), wanted);
        set_form(&mut batch, &entry, &RoleForm::of(&entry.role));
        assert!(batch.is_empty());
    }

    #[test]
    fn the_password_is_its_own_change_and_never_shows() {
        let mut batch = ChangeBatch::default();
        let entry = held("app");
        set_password(&mut batch, &entry, "s3cret".into());
        assert!(password_pending(&batch, &entry));
        assert!(!batch.preview_sql().contains("s3cret"));
        assert!(!format!("{batch:?}").contains("s3cret"));
        set_password(&mut batch, &entry, String::new());
        assert!(batch.is_empty());
    }

    #[test]
    fn a_new_role_is_edited_in_its_create() {
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::CreateRole {
            name: "etl".into(),
            attrs: RoleAttrs::default(),
        });
        let entry = RoleEntry {
            role: new_role("etl", &RoleAttrs::default()),
            new: true,
        };
        let mut wanted = form_view(&batch, &entry);
        wanted.login = true;
        set_form(&mut batch, &entry, &wanted);
        set_password(&mut batch, &entry, "pw".into());
        assert_eq!(batch.len(), 1);
        assert_eq!(
            batch.preview_sql(),
            "-- CREATE ROLE etl with a password: runs only through Apply in the Roles panel."
        );
        batch.set(PgChange::GrantMembership {
            role: "readers".into(),
            member: "etl".into(),
            admin: false,
        });
        toggle_drop(&mut batch, &entry);
        assert!(batch.is_empty(), "dropping a new role takes what names it");
    }

    #[test]
    fn memberships_grant_revoke_and_take_back() {
        let mut batch = ChangeBatch::default();
        let entry = held("app");
        toggle_membership(&mut batch, &entry, "readers");
        assert_eq!(
            batch.destructive_targets(),
            vec!["app from readers".to_string()]
        );
        assert!(membership_view(&batch, &entry)[0].revoked);
        toggle_membership(&mut batch, &entry, "readers");
        assert!(batch.is_empty());
        add_membership(&mut batch, &entry, "writers", true);
        let rows = membership_view(&batch, &entry);
        assert_eq!(rows.len(), 2);
        assert!(rows[1].added && rows[1].admin);
        toggle_admin(&mut batch, &entry, "readers");
        assert!(membership_view(&batch, &entry)[0].admin_added);
        toggle_admin(&mut batch, &entry, "readers");
        assert_eq!(batch.len(), 1);
    }

    #[test]
    fn parameters_set_and_reset() {
        let mut batch = ChangeBatch::default();
        let entry = held("app");
        set_parameter(&mut batch, &entry, "statement_timeout", "5s".into(), None);
        assert!(batch.is_empty(), "the value it has");
        set_parameter(&mut batch, &entry, "work_mem", "64MB".into(), None);
        toggle_parameter(&mut batch, &entry, "statement_timeout", None);
        let rows = parameters_view(&batch, &entry);
        assert!(rows[0].reset);
        assert_eq!(rows[1].database.as_deref(), Some("shop"));
        assert!(rows[2].set);
        toggle_parameter(&mut batch, &entry, "work_mem", None);
        toggle_parameter(&mut batch, &entry, "statement_timeout", None);
        assert!(batch.is_empty());
    }

    #[test]
    fn a_per_database_parameter_is_its_own_slot() {
        let mut batch = ChangeBatch::default();
        let entry = held("app");
        // the same name in every database and in one database are two settings
        set_parameter(
            &mut batch,
            &entry,
            "statement_timeout",
            "9s".into(),
            Some("shop".into()),
        );
        assert_eq!(batch.len(), 1);
        assert_eq!(
            batch.preview_sql(),
            "ALTER ROLE app IN DATABASE shop SET statement_timeout = '9s';"
        );
        let rows = parameters_view(&batch, &entry);
        assert_eq!(rows.len(), 3);
        assert!(!rows[0].set, "the role's own value is untouched");
        toggle_parameter(&mut batch, &entry, "search_path", Some("shop".into()));
        assert_eq!(
            batch.preview_sql().lines().last(),
            Some("ALTER ROLE app IN DATABASE shop RESET search_path;")
        );
        toggle_parameter(&mut batch, &entry, "search_path", Some("shop".into()));
        toggle_parameter(&mut batch, &entry, "statement_timeout", Some("shop".into()));
        assert!(batch.is_empty());
    }

    #[test]
    fn a_held_admin_option_is_revoked_without_the_membership() {
        let mut batch = ChangeBatch::default();
        let mut entry = held("app");
        entry.role.member_of[0].admin = true;
        entry.role.member_of[0].grantors = vec!["admin".into(), "boss".into()];
        entry.role.member_of[0].admin_grantors = vec!["boss".into()];
        toggle_admin(&mut batch, &entry, "readers");
        assert_eq!(
            batch.changes(),
            &[PgChange::RevokeAdminOption {
                role: "readers".into(),
                member: "app".into(),
                grantors: vec!["boss".into()],
            }]
        );
        let row = &membership_view(&batch, &entry)[0];
        assert!(row.admin_revoked && !row.admin && !row.revoked);
        assert_eq!(
            batch.destructive_targets(),
            vec!["the admin option of app in readers".to_string()]
        );
        toggle_admin(&mut batch, &entry, "readers");
        assert!(batch.is_empty());
        // a revoke of the membership names every grantor and runs alone; the admin revoke waits
        toggle_admin(&mut batch, &entry, "readers");
        toggle_membership(&mut batch, &entry, "readers");
        assert_eq!(
            batch.batch(),
            vec![PgChange::RevokeMembership {
                role: "readers".into(),
                member: "app".into(),
                grantors: vec!["admin".into(), "boss".into()],
            }]
        );
        assert_eq!(
            batch.destructive_targets(),
            vec!["app from readers".to_string()]
        );
        assert!(membership_view(&batch, &entry)[0].revoked);
        // the box is left alone while the membership revoke is pending
        toggle_admin(&mut batch, &entry, "readers");
        assert_eq!(batch.len(), 2);
        // the undo of the membership revoke gives the admin revoke back
        toggle_membership(&mut batch, &entry, "readers");
        assert!(matches!(
            batch.batch().as_slice(),
            [PgChange::RevokeAdminOption { .. }]
        ));
        assert!(membership_view(&batch, &entry)[0].admin_revoked);
    }

    #[test]
    fn a_revoke_the_read_still_shows_is_named_with_its_grantor() {
        let mut tab = DbRolesTab::new(DbConnId::generate());
        let mut entry = held("app");
        entry.role.member_of[0].admin = true;
        toggle_membership(tab.batch.pg_mut().unwrap(), &entry, "readers");
        let request = DbQueryId::generate();
        tab.admin_request = Some(request);
        assert_eq!(
            tab.accept_admin(request, Ok(1)),
            Some(RolesReply::Applied(1))
        );
        // the read still shows the membership: another grantor's grant
        entry.role.member_of[0].grantors = vec!["boss".into()];
        let read = DbQueryId::generate();
        tab.request = Some(read);
        assert!(tab.accept_roles(read, Ok(Principals::Pg(vec![entry.role.clone()]))));
        assert_eq!(
            tab.revoke_note.as_deref(),
            Some("app is still a member of readers: a grant by boss remains.")
        );
        assert!(tab.revoke_checks.is_empty());
        // a revoke that took leaves no note
        let read = DbQueryId::generate();
        tab.request = Some(read);
        tab.revoke_checks = vec![("readers".into(), "app".into(), false)];
        entry.role.member_of.clear();
        assert!(tab.accept_roles(read, Ok(Principals::Pg(vec![entry.role.clone()]))));
        assert!(tab.revoke_note.is_none());
    }

    #[test]
    fn a_rename_runs_last_and_a_drop_takes_the_rest() {
        let mut batch = ChangeBatch::default();
        let entry = held("app");
        set_name(&mut batch, &entry, "api".into());
        set_comment(&mut batch, &entry, Some("the API".into()));
        let kinds: Vec<Slot> = batch.batch().iter().map(slot).collect();
        assert_eq!(
            kinds,
            vec![
                Slot::RoleComment("app".into()),
                Slot::RoleName("app".into())
            ]
        );
        assert_eq!(name_view(&batch, &entry), "api");
        toggle_drop(&mut batch, &entry);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch.destructive_targets(), vec!["role app".to_string()]);
    }

    #[test]
    fn the_ddl_names_every_attribute_and_no_password() {
        let ddl = role_ddl(&role("app"));
        assert!(ddl.starts_with("CREATE ROLE app WITH LOGIN NOSUPERUSER"));
        assert!(ddl.contains("GRANT readers TO app;"));
        assert!(ddl.contains("ALTER ROLE app SET statement_timeout = '5s';"));
        assert!(ddl.contains("ALTER ROLE app IN DATABASE shop SET search_path = '$user', 'app';"));
    }

    #[test]
    fn a_sql_server_panel_selects_and_applies_its_own_batch() {
        use kubiq_db::mssql::{MsLogin, MsPrincipals};
        let mut tab = DbRolesTab::new(DbConnId::generate());
        let request = DbQueryId::generate();
        tab.request = Some(request);
        let principals = MsPrincipals {
            logins: vec![MsLogin {
                name: "app".into(),
                ..MsLogin::default()
            }],
            database: "shop".into(),
            ..MsPrincipals::default()
        };
        assert!(tab.accept_roles(request, Ok(Principals::Ms(principals))));
        assert_eq!(tab.ms_selected(), Some((MsKind::Login, "app")));
        ms::set_login_password(tab.batch.ms_mut().unwrap(), "app", "s3cret".into());
        assert!(tab.close_blocked() && tab.batch.pg().is_empty());
        assert!(matches!(tab.pending().wire(), kubiq_db::admin::AdminBatch::Ms(c) if c.len() == 1));
        let request = DbQueryId::generate();
        tab.admin_request = Some(request);
        let failure = kubiq_proto::db::DbEditFailure {
            index: 0,
            statement: String::new(),
            failure: kubiq_proto::db::DbFailure::new(
                kubiq_proto::db::DbFailureKind::Query,
                "permission denied",
            ),
        };
        assert_eq!(
            tab.accept_admin(request, Err(failure)),
            Some(RolesReply::Failed)
        );
        let error = tab.batch_error.clone().unwrap();
        assert!(
            error.contains("N'xxxxxx'") && !error.contains("s3cret"),
            "{error}"
        );
        tab.admin_request = Some(request);
        assert_eq!(
            tab.accept_admin(request, Ok(1)),
            Some(RolesReply::Applied(1))
        );
        assert!(!tab.close_blocked());
    }
}
