//! The Logins and users panel of a SQL Server connection, as data: the principals the host read
//! ([`MsPrincipals`]) and the panel's pending [`ChangeBatch<MsChange>`] seen as one list, and the
//! edits that make the batch.
//!
//! The list has two groups. **Server**: the logins, then the server roles. **Database**: the
//! users of the connection's database, then its roles. A pending create shows in its group as
//! "not created yet". A built-in login or user, a fixed role and an application role are listed
//! and not altered or dropped; a fixed role's members still edit.
//!
//! A login's password is never shown, kept or written down. It is in the batch only, as a
//! [`MsPassword`], whose `Debug` and preview are masked.

use kubiq_db::mssql::change::{
    LoginOptions, LoginPassword, LoginSource, MsChange, MsPassword, UserAttrs, UserSource,
};
use kubiq_db::mssql::{MsAuthType, MsLogin, MsLoginType, MsPrincipals, MsUser};

use super::changes::ChangeBatch;
use super::ms_changes::{MsSlot, slot};

/// The four kinds of principal the panel lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MsKind {
    Login,
    ServerRole,
    User,
    DatabaseRole,
}

impl MsKind {
    pub fn noun(self) -> &'static str {
        match self {
            MsKind::Login => "login",
            MsKind::ServerRole => "server role",
            MsKind::User => "user",
            MsKind::DatabaseRole => "database role",
        }
    }

    /// Whether the principal belongs to the server, not to the database.
    pub fn server(self) -> bool {
        matches!(self, MsKind::Login | MsKind::ServerRole)
    }
}

/// One row of the list: a principal the host read, or a pending create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MsEntry {
    pub kind: MsKind,
    pub name: String,
    /// A pending create, not on the server yet.
    pub new: bool,
    /// A built-in login or user, `public` or an application role: not altered or dropped.
    pub builtin: bool,
    /// A fixed role (`sysadmin`, `db_owner`, …): its members edit, the role is not dropped.
    pub fixed: bool,
    /// The row's second line.
    pub meta: String,
    /// An instance user whose SID has no login.
    pub orphaned: bool,
    /// An instance user whose SID matches no login the session sees, when the session cannot
    /// see every login ([`MsUser::orphan_known`]): it may be orphaned, or not.
    pub orphan_unknown: bool,
    /// A disabled login.
    pub disabled: bool,
}

impl MsEntry {
    fn new(kind: MsKind, name: &str, meta: String) -> Self {
        Self {
            kind,
            name: name.to_string(),
            new: false,
            builtin: false,
            fixed: false,
            meta,
            orphaned: false,
            orphan_unknown: false,
            disabled: false,
        }
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// The kind of a login, as the panel names it.
pub fn login_type(kind: MsLoginType) -> &'static str {
    match kind {
        MsLoginType::Sql => "SQL login",
        MsLoginType::WindowsUser => "Windows user",
        MsLoginType::WindowsGroup => "Windows group",
        MsLoginType::ExternalUser => "Entra user",
        MsLoginType::ExternalGroup => "Entra group",
        MsLoginType::Certificate => "Certificate",
        MsLoginType::AsymmetricKey => "Asymmetric key",
    }
}

/// Every principal, read and pending, in list order: logins, server roles, users, database roles.
pub fn entries(p: &MsPrincipals, batch: &ChangeBatch<MsChange>) -> Vec<MsEntry> {
    let created = |kind: MsKind| {
        batch.changes().iter().filter_map(move |c| {
            let name = match (kind, c) {
                (MsKind::Login, MsChange::CreateLogin { name, .. })
                | (MsKind::ServerRole, MsChange::CreateServerRole { name, .. })
                | (MsKind::User, MsChange::CreateUser { name, .. })
                | (MsKind::DatabaseRole, MsChange::CreateRole { name, .. }) => name,
                _ => return None,
            };
            Some(MsEntry {
                new: true,
                ..MsEntry::new(kind, name, "not created yet".into())
            })
        })
    };
    let mut out = Vec::new();
    for login in &p.logins {
        let mut meta = login_type(login.login_type).to_string();
        if let Some(db) = &login.default_database {
            meta.push_str(&format!(" \u{b7} {db}"));
        }
        out.push(MsEntry {
            builtin: login.builtin,
            disabled: login.disabled,
            ..MsEntry::new(MsKind::Login, &login.name, meta)
        });
    }
    out.extend(created(MsKind::Login));
    for role in &p.server_roles {
        let mut meta = plural(role.members.len(), "member");
        if role.fixed {
            meta = format!("fixed \u{b7} {meta}");
        }
        out.push(MsEntry {
            builtin: role.fixed && role.name == "public",
            fixed: role.fixed,
            ..MsEntry::new(MsKind::ServerRole, &role.name, meta)
        });
    }
    out.extend(created(MsKind::ServerRole));
    for user in &p.users {
        let orphaned = user.orphan_known && user.orphaned;
        let unknown = orphan_unknown(user);
        let meta = match (&user.login, orphaned) {
            (_, true) => "orphaned".to_string(),
            (Some(login), _) => format!("login {login}"),
            (None, _) if unknown => "login not visible".to_string(),
            (None, _) => "without login".to_string(),
        };
        out.push(MsEntry {
            builtin: user.builtin,
            orphaned,
            orphan_unknown: unknown,
            ..MsEntry::new(MsKind::User, &user.name, meta)
        });
    }
    out.extend(created(MsKind::User));
    for role in &p.database_roles {
        let meta = if role.app_role {
            "application role".to_string()
        } else if role.fixed {
            format!("fixed \u{b7} {}", plural(role.members.len(), "member"))
        } else {
            plural(role.members.len(), "member")
        };
        out.push(MsEntry {
            builtin: role.app_role || (role.fixed && role.name == "public"),
            fixed: role.fixed,
            ..MsEntry::new(MsKind::DatabaseRole, &role.name, meta)
        });
    }
    out.extend(created(MsKind::DatabaseRole));
    out
}

/// An instance user whose login the session does not see, when it cannot see every login: the
/// user may be orphaned, or its login is hidden from the session.
pub fn orphan_unknown(user: &MsUser) -> bool {
    !user.orphan_known && user.auth == MsAuthType::Instance && user.login.is_none() && !user.builtin
}

/// Whether a principal of the kind's scope is named `name`, read or pending. A login and a
/// server role share the server's names; a user and a role share the database's.
pub fn taken(entries: &[MsEntry], kind: MsKind, name: &str) -> bool {
    entries
        .iter()
        .any(|e| e.kind.server() == kind.server() && e.name.eq_ignore_ascii_case(name))
}

/// The explorer's count of the Logins and users row: the logins and the users that are not
/// built in.
pub fn principal_count(p: &MsPrincipals) -> usize {
    p.logins.iter().filter(|l| !l.builtin).count() + p.users.iter().filter(|u| !u.builtin).count()
}

// ── Logins ──────────────────────────────────────────────────────────

/// A check box of a login's detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginFlag {
    Enabled,
    Policy,
    Expiration,
}

/// What the login editor edits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoginForm {
    pub enabled: bool,
    pub default_database: Option<String>,
    /// SQL logins only.
    pub check_policy: Option<bool>,
    /// SQL logins only.
    pub check_expiration: Option<bool>,
}

impl LoginForm {
    pub fn of(login: &MsLogin) -> Self {
        Self {
            enabled: !login.disabled,
            default_database: login.default_database.clone(),
            check_policy: login.policy_checked,
            check_expiration: login.expiration_checked,
        }
    }
}

/// The login as it will be: `login` with its pending options and enable.
pub fn login_view(batch: &ChangeBatch<MsChange>, login: &MsLogin) -> LoginForm {
    let mut form = LoginForm::of(login);
    if let Some(MsChange::AlterLogin { options, .. }) =
        batch.get(&MsSlot::LoginOptions(login.name.clone()))
    {
        if let Some(db) = &options.default_database {
            form.default_database = Some(db.clone());
        }
        if options.check_policy.is_some() {
            form.check_policy = options.check_policy;
        }
        if options.check_expiration.is_some() {
            form.check_expiration = options.check_expiration;
        }
    }
    if let Some(MsChange::SetLoginEnabled { enabled, .. }) =
        batch.get(&MsSlot::LoginEnabled(login.name.clone()))
    {
        form.enabled = *enabled;
    }
    form
}

/// Make `login` read as `wanted`: one `AlterLogin` with the changed options only, and one
/// `SetLoginEnabled`. An option back to its original is no change.
pub fn set_login(batch: &mut ChangeBatch<MsChange>, login: &MsLogin, wanted: &LoginForm) {
    let was = LoginForm::of(login);
    let differs = |a: &Option<bool>, b: &Option<bool>| (a != b).then_some(*a).flatten();
    let options = LoginOptions {
        default_database: (wanted.default_database != was.default_database)
            .then(|| wanted.default_database.clone())
            .flatten(),
        default_language: None,
        check_policy: differs(&wanted.check_policy, &was.check_policy),
        check_expiration: differs(&wanted.check_expiration, &was.check_expiration),
    };
    batch.put(
        MsSlot::LoginOptions(login.name.clone()),
        (options != LoginOptions::default()).then(|| MsChange::AlterLogin {
            name: login.name.clone(),
            options,
            password: None,
            login_type: Some(login.login_type),
        }),
    );
    batch.put(
        MsSlot::LoginEnabled(login.name.clone()),
        (wanted.enabled != was.enabled).then(|| MsChange::SetLoginEnabled {
            name: login.name.clone(),
            enabled: wanted.enabled,
        }),
    );
}

/// A new password for a SQL login, as its own `AlterLogin`. An empty text takes it back.
pub fn set_login_password(batch: &mut ChangeBatch<MsChange>, name: &str, password: String) {
    batch.put(
        MsSlot::LoginPassword(name.to_string()),
        (!password.is_empty()).then(|| MsChange::AlterLogin {
            name: name.to_string(),
            options: LoginOptions::default(),
            password: Some(LoginPassword {
                password: MsPassword(password),
                must_change: false,
                unlock: false,
            }),
            login_type: Some(MsLoginType::Sql),
        }),
    );
}

pub fn password_pending(batch: &ChangeBatch<MsChange>, name: &str) -> bool {
    batch.has(&MsSlot::LoginPassword(name.to_string()))
}

/// A pending new login: a SQL login with its password, or a Windows login by name.
pub fn create_login(
    batch: &mut ChangeBatch<MsChange>,
    name: &str,
    windows: bool,
    password: String,
    default_database: Option<String>,
) {
    let source = if windows {
        LoginSource::Windows
    } else {
        LoginSource::Password {
            password: MsPassword(password),
            must_change: false,
        }
    };
    batch.set(MsChange::CreateLogin {
        name: name.to_string(),
        source,
        options: LoginOptions {
            default_database,
            ..LoginOptions::default()
        },
    });
}

// ── Users ───────────────────────────────────────────────────────────

/// A user's default schema and login as they will be.
pub fn user_view(batch: &ChangeBatch<MsChange>, user: &MsUser) -> (Option<String>, Option<String>) {
    let (mut schema, mut login) = (user.default_schema.clone(), user.login.clone());
    if let Some(MsChange::AlterUser { attrs, .. }) =
        batch.get(&MsSlot::UserAttrs(user.name.clone()))
    {
        if let Some(s) = &attrs.default_schema {
            schema = s.clone();
        }
        if let Some(l) = &attrs.login {
            login = Some(l.clone());
        }
    }
    (schema, login)
}

/// Make `user` read as `schema` and `login`: one `AlterUser` with what changed. A login names
/// the login whose SID the user takes, the fix of an orphaned user.
pub fn set_user(
    batch: &mut ChangeBatch<MsChange>,
    database: &str,
    user: &MsUser,
    schema: Option<String>,
    login: Option<String>,
) {
    let remap = user.orphaned || login != user.login;
    let attrs = UserAttrs {
        rename: None,
        default_schema: (schema != user.default_schema).then_some(schema),
        login: login.filter(|_| remap),
    };
    batch.put(
        MsSlot::UserAttrs(user.name.clone()),
        (attrs != UserAttrs::default()).then(|| MsChange::AlterUser {
            database: database.to_string(),
            name: user.name.clone(),
            attrs,
        }),
    );
}

/// A pending new user: for a login, or without one.
pub fn create_user(
    batch: &mut ChangeBatch<MsChange>,
    database: &str,
    name: &str,
    login: Option<String>,
    default_schema: Option<String>,
) {
    batch.set(MsChange::CreateUser {
        database: database.to_string(),
        name: name.to_string(),
        source: login.map_or(UserSource::WithoutLogin, UserSource::ForLogin),
        default_schema,
    });
}

// ── Memberships ─────────────────────────────────────────────────────

/// One role in a principal's membership list, or one member in a role's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberCell {
    /// The role, or the member.
    pub name: String,
    /// Member as it will be.
    pub on: bool,
    /// A pending add or drop.
    pub pending: bool,
}

/// The membership slot of a role and a member, on the server or in the database.
fn member_slot(server: bool, role: &str, member: &str) -> MsSlot {
    if server {
        MsSlot::ServerMember(role.into(), member.into())
    } else {
        MsSlot::RoleMember(role.into(), member.into())
    }
}

/// Whether `member` will be a member of `role`, from `held` and the pending change.
pub fn member_view(
    batch: &ChangeBatch<MsChange>,
    server: bool,
    role: &str,
    member: &str,
    held: bool,
) -> MemberCell {
    let (on, pending) = match batch.get(&member_slot(server, role, member)) {
        Some(MsChange::AddServerRoleMember { .. } | MsChange::AddRoleMember { .. }) => (true, true),
        Some(MsChange::DropServerRoleMember { .. } | MsChange::DropRoleMember { .. }) => {
            (false, true)
        }
        _ => (held, false),
    };
    MemberCell {
        name: String::new(),
        on,
        pending,
    }
}

/// Add `member` to `role` or drop it, or take the pending change back. `database` is `None` for
/// a server role.
pub fn toggle_member(
    batch: &mut ChangeBatch<MsChange>,
    database: Option<&str>,
    role: &str,
    member: &str,
    held: bool,
) {
    let slot = member_slot(database.is_none(), role, member);
    if batch.has(&slot) {
        batch.unset(&slot);
        return;
    }
    let (role, member) = (role.to_string(), member.to_string());
    batch.set(match (database, held) {
        (None, false) => MsChange::AddServerRoleMember { role, member },
        (None, true) => MsChange::DropServerRoleMember { role, member },
        (Some(db), false) => MsChange::AddRoleMember {
            database: db.to_string(),
            role,
            member,
        },
        (Some(db), true) => MsChange::DropRoleMember {
            database: db.to_string(),
            role,
            member,
        },
    });
}

/// The server roles of a login, every role but `public` (which holds every login), as they will
/// be.
pub fn login_roles(
    p: &MsPrincipals,
    batch: &ChangeBatch<MsChange>,
    login: &str,
) -> Vec<MemberCell> {
    let mut roles: Vec<(String, bool)> = p
        .server_roles
        .iter()
        .filter(|r| r.name != "public")
        .map(|r| (r.name.clone(), r.members.iter().any(|m| m == login)))
        .collect();
    roles.extend(batch.changes().iter().filter_map(|c| match c {
        MsChange::CreateServerRole { name, .. } => Some((name.clone(), false)),
        _ => None,
    }));
    roles
        .into_iter()
        .map(|(role, held)| MemberCell {
            name: role.clone(),
            ..member_view(batch, true, &role, login, held)
        })
        .collect()
}

/// The database roles of a user, every role but `public` and the application roles, as they
/// will be.
pub fn user_roles(p: &MsPrincipals, batch: &ChangeBatch<MsChange>, user: &str) -> Vec<MemberCell> {
    let mut roles: Vec<(String, bool)> = p
        .database_roles
        .iter()
        .filter(|r| r.name != "public" && !r.app_role)
        .map(|r| (r.name.clone(), r.members.iter().any(|m| m == user)))
        .collect();
    roles.extend(batch.changes().iter().filter_map(|c| match c {
        MsChange::CreateRole { name, .. } => Some((name.clone(), false)),
        _ => None,
    }));
    roles
        .into_iter()
        .map(|(role, held)| MemberCell {
            name: role.clone(),
            ..member_view(batch, false, &role, user, held)
        })
        .collect()
}

/// The members of a role as they will be: the members read, then the pending adds.
pub fn role_members(
    p: &MsPrincipals,
    batch: &ChangeBatch<MsChange>,
    kind: MsKind,
    role: &str,
) -> Vec<MemberCell> {
    let server = kind == MsKind::ServerRole;
    let held: Vec<String> = if server {
        p.server_roles
            .iter()
            .find(|r| r.name == role)
            .map(|r| r.members.clone())
            .unwrap_or_default()
    } else {
        p.database_roles
            .iter()
            .find(|r| r.name == role)
            .map(|r| r.members.clone())
            .unwrap_or_default()
    };
    let mut out: Vec<MemberCell> = held
        .iter()
        .map(|m| MemberCell {
            name: m.clone(),
            ..member_view(batch, server, role, m, true)
        })
        .collect();
    for c in batch.changes() {
        let added = match c {
            MsChange::AddServerRoleMember { role: r, member } if server && r == role => member,
            MsChange::AddRoleMember {
                role: r, member, ..
            } if !server && r == role => member,
            _ => continue,
        };
        if !held.contains(added) {
            out.push(MemberCell {
                name: added.clone(),
                on: true,
                pending: true,
            });
        }
    }
    out
}

// ── Create and drop ─────────────────────────────────────────────────

/// Whether a change names the principal `name` of `kind`, as its subject or as a member.
fn names(change: &MsChange, kind: MsKind, name: &str) -> bool {
    match (kind, slot(change)) {
        (
            MsKind::Login,
            MsSlot::CreateLogin(n)
            | MsSlot::LoginOptions(n)
            | MsSlot::LoginPassword(n)
            | MsSlot::LoginName(n)
            | MsSlot::LoginEnabled(n)
            | MsSlot::DropLogin(n),
        )
        | (MsKind::ServerRole, MsSlot::CreateServerRole(n) | MsSlot::DropServerRole(n))
        | (MsKind::User, MsSlot::CreateUser(n) | MsSlot::UserAttrs(n) | MsSlot::DropUser(n))
        | (MsKind::DatabaseRole, MsSlot::CreateRole(n) | MsSlot::DropRole(n)) => n == name,
        (MsKind::Login | MsKind::ServerRole, MsSlot::ServerMember(r, m))
        | (MsKind::User | MsKind::DatabaseRole, MsSlot::RoleMember(r, m)) => r == name || m == name,
        _ => false,
    }
}

/// Whether a pending change is a membership drop from the role `name` of `kind`.
fn drops_member_of(change: &MsChange, kind: MsKind, name: &str) -> bool {
    match (kind, change) {
        (MsKind::ServerRole, MsChange::DropServerRoleMember { role, .. })
        | (MsKind::DatabaseRole, MsChange::DropRoleMember { role, .. }) => role == name,
        _ => false,
    }
}

/// Drop the principal, or take a pending drop back. A built-in principal or a fixed role is not
/// dropped. A pending new principal goes from the batch, with every change that names it. A drop
/// of an existing one takes its other pending changes with it, since they would act on a
/// principal that is gone. A role is dropped with its members first: SQL Server refuses to drop
/// a role that has members, so the drop adds a member drop for every current member. The undo
/// takes those back.
pub fn toggle_drop(
    batch: &mut ChangeBatch<MsChange>,
    p: &MsPrincipals,
    database: &str,
    entry: &MsEntry,
) {
    if entry.builtin || entry.fixed {
        return;
    }
    let name = entry.name.clone();
    if entry.new {
        batch.retain(|c| !names(c, entry.kind, &name));
        return;
    }
    let drop_slot = match entry.kind {
        MsKind::Login => MsSlot::DropLogin(name.clone()),
        MsKind::ServerRole => MsSlot::DropServerRole(name.clone()),
        MsKind::User => MsSlot::DropUser(name.clone()),
        MsKind::DatabaseRole => MsSlot::DropRole(name.clone()),
    };
    if batch.has(&drop_slot) {
        batch.unset(&drop_slot);
        batch.retain(|c| !drops_member_of(c, entry.kind, &name));
        return;
    }
    // every change on the principal goes, but the member drops of a role stay
    batch.retain(|c| !names(c, entry.kind, &name) || drops_member_of(c, entry.kind, &name));
    let db = database.to_string();
    let members: &[String] = match entry.kind {
        MsKind::ServerRole => p
            .server_roles
            .iter()
            .find(|r| r.name == name)
            .map_or(&[], |r| &r.members),
        MsKind::DatabaseRole => p
            .database_roles
            .iter()
            .find(|r| r.name == name)
            .map_or(&[], |r| &r.members),
        _ => &[],
    };
    for member in members {
        let (role, member) = (name.clone(), member.clone());
        batch.set(if entry.kind == MsKind::ServerRole {
            MsChange::DropServerRoleMember { role, member }
        } else {
            MsChange::DropRoleMember {
                database: db.clone(),
                role,
                member,
            }
        });
    }
    batch.set(match entry.kind {
        MsKind::Login => MsChange::DropLogin { name },
        MsKind::ServerRole => MsChange::DropServerRole { name },
        MsKind::User => MsChange::DropUser { database: db, name },
        MsKind::DatabaseRole => MsChange::DropRole { database: db, name },
    });
}

pub fn drop_pending(batch: &ChangeBatch<MsChange>, entry: &MsEntry) -> bool {
    batch.changes().iter().any(|c| {
        names(c, entry.kind, &entry.name)
            && matches!(
                c,
                MsChange::DropLogin { .. }
                    | MsChange::DropServerRole { .. }
                    | MsChange::DropUser { .. }
                    | MsChange::DropRole { .. }
            )
    })
}

/// Whether anything is pending on the principal.
pub fn dirty(batch: &ChangeBatch<MsChange>, entry: &MsEntry) -> bool {
    batch
        .changes()
        .iter()
        .any(|c| names(c, entry.kind, &entry.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::mssql::{MsDatabaseRole, MsServerRole};

    fn principals() -> MsPrincipals {
        MsPrincipals {
            logins: vec![
                MsLogin {
                    name: "app".into(),
                    default_database: Some("shop".into()),
                    policy_checked: Some(true),
                    expiration_checked: Some(false),
                    server_roles: vec!["dbcreator".into()],
                    ..MsLogin::default()
                },
                MsLogin {
                    name: "##MS_PolicyTsqlExecutionLogin##".into(),
                    builtin: true,
                    ..MsLogin::default()
                },
            ],
            server_roles: vec![
                MsServerRole {
                    name: "public".into(),
                    fixed: true,
                    members: vec![],
                },
                MsServerRole {
                    name: "dbcreator".into(),
                    fixed: true,
                    members: vec!["app".into()],
                },
            ],
            database: "shop".into(),
            users: vec![
                MsUser {
                    name: "app".into(),
                    login: Some("app".into()),
                    ..MsUser::default()
                },
                MsUser {
                    name: "old".into(),
                    auth: MsAuthType::Instance,
                    orphaned: true,
                    orphan_known: true,
                    ..MsUser::default()
                },
                MsUser {
                    name: "dbo".into(),
                    builtin: true,
                    ..MsUser::default()
                },
            ],
            database_roles: vec![MsDatabaseRole {
                name: "db_datareader".into(),
                fixed: true,
                members: vec!["app".into()],
                ..MsDatabaseRole::default()
            }],
            logins_hidden: false,
        }
    }

    #[test]
    fn the_list_holds_both_groups_and_the_pending_creates() {
        let p = principals();
        let mut batch = ChangeBatch::<MsChange>::default();
        create_login(&mut batch, "report", false, "s3cret".into(), None);
        create_user(&mut batch, "shop", "report", Some("report".into()), None);
        let list = entries(&p, &batch);
        let names: Vec<(MsKind, &str, bool)> = list
            .iter()
            .map(|e| (e.kind, e.name.as_str(), e.new))
            .collect();
        assert_eq!(names[2], (MsKind::Login, "report", true));
        assert_eq!(names[3].0, MsKind::ServerRole);
        assert!(names.contains(&(MsKind::User, "report", true)));
        let old = list.iter().find(|e| e.name == "old").unwrap();
        assert!(old.orphaned && old.meta == "orphaned");
        assert!(
            taken(&list, MsKind::ServerRole, "APP"),
            "a login takes the name"
        );
        assert!(!taken(&list, MsKind::DatabaseRole, "nobody"));
        assert_eq!(principal_count(&p), 3);
        // the password never shows
        assert!(!batch.preview_sql().contains("s3cret"));
        assert!(!format!("{batch:?}").contains("s3cret"));
        // a new principal goes with what names it
        let report = list
            .iter()
            .find(|e| e.name == "report" && e.kind == MsKind::Login);
        toggle_drop(&mut batch, &p, "shop", report.unwrap());
        assert_eq!(batch.len(), 1);
    }

    #[test]
    fn login_options_and_enable_are_separate_changes() {
        let p = principals();
        let login = &p.logins[0];
        let mut batch = ChangeBatch::<MsChange>::default();
        let mut form = login_view(&batch, login);
        form.enabled = false;
        form.check_expiration = Some(true);
        set_login(&mut batch, login, &form);
        assert_eq!(batch.len(), 2);
        assert_eq!(login_view(&batch, login), form);
        let sql = batch.preview_sql();
        assert!(sql.contains("ALTER LOGIN [app] DISABLE"), "{sql}");
        assert!(
            sql.contains("CHECK_EXPIRATION = ON") && !sql.contains("CHECK_POLICY"),
            "{sql}"
        );
        assert_eq!(
            batch.destructive_targets(),
            ["the connections of login app"]
        );
        set_login(&mut batch, login, &LoginForm::of(login));
        assert!(batch.is_empty());
        set_login_password(&mut batch, "app", "n3w".into());
        assert!(password_pending(&batch, "app"));
        assert!(
            batch
                .preview_sql()
                .starts_with("-- ALTER LOGIN [app] with a password")
        );
        assert!(batch.preview()[0].1.as_ref().unwrap()[0].contains("N'xxxxxx'"));
        set_login_password(&mut batch, "app", String::new());
        assert!(batch.is_empty());
    }

    #[test]
    fn memberships_toggle_and_show_pending() {
        let p = principals();
        let mut batch = ChangeBatch::<MsChange>::default();
        assert_eq!(
            login_roles(&p, &batch, "app"),
            [MemberCell {
                name: "dbcreator".into(),
                on: true,
                pending: false
            }]
        );
        toggle_member(&mut batch, None, "dbcreator", "app", true);
        assert!(batch.preview_sql().contains("DROP MEMBER [app]"));
        assert!(!login_roles(&p, &batch, "app")[0].on);
        toggle_member(&mut batch, None, "dbcreator", "app", true);
        assert!(batch.is_empty());
        toggle_member(&mut batch, Some("shop"), "db_datareader", "old", false);
        let members = role_members(&p, &batch, MsKind::DatabaseRole, "db_datareader");
        assert_eq!(members.len(), 2);
        assert!(members[1].on && members[1].pending && members[1].name == "old");
        assert!(user_roles(&p, &batch, "old")[0].on);
    }

    #[test]
    fn an_orphaned_user_is_mapped_to_a_login() {
        let p = principals();
        let old = &p.users[1];
        let mut batch = ChangeBatch::<MsChange>::default();
        set_user(&mut batch, "shop", old, None, Some("app".into()));
        assert!(
            batch.preview_sql().contains("LOGIN = [app]"),
            "{}",
            batch.preview_sql()
        );
        assert_eq!(user_view(&batch, old), (None, Some("app".into())));
        set_user(&mut batch, "shop", old, None, None);
        assert!(batch.is_empty());
        let app = &p.users[0];
        set_user(
            &mut batch,
            "shop",
            app,
            Some("sales".into()),
            app.login.clone(),
        );
        assert!(batch.preview_sql().contains("DEFAULT_SCHEMA = [sales]"));
        assert!(!batch.preview_sql().contains("LOGIN ="));
    }

    #[test]
    fn a_drop_takes_the_principals_other_changes() {
        let p = principals();
        let mut batch = ChangeBatch::<MsChange>::default();
        set_login_password(&mut batch, "app", "x".into());
        let entry = entries(&p, &batch)
            .into_iter()
            .find(|e| e.kind == MsKind::Login && e.name == "app")
            .unwrap();
        toggle_drop(&mut batch, &p, "shop", &entry);
        assert!(drop_pending(&batch, &entry) && batch.len() == 1 && dirty(&batch, &entry));
        assert_eq!(batch.destructive_targets(), ["login app"]);
        toggle_drop(&mut batch, &p, "shop", &entry);
        assert!(batch.is_empty());
    }

    #[test]
    fn a_role_is_dropped_after_its_members() {
        let mut p = principals();
        p.database_roles.push(MsDatabaseRole {
            name: "sales".into(),
            members: vec!["app".into(), "old".into()],
            ..MsDatabaseRole::default()
        });
        let mut batch = ChangeBatch::<MsChange>::default();
        // a member drop made before the role's drop stays
        toggle_member(&mut batch, Some("shop"), "sales", "app", true);
        toggle_member(&mut batch, Some("shop"), "sales", "nobody", false);
        let entry = entries(&p, &batch)
            .into_iter()
            .find(|e| e.kind == MsKind::DatabaseRole && e.name == "sales")
            .unwrap();
        toggle_drop(&mut batch, &p, "shop", &entry);
        let sql = batch.preview_sql();
        let members = sql.matches("DROP MEMBER").count();
        assert_eq!(members, 2, "{sql}");
        assert!(!sql.contains("ADD MEMBER"), "{sql}");
        assert!(sql.find("DROP MEMBER").unwrap() < sql.find("DROP ROLE").unwrap());
        // the undo takes the member drops back with the role's drop
        toggle_drop(&mut batch, &p, "shop", &entry);
        assert!(batch.is_empty(), "{:?}", batch.changes());
    }

    #[test]
    fn an_orphan_the_session_cannot_prove_is_unknown() {
        let mut p = principals();
        p.users[1].orphan_known = false;
        p.users[1].orphaned = false;
        let batch = ChangeBatch::<MsChange>::default();
        let old = entries(&p, &batch)
            .into_iter()
            .find(|e| e.name == "old")
            .unwrap();
        assert!(!old.orphaned && old.orphan_unknown);
        assert_eq!(old.meta, "login not visible");
        // an orphan flag without the knowledge is not believed
        p.users[1].orphaned = true;
        let old = entries(&p, &batch)
            .into_iter()
            .find(|e| e.name == "old")
            .unwrap();
        assert!(!old.orphaned && old.orphan_unknown);
    }
}
