//! The SQL Server advanced mode's edits: one structured change per user action, rendered to
//! T-SQL by a pure function. The counterpart of [`crate::pg::change`], with the same rules.
//!
//! A change travels as a structure and never as rendered SQL: the interface renders it for the
//! preview with [`render`], and the host renders it again to run it, so the host stays
//! authoritative. A batch is a `Vec<MsChange>`.
//!
//! # Database
//!
//! No statement here is `USE`. A statement that takes a three-part name gets one
//! (`ALTER TABLE [db].[s].[t]`, `CREATE INDEX … ON [db].[s].[t]`). A database-scoped statement
//! that takes no three-part name (`GRANT`, `ALTER AUTHORIZATION`, `CREATE USER`, `ALTER ROLE`, …)
//! runs as `EXEC [db].sys.sp_executesql N'…'`, which runs it in that database. A system procedure
//! runs as `[db].sys.sp_rename`. An empty database is the session's current one, and the
//! statement goes unwrapped.
//!
//! # Run order and transaction
//!
//! [`run_order`] puts a batch in phases, stable inside each phase: logins and server roles first,
//! then database principals, then the table changes in the user's order, then permissions, then
//! the drops in reverse dependency order (a membership before its role, a user before its login).
//! [`render_batch`] renders in that order, and the host runs in that order.
//!
//! Every change in this set can run in a user transaction (§2.2 item 7): table DDL, index DDL,
//! `sp_rename`, extended properties, login and server-role DDL, users, roles and permissions. A
//! batch runs as one transaction with `XACT_ABORT ON`, on the driver. The exception is a
//! resumable `CREATE INDEX` (`RESUMABLE = ON`), which SQL Server refuses inside a user
//! transaction: [`validate_batch`] keeps it alone in its batch, and [`batch_is_transactional`]
//! answers false for it. The statements outside this set that cannot run in a transaction
//! (`BACKUP`, `RESTORE`, `CREATE DATABASE`, most `ALTER DATABASE`) are not changes.

use std::fmt;

use super::version::MsServer;
use super::{COLUMN_PERMISSIONS, TABLE_PERMISSIONS, quote_ident, quote_literal};
pub use crate::pg::change::Render;

use serde::{Deserialize, Serialize};

/// The table a table-level change acts on. An empty `database` is the session's current one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableTarget {
    pub database: String,
    pub schema: String,
    pub name: String,
}

/// An identity column's seed and increment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentitySpec {
    pub seed: i64,
    pub increment: i64,
}

/// A new column.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: String,
    /// The type as T-SQL (`nvarchar(40)`, `decimal(10,2)`, `dbo.Phone`). Ignored for a computed
    /// column.
    pub data_type: String,
    pub not_null: bool,
    /// The default as an expression. It becomes a named DEFAULT constraint.
    pub default: Option<String>,
    /// The default constraint's name. `None` is `DF_<table>_<column>`.
    pub default_name: Option<String>,
    pub identity: Option<IdentitySpec>,
    /// A computed column's expression.
    pub computed: Option<String>,
    pub persisted: bool,
    pub collation: Option<String>,
    pub sparse: bool,
    pub comment: Option<String>,
}

/// A new index. SQL Server indexes plain columns only, never expressions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    pub name: String,
    pub unique: bool,
    pub clustered: bool,
    /// Column names, each with an optional `ASC` or `DESC`.
    pub columns: Vec<String>,
    /// The `INCLUDE` columns of a nonclustered index.
    pub include: Vec<String>,
    /// A filtered index's predicate.
    pub filter: Option<String>,
    /// 1 to 100.
    pub fill_factor: Option<u8>,
    /// `ONLINE = ON`: Enterprise, Developer or Azure ([`check_server`]).
    pub online: bool,
    /// `RESUMABLE = ON`, with `ONLINE = ON`: SQL Server 2019 or Azure. It cannot run inside a
    /// transaction.
    pub resumable: bool,
}

/// A login password. Its `Debug` and the preview never show it: [`render`] writes `N'xxxxxx'`
/// for [`Render::Preview`] and the text for [`Render::Run`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsPassword(pub String);

impl fmt::Debug for MsPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MsPassword(..)")
    }
}

/// How a new login authenticates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginSource {
    /// A SQL login. `must_change` needs `CHECK_EXPIRATION = ON`.
    Password {
        password: MsPassword,
        must_change: bool,
    },
    /// `FROM WINDOWS`: the name is `DOMAIN\user` or `DOMAIN\group`.
    Windows,
    /// `FROM EXTERNAL PROVIDER`: a Microsoft Entra principal.
    External,
}

/// A login's options. `None` leaves the option as it is (or at the server default on create).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginOptions {
    pub default_database: Option<String>,
    pub default_language: Option<String>,
    /// SQL logins only.
    pub check_policy: Option<bool>,
    /// SQL logins only. `ON` needs `CHECK_POLICY = ON`.
    pub check_expiration: Option<bool>,
}

/// A new password for an existing SQL login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginPassword {
    pub password: MsPassword,
    pub must_change: bool,
    /// Unlock a login locked out by the password policy.
    pub unlock: bool,
}

/// What a new database user maps to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserSource {
    /// `FOR LOGIN [l]`.
    ForLogin(String),
    /// `WITHOUT LOGIN`.
    WithoutLogin,
    /// `FROM EXTERNAL PROVIDER`.
    External,
}

/// A user's attributes. `None` leaves the attribute as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserAttrs {
    /// `NAME = [n]`.
    pub rename: Option<String>,
    /// `DEFAULT_SCHEMA = [s]`; `Some(None)` is `DEFAULT_SCHEMA = NULL`.
    pub default_schema: Option<Option<String>>,
    /// `LOGIN = [l]`: maps the user to the login's SID, the fix of an orphaned user.
    pub login: Option<String>,
}

/// One edit. Table-level changes name their table; principal changes name their principal, and
/// a database principal its database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MsChange {
    // ── Table ────────────────────────────────────────────────────────
    /// `sp_rename … 'OBJECT'`.
    RenameTable {
        table: TableTarget,
        to: String,
    },
    /// `ALTER AUTHORIZATION ON OBJECT::`. `None` is `SCHEMA OWNER`.
    SetOwner {
        table: TableTarget,
        owner: Option<String>,
    },
    /// `MS_Description`; `None` drops it.
    SetTableComment {
        table: TableTarget,
        comment: Option<String>,
    },
    // ── Columns ──────────────────────────────────────────────────────
    AddColumn {
        table: TableTarget,
        column: ColumnDef,
    },
    /// A column with a default needs its DEFAULT constraint dropped first
    /// ([`MsChange::SetColumnDefault`] with `default: None`).
    DropColumn {
        table: TableTarget,
        name: String,
    },
    /// `sp_rename … 'COLUMN'`.
    RenameColumn {
        table: TableTarget,
        from: String,
        to: String,
    },
    /// `ALTER COLUMN` restates the type, the nullability and the collation together: a type
    /// change and a NOT NULL change are both this.
    AlterColumn {
        table: TableTarget,
        name: String,
        data_type: String,
        not_null: bool,
        collation: Option<String>,
    },
    /// Drops the DEFAULT constraint `drop` (when `Some`), then adds `default` as a constraint
    /// named `name` (`None` is `DF_<table>_<column>`).
    SetColumnDefault {
        table: TableTarget,
        column: String,
        drop: Option<String>,
        default: Option<String>,
        name: Option<String>,
    },
    SetColumnComment {
        table: TableTarget,
        name: String,
        comment: Option<String>,
    },
    // ── Constraints and indexes ──────────────────────────────────────
    /// `definition` is the body (`PRIMARY KEY CLUSTERED (id)`, `CHECK (qty > 0)`,
    /// `FOREIGN KEY (c) REFERENCES dbo.t (id)`). `nocheck` adds it `WITH NOCHECK`, untrusted.
    AddConstraint {
        table: TableTarget,
        name: Option<String>,
        definition: String,
        nocheck: bool,
    },
    DropConstraint {
        table: TableTarget,
        name: String,
    },
    /// `WITH CHECK CHECK CONSTRAINT`: validates the rows and makes the constraint trusted.
    CheckConstraint {
        table: TableTarget,
        name: String,
    },
    CreateIndex {
        table: TableTarget,
        index: IndexDef,
    },
    DropIndex {
        table: TableTarget,
        name: String,
    },
    /// `sp_rename … 'INDEX'`.
    RenameIndex {
        table: TableTarget,
        from: String,
        to: String,
    },
    // ── Permissions ──────────────────────────────────────────────────
    /// `permissions` are keywords from [`TABLE_PERMISSIONS`]. `columns` makes it a column
    /// permission (`SELECT`, `UPDATE` and `REFERENCES` only).
    Grant {
        table: TableTarget,
        grantee: String,
        permissions: Vec<String>,
        columns: Vec<String>,
        with_grant: bool,
    },
    Deny {
        table: TableTarget,
        grantee: String,
        permissions: Vec<String>,
        columns: Vec<String>,
        cascade: bool,
    },
    /// Removes a grant or a deny. `grant_option_only` keeps the grant and removes its grant
    /// option.
    Revoke {
        table: TableTarget,
        grantee: String,
        permissions: Vec<String>,
        columns: Vec<String>,
        grant_option_only: bool,
        cascade: bool,
    },
    // ── Logins and server roles ──────────────────────────────────────
    CreateLogin {
        name: String,
        source: LoginSource,
        options: LoginOptions,
    },
    /// The options statement, then the password statement.
    AlterLogin {
        name: String,
        options: LoginOptions,
        password: Option<LoginPassword>,
    },
    RenameLogin {
        from: String,
        to: String,
    },
    SetLoginEnabled {
        name: String,
        enabled: bool,
    },
    DropLogin {
        name: String,
    },
    CreateServerRole {
        name: String,
        owner: Option<String>,
    },
    DropServerRole {
        name: String,
    },
    AddServerRoleMember {
        role: String,
        member: String,
    },
    DropServerRoleMember {
        role: String,
        member: String,
    },
    // ── Users and database roles ─────────────────────────────────────
    CreateUser {
        database: String,
        name: String,
        source: UserSource,
        default_schema: Option<String>,
    },
    AlterUser {
        database: String,
        name: String,
        attrs: UserAttrs,
    },
    DropUser {
        database: String,
        name: String,
    },
    CreateRole {
        database: String,
        name: String,
        owner: Option<String>,
    },
    DropRole {
        database: String,
        name: String,
    },
    AddRoleMember {
        database: String,
        role: String,
        member: String,
    },
    DropRoleMember {
        database: String,
        role: String,
        member: String,
    },
}

/// Whether the change's [`Render::Run`] text carries a secret (a login password). The host logs
/// and reports the [`Render::Preview`] text of such a change.
pub fn carries_secret(change: &MsChange) -> bool {
    matches!(
        change,
        MsChange::CreateLogin {
            source: LoginSource::Password { .. },
            ..
        } | MsChange::AlterLogin {
            password: Some(_),
            ..
        }
    )
}

/// The statements one change renders to, each without a trailing `;`. An invalid change (an
/// empty name, a type that is not a type, an expression with a `;`) is an error that names the
/// field.
pub fn render(change: &MsChange, mode: Render) -> Result<Vec<String>, String> {
    use MsChange::*;
    let one = |s: String| Ok(vec![s]);
    match change {
        RenameTable { table, to } => one(rename(
            &table.database,
            &format!(
                "{}.{}",
                ident("schema", &table.schema)?,
                ident("table name", &table.name)?
            ),
            &nonempty("new table name", to)?,
            "OBJECT",
        )),
        SetOwner { table, owner } => {
            let to = match owner {
                Some(o) => ident("owner", o)?,
                None => "SCHEMA OWNER".to_string(),
            };
            one(in_db(
                &table.database,
                format!("ALTER AUTHORIZATION ON OBJECT::{} TO {to}", local(table)?),
            ))
        }
        SetTableComment { table, comment } => one(description(table, None, comment)?),
        AddColumn { table, column } => {
            let t = tbl(table)?;
            let mut out = vec![format!(
                "ALTER TABLE {t} ADD {}",
                column_def(table, column)?
            )];
            if let Some(comment) = &column.comment {
                out.push(description(
                    table,
                    Some(&column.name),
                    &Some(comment.clone()),
                )?);
            }
            Ok(out)
        }
        DropColumn { table, name } => one(format!(
            "ALTER TABLE {} DROP COLUMN {}",
            tbl(table)?,
            ident("column name", name)?
        )),
        RenameColumn { table, from, to } => one(rename(
            &table.database,
            &format!(
                "{}.{}.{}",
                ident("schema", &table.schema)?,
                ident("table name", &table.name)?,
                ident("column name", from)?
            ),
            &nonempty("new column name", to)?,
            "COLUMN",
        )),
        AlterColumn {
            table,
            name,
            data_type: ty,
            not_null,
            collation,
        } => {
            let mut sql = format!(
                "ALTER TABLE {} ALTER COLUMN {} {}",
                tbl(table)?,
                ident("column name", name)?,
                data_type("data type", ty)?
            );
            if let Some(c) = collation {
                sql.push_str(&format!(" COLLATE {}", collation_name(c)?));
            }
            sql.push_str(if *not_null { " NOT NULL" } else { " NULL" });
            one(sql)
        }
        SetColumnDefault {
            table,
            column,
            drop,
            default,
            name,
        } => {
            let t = tbl(table)?;
            let col = ident("column name", column)?;
            let mut out = Vec::new();
            if let Some(old) = drop {
                out.push(format!(
                    "ALTER TABLE {t} DROP CONSTRAINT {}",
                    ident("default name", old)?
                ));
            }
            if let Some(expr_text) = default {
                let n = default_name(table, column, name.as_deref())?;
                out.push(format!(
                    "ALTER TABLE {t} ADD CONSTRAINT {n} DEFAULT ({}) FOR {col}",
                    expr("default", expr_text)?
                ));
            }
            if out.is_empty() {
                return Err("default: nothing to change".into());
            }
            Ok(out)
        }
        SetColumnComment {
            table,
            name,
            comment,
        } => {
            nonempty("column name", name)?;
            one(description(table, Some(name), comment)?)
        }
        AddConstraint {
            table,
            name,
            definition,
            nocheck,
        } => {
            let named = match name {
                Some(n) => format!("CONSTRAINT {} ", ident("constraint name", n)?),
                None => String::new(),
            };
            one(format!(
                "ALTER TABLE {}{} ADD {named}{}",
                tbl(table)?,
                if *nocheck { " WITH NOCHECK" } else { "" },
                fragment("definition", definition)?
            ))
        }
        DropConstraint { table, name } => one(format!(
            "ALTER TABLE {} DROP CONSTRAINT {}",
            tbl(table)?,
            ident("constraint name", name)?
        )),
        CheckConstraint { table, name } => one(format!(
            "ALTER TABLE {} WITH CHECK CHECK CONSTRAINT {}",
            tbl(table)?,
            ident("constraint name", name)?
        )),
        CreateIndex { table, index } => one(create_index(table, index)?),
        DropIndex { table, name } => one(format!(
            "DROP INDEX {} ON {}",
            ident("index name", name)?,
            tbl(table)?
        )),
        RenameIndex { table, from, to } => one(rename(
            &table.database,
            &format!(
                "{}.{}.{}",
                ident("schema", &table.schema)?,
                ident("table name", &table.name)?,
                ident("index name", from)?
            ),
            &nonempty("new index name", to)?,
            "INDEX",
        )),
        Grant {
            table,
            grantee,
            permissions,
            columns,
            with_grant,
        } => one(in_db(
            &table.database,
            format!(
                "GRANT {} ON OBJECT::{} TO {}{}",
                permission_list(permissions, columns)?,
                local(table)?,
                ident("grantee", grantee)?,
                if *with_grant {
                    " WITH GRANT OPTION"
                } else {
                    ""
                }
            ),
        )),
        Deny {
            table,
            grantee,
            permissions,
            columns,
            cascade,
        } => one(in_db(
            &table.database,
            format!(
                "DENY {} ON OBJECT::{} TO {}{}",
                permission_list(permissions, columns)?,
                local(table)?,
                ident("grantee", grantee)?,
                if *cascade { " CASCADE" } else { "" }
            ),
        )),
        Revoke {
            table,
            grantee,
            permissions,
            columns,
            grant_option_only,
            cascade,
        } => one(in_db(
            &table.database,
            format!(
                "REVOKE {}{} ON OBJECT::{} FROM {}{}",
                if *grant_option_only {
                    "GRANT OPTION FOR "
                } else {
                    ""
                },
                permission_list(permissions, columns)?,
                local(table)?,
                ident("grantee", grantee)?,
                if *cascade { " CASCADE" } else { "" }
            ),
        )),
        CreateLogin {
            name,
            source,
            options,
        } => {
            let name = ident("login name", name)?;
            let mut with = Vec::new();
            let head = match source {
                LoginSource::Password {
                    password,
                    must_change,
                } => {
                    if *must_change
                        && (options.check_expiration != Some(true)
                            || options.check_policy == Some(false))
                    {
                        return Err(
                            "must change: needs CHECK_POLICY and CHECK_EXPIRATION on".into()
                        );
                    }
                    with.push(format!(
                        "PASSWORD = {}{}",
                        secret(password, mode)?,
                        if *must_change { " MUST_CHANGE" } else { "" }
                    ));
                    format!("CREATE LOGIN {name}")
                }
                LoginSource::Windows => format!("CREATE LOGIN {name} FROM WINDOWS"),
                LoginSource::External => format!("CREATE LOGIN {name} FROM EXTERNAL PROVIDER"),
            };
            let sql_login = matches!(source, LoginSource::Password { .. });
            with.extend(login_options(options, sql_login)?);
            one(if with.is_empty() {
                head
            } else {
                format!("{head} WITH {}", with.join(", "))
            })
        }
        AlterLogin {
            name,
            options,
            password,
        } => {
            let name = ident("login name", name)?;
            let mut out = Vec::new();
            let opts = login_options(options, true)?;
            if !opts.is_empty() {
                out.push(format!("ALTER LOGIN {name} WITH {}", opts.join(", ")));
            }
            if let Some(p) = password {
                out.push(format!(
                    "ALTER LOGIN {name} WITH PASSWORD = {}{}{}",
                    secret(&p.password, mode)?,
                    if p.must_change { " MUST_CHANGE" } else { "" },
                    if p.unlock { " UNLOCK" } else { "" }
                ));
            }
            if out.is_empty() {
                return Err("login options: nothing to change".into());
            }
            Ok(out)
        }
        RenameLogin { from, to } => one(format!(
            "ALTER LOGIN {} WITH NAME = {}",
            ident("login name", from)?,
            ident("new login name", to)?
        )),
        SetLoginEnabled { name, enabled } => one(format!(
            "ALTER LOGIN {} {}",
            ident("login name", name)?,
            if *enabled { "ENABLE" } else { "DISABLE" }
        )),
        DropLogin { name } => one(format!("DROP LOGIN {}", ident("login name", name)?)),
        CreateServerRole { name, owner } => {
            let mut sql = format!("CREATE SERVER ROLE {}", ident("role name", name)?);
            if let Some(o) = owner {
                sql.push_str(&format!(" AUTHORIZATION {}", ident("owner", o)?));
            }
            one(sql)
        }
        DropServerRole { name } => one(format!("DROP SERVER ROLE {}", ident("role name", name)?)),
        AddServerRoleMember { role, member } => one(format!(
            "ALTER SERVER ROLE {} ADD MEMBER {}",
            ident("role name", role)?,
            ident("member name", member)?
        )),
        DropServerRoleMember { role, member } => one(format!(
            "ALTER SERVER ROLE {} DROP MEMBER {}",
            ident("role name", role)?,
            ident("member name", member)?
        )),
        CreateUser {
            database,
            name,
            source,
            default_schema,
        } => {
            let mut sql = format!("CREATE USER {}", ident("user name", name)?);
            match source {
                UserSource::ForLogin(login) => {
                    sql.push_str(&format!(" FOR LOGIN {}", ident("login name", login)?))
                }
                UserSource::WithoutLogin => sql.push_str(" WITHOUT LOGIN"),
                UserSource::External => sql.push_str(" FROM EXTERNAL PROVIDER"),
            }
            if let Some(s) = default_schema {
                sql.push_str(&format!(
                    " WITH DEFAULT_SCHEMA = {}",
                    ident("default schema", s)?
                ));
            }
            one(in_db(database, sql))
        }
        AlterUser {
            database,
            name,
            attrs,
        } => {
            let mut set = Vec::new();
            if let Some(n) = &attrs.rename {
                set.push(format!("NAME = {}", ident("new user name", n)?));
            }
            match &attrs.default_schema {
                Some(Some(s)) => {
                    set.push(format!("DEFAULT_SCHEMA = {}", ident("default schema", s)?))
                }
                Some(None) => set.push("DEFAULT_SCHEMA = NULL".into()),
                None => {}
            }
            if let Some(l) = &attrs.login {
                set.push(format!("LOGIN = {}", ident("login name", l)?));
            }
            if set.is_empty() {
                return Err("user attributes: nothing to change".into());
            }
            one(in_db(
                database,
                format!(
                    "ALTER USER {} WITH {}",
                    ident("user name", name)?,
                    set.join(", ")
                ),
            ))
        }
        DropUser { database, name } => one(in_db(
            database,
            format!("DROP USER {}", ident("user name", name)?),
        )),
        CreateRole {
            database,
            name,
            owner,
        } => {
            let mut sql = format!("CREATE ROLE {}", ident("role name", name)?);
            if let Some(o) = owner {
                sql.push_str(&format!(" AUTHORIZATION {}", ident("owner", o)?));
            }
            one(in_db(database, sql))
        }
        DropRole { database, name } => one(in_db(
            database,
            format!("DROP ROLE {}", ident("role name", name)?),
        )),
        AddRoleMember {
            database,
            role,
            member,
        } => one(in_db(
            database,
            format!(
                "ALTER ROLE {} ADD MEMBER {}",
                ident("role name", role)?,
                ident("member name", member)?
            ),
        )),
        DropRoleMember {
            database,
            role,
            member,
        } => one(in_db(
            database,
            format!(
                "ALTER ROLE {} DROP MEMBER {}",
                ident("role name", role)?,
                ident("member name", member)?
            ),
        )),
    }
}

/// The phase of a change in [`run_order`].
fn phase(change: &MsChange) -> u8 {
    use MsChange::*;
    match change {
        CreateLogin { .. }
        | AlterLogin { .. }
        | RenameLogin { .. }
        | SetLoginEnabled { .. }
        | CreateServerRole { .. } => 0,
        AddServerRoleMember { .. } => 1,
        CreateUser { .. } | AlterUser { .. } | CreateRole { .. } => 2,
        AddRoleMember { .. } => 3,
        Grant { .. } | Deny { .. } | Revoke { .. } => 5,
        DropRoleMember { .. } => 6,
        DropRole { .. } => 7,
        DropUser { .. } => 8,
        DropServerRoleMember { .. } => 9,
        DropServerRole { .. } => 10,
        DropLogin { .. } => 11,
        _ => 4, // table, column, constraint and index changes, in the user's order
    }
}

/// The indexes of `changes` in run order: by phase (module docs), stable inside a phase.
pub fn run_order(changes: &[MsChange]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..changes.len()).collect();
    order.sort_by_key(|&i| phase(&changes[i]));
    order
}

fn is_resumable(change: &MsChange) -> bool {
    matches!(change, MsChange::CreateIndex { index, .. } if index.resumable)
}

/// Refuse a batch that mixes a resumable `CREATE INDEX` with any other change: it cannot run
/// inside a transaction, so a failure half-way would leave the earlier changes in place. The
/// error carries the index of the first resumable change.
pub fn validate_batch(changes: &[MsChange]) -> Result<(), (usize, String)> {
    match changes.iter().position(is_resumable) {
        Some(at) if changes.len() > 1 => Err((
            at,
            "a resumable index change cannot run in a batch with other changes. Apply it on its own"
                .into(),
        )),
        _ => Ok(()),
    }
}

/// Refuse an option the server does not support: `ONLINE = ON` needs Enterprise, Developer or
/// Azure, `RESUMABLE = ON` needs SQL Server 2019 or Azure. The error carries the change's index.
pub fn check_server(changes: &[MsChange], server: &MsServer) -> Result<(), (usize, String)> {
    for (at, change) in changes.iter().enumerate() {
        if let MsChange::CreateIndex { index, .. } = change {
            if index.online && !server.has_online_index() {
                return Err((
                    at,
                    "online: ONLINE = ON needs Enterprise, Developer or Azure".into(),
                ));
            }
            if index.resumable && !server.has_resumable_create_index() {
                return Err((
                    at,
                    "resumable: RESUMABLE = ON needs SQL Server 2019 or Azure".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Every statement of a batch, in [`run_order`]. A batch [`validate_batch`] refuses is an error.
pub fn render_batch(changes: &[MsChange], mode: Render) -> Result<Vec<String>, String> {
    validate_batch(changes).map_err(|(_, e)| e)?;
    let mut out = Vec::new();
    for i in run_order(changes) {
        out.extend(render(&changes[i], mode)?);
    }
    Ok(out)
}

/// Whether the batch can run inside one transaction (with `XACT_ABORT ON`). A resumable
/// `CREATE INDEX` cannot; [`validate_batch`] keeps it alone in its batch.
pub fn batch_is_transactional(changes: &[MsChange]) -> bool {
    !changes.iter().any(is_resumable)
}

// ── Helpers ─────────────────────────────────────────────────────────────

fn nonempty(field: &str, text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        Err(format!("{field}: empty"))
    } else {
        Ok(text.to_string())
    }
}

/// A quoted name; an empty one is an error naming `field`.
fn ident(field: &str, name: &str) -> Result<String, String> {
    nonempty(field, name).map(|n| quote_ident(&n))
}

/// `[db].[schema].[table]`, or two-part when the database is empty.
fn tbl(t: &TableTarget) -> Result<String, String> {
    let local = local(t)?;
    Ok(if t.database.is_empty() {
        local
    } else {
        format!("{}.{local}", quote_ident(&t.database))
    })
}

/// `[schema].[table]`, for a statement that runs in the table's database.
fn local(t: &TableTarget) -> Result<String, String> {
    Ok(format!(
        "{}.{}",
        ident("schema", &t.schema)?,
        ident("table name", &t.name)?
    ))
}

/// `stmt` run in `database`: `EXEC [db].sys.sp_executesql N'…'`, or `stmt` itself when the
/// database is empty.
pub fn in_db(database: &str, stmt: String) -> String {
    if database.is_empty() {
        stmt
    } else {
        format!(
            "EXEC {}.sys.sp_executesql {}",
            quote_ident(database),
            quote_literal(&stmt)
        )
    }
}

/// The `sys.` prefix of a system procedure or function in `database`.
fn sys(database: &str) -> String {
    if database.is_empty() {
        "sys".to_string()
    } else {
        format!("{}.sys", quote_ident(database))
    }
}

/// `EXEC [db].sys.sp_rename`. `objname` is already quoted; the new name is not (sp_rename would
/// keep brackets as part of it).
fn rename(database: &str, objname: &str, to: &str, kind: &str) -> String {
    format!(
        "EXEC {}.sp_rename @objname = {}, @newname = {}, @objtype = N'{kind}'",
        sys(database),
        quote_literal(objname),
        quote_literal(to)
    )
}

/// Set or drop the `MS_Description` of the table, or of one of its columns: update when it
/// exists, add when it does not, so the change needs no knowledge of the current state.
fn description(
    table: &TableTarget,
    column: Option<&str>,
    comment: &Option<String>,
) -> Result<String, String> {
    let schema = nonempty("schema", &table.schema)?;
    let name = nonempty("table name", &table.name)?;
    let sys = sys(&table.database);
    let mut levels = format!(
        "@level0type = N'SCHEMA', @level0name = {}, @level1type = N'TABLE', @level1name = {}",
        quote_literal(&schema),
        quote_literal(&name)
    );
    let mut args = format!(
        "N'MS_Description', N'SCHEMA', {}, N'TABLE', {}",
        quote_literal(&schema),
        quote_literal(&name)
    );
    match column {
        Some(c) => {
            levels.push_str(&format!(
                ", @level2type = N'COLUMN', @level2name = {}",
                quote_literal(c)
            ));
            args.push_str(&format!(", N'COLUMN', {}", quote_literal(c)));
        }
        None => args.push_str(", NULL, NULL"),
    }
    let exists = format!("IF EXISTS (SELECT 1 FROM {sys}.fn_listextendedproperty({args}))");
    Ok(match comment {
        Some(text) => {
            let value = format!(
                "@name = N'MS_Description', @value = {}, {levels}",
                quote_literal(text)
            );
            format!(
                "{exists} EXEC {sys}.sp_updateextendedproperty {value} \
                 ELSE EXEC {sys}.sp_addextendedproperty {value}"
            )
        }
        None => format!(
            "{exists} EXEC {sys}.sp_dropextendedproperty @name = N'MS_Description', {levels}"
        ),
    })
}

/// The quoted name of a default constraint: `name`, or `DF_<table>_<column>`.
fn default_name(table: &TableTarget, column: &str, name: Option<&str>) -> Result<String, String> {
    match name {
        Some(n) => ident("default name", n),
        None => Ok(quote_ident(&format!("DF_{}_{}", table.name, column))),
    }
}

/// One column definition, for `ALTER TABLE … ADD`.
fn column_def(table: &TableTarget, c: &ColumnDef) -> Result<String, String> {
    let name = ident("column name", &c.name)?;
    if let Some(computed) = &c.computed {
        if c.default.is_some() || c.identity.is_some() {
            return Err("computed: a computed column has no default and no identity".into());
        }
        if c.not_null && !c.persisted {
            return Err("computed: NOT NULL needs PERSISTED".into());
        }
        let mut sql = format!("{name} AS ({})", expr("computed", computed)?);
        if c.persisted {
            sql.push_str(" PERSISTED");
            if c.not_null {
                sql.push_str(" NOT NULL");
            }
        }
        return Ok(sql);
    }
    let mut sql = format!("{name} {}", data_type("data type", &c.data_type)?);
    if let Some(coll) = &c.collation {
        sql.push_str(&format!(" COLLATE {}", collation_name(coll)?));
    }
    if c.sparse {
        if c.not_null {
            return Err("sparse: a sparse column is nullable".into());
        }
        sql.push_str(" SPARSE");
    }
    if let Some(d) = &c.default {
        if c.identity.is_some() {
            return Err("default: an identity column has no default".into());
        }
        sql.push_str(&format!(
            " CONSTRAINT {} DEFAULT ({})",
            default_name(table, &c.name, c.default_name.as_deref())?,
            expr("default", d)?
        ));
    }
    if let Some(id) = c.identity {
        if id.increment == 0 {
            return Err("identity: the increment is zero".into());
        }
        sql.push_str(&format!(" IDENTITY({}, {})", id.seed, id.increment));
    }
    sql.push_str(if c.not_null { " NOT NULL" } else { " NULL" });
    Ok(sql)
}

fn create_index(table: &TableTarget, index: &IndexDef) -> Result<String, String> {
    let mut sql = String::from("CREATE ");
    if index.unique {
        sql.push_str("UNIQUE ");
    }
    sql.push_str(if index.clustered {
        "CLUSTERED "
    } else {
        "NONCLUSTERED "
    });
    sql.push_str(&format!(
        "INDEX {} ON {}",
        ident("index name", &index.name)?,
        tbl(table)?
    ));
    if index.columns.is_empty() {
        return Err("index columns: empty".into());
    }
    let keys = index
        .columns
        .iter()
        .map(|c| index_column(c))
        .collect::<Result<Vec<_>, _>>()?;
    sql.push_str(&format!(" ({})", keys.join(", ")));
    if !index.include.is_empty() {
        if index.clustered {
            return Err("include: a clustered index has no included columns".into());
        }
        let inc = index
            .include
            .iter()
            .map(|c| ident("included column", c.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        sql.push_str(&format!(" INCLUDE ({})", inc.join(", ")));
    }
    if let Some(f) = &index.filter {
        sql.push_str(&format!(" WHERE ({})", expr("filter", f)?));
    }
    let mut with = Vec::new();
    if let Some(ff) = index.fill_factor {
        if !(1..=100).contains(&ff) {
            return Err("fill factor: not 1 to 100".into());
        }
        with.push(format!("FILLFACTOR = {ff}"));
    }
    if index.resumable && !index.online {
        return Err("resumable: needs ONLINE = ON".into());
    }
    if index.online {
        with.push("ONLINE = ON".into());
    }
    if index.resumable {
        with.push("RESUMABLE = ON".into());
    }
    if !with.is_empty() {
        sql.push_str(&format!(" WITH ({})", with.join(", ")));
    }
    Ok(sql)
}

/// One index key: a column name, quoted, with an optional `ASC` or `DESC`.
fn index_column(text: &str) -> Result<String, String> {
    let text = text.trim();
    let (name, dir) = match text.rsplit_once(char::is_whitespace) {
        Some((n, d)) if d.eq_ignore_ascii_case("ASC") || d.eq_ignore_ascii_case("DESC") => {
            (n.trim(), Some(d.to_ascii_uppercase()))
        }
        _ => (text, None),
    };
    let name = ident("index column", name)?;
    Ok(match dir {
        Some(d) => format!("{name} {d}"),
        None => name,
    })
}

fn secret(password: &MsPassword, mode: Render) -> Result<String, String> {
    if password.0.is_empty() {
        return Err("password: empty".into());
    }
    Ok(match mode {
        Render::Preview => "N'xxxxxx'".to_string(),
        Render::Run => quote_literal(&password.0),
    })
}

/// The `WITH` options of `CREATE LOGIN` / `ALTER LOGIN`, in a fixed order.
fn login_options(o: &LoginOptions, sql_login: bool) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    if let Some(db) = &o.default_database {
        out.push(format!(
            "DEFAULT_DATABASE = {}",
            ident("default database", db)?
        ));
    }
    if let Some(lang) = &o.default_language {
        out.push(format!(
            "DEFAULT_LANGUAGE = {}",
            ident("default language", lang)?
        ));
    }
    if (o.check_policy.is_some() || o.check_expiration.is_some()) && !sql_login {
        return Err("password policy: SQL logins only".into());
    }
    if o.check_expiration == Some(true) && o.check_policy == Some(false) {
        return Err("check expiration: needs CHECK_POLICY on".into());
    }
    let on = |b: bool| if b { "ON" } else { "OFF" };
    if let Some(p) = o.check_policy {
        out.push(format!("CHECK_POLICY = {}", on(p)));
    }
    if let Some(e) = o.check_expiration {
        out.push(format!("CHECK_EXPIRATION = {}", on(e)));
    }
    Ok(out)
}

/// The permission list of `GRANT` / `DENY` / `REVOKE`. With columns, each permission names them.
fn permission_list(permissions: &[String], columns: &[String]) -> Result<String, String> {
    if permissions.is_empty() {
        return Err("permissions: empty".into());
    }
    let cols = if columns.is_empty() {
        String::new()
    } else {
        let quoted = columns
            .iter()
            .map(|c| ident("column", c))
            .collect::<Result<Vec<_>, _>>()?;
        format!(" ({})", quoted.join(", "))
    };
    let mut out = Vec::new();
    for p in permissions {
        let up = p
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_uppercase();
        if !TABLE_PERMISSIONS.contains(&up.as_str()) {
            return Err(format!("permissions: unknown permission {p:?}"));
        }
        if !columns.is_empty() && !COLUMN_PERMISSIONS.contains(&up.as_str()) {
            return Err(format!("permissions: {up} cannot name columns"));
        }
        out.push(format!("{up}{cols}"));
    }
    Ok(out.join(", "))
}

/// A collation name: letters, digits and `_`.
fn collation_name(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("collation: not a collation name".into());
    }
    Ok(t.to_string())
}

/// A data type: `name`, `schema.name` (either part bracketed) and an optional argument list of
/// one or two numbers or `max`. Anything else is refused: T-SQL needs no `;` between statements,
/// so a free-text type could carry a second statement.
pub fn data_type(field: &str, text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(format!("{field}: empty"));
    }
    let bad = || Err(format!("{field}: not a type ({t:?})"));
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    let mut parts = 0;
    loop {
        // one name part
        if chars.get(i) == Some(&'[') {
            i += 1;
            loop {
                match chars.get(i) {
                    None => return bad(),
                    Some(']') if chars.get(i + 1) == Some(&']') => i += 2,
                    Some(']') => {
                        i += 1;
                        break;
                    }
                    Some(_) => i += 1,
                }
            }
        } else {
            let start = i;
            while chars
                .get(i)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                i += 1;
            }
            if i == start {
                return bad();
            }
        }
        parts += 1;
        if chars.get(i) == Some(&'.') && parts < 2 {
            i += 1;
            continue;
        }
        break;
    }
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    if i == chars.len() {
        return Ok(t.to_string());
    }
    if chars[i] != '(' || chars.last() != Some(&')') {
        return bad();
    }
    let inner: String = chars[i + 1..chars.len() - 1].iter().collect();
    let args: Vec<&str> = inner.split(',').map(str::trim).collect();
    let ok = match args.as_slice() {
        [a] => {
            a.eq_ignore_ascii_case("max")
                || (!a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()))
        }
        [a, b] => [a, b]
            .iter()
            .all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit())),
        _ => false,
    };
    if ok { Ok(t.to_string()) } else { bad() }
}

/// The key words that start a T-SQL statement. Outside parentheses, a fragment that holds one
/// could start a second statement, since T-SQL needs no `;` between statements.
const STATEMENT_WORDS: &[&str] = &[
    "ALTER",
    "BACKUP",
    "BEGIN",
    "BREAK",
    "BULK",
    "CHECKPOINT",
    "CLOSE",
    "COMMIT",
    "CONTINUE",
    "CREATE",
    "DBCC",
    "DEALLOCATE",
    "DECLARE",
    "DELETE",
    "DENY",
    "DISABLE",
    "DROP",
    "ENABLE",
    "EXEC",
    "EXECUTE",
    "FETCH",
    "GO",
    "GOTO",
    "GRANT",
    "IF",
    "INSERT",
    "KILL",
    "MERGE",
    "OPEN",
    "PRINT",
    "RAISERROR",
    "READTEXT",
    "RECONFIGURE",
    "RESTORE",
    "RETURN",
    "REVERT",
    "REVOKE",
    "ROLLBACK",
    "SAVE",
    "SELECT",
    "SET",
    "SETUSER",
    "SHUTDOWN",
    "THROW",
    "TRUNCATE",
    "UPDATE",
    "UPDATETEXT",
    "USE",
    "WAITFOR",
    "WHILE",
    "WRITETEXT",
];

/// Scan a fragment the caller wrote: quotes (`'…'`, `"…"`, `[…]`) balanced, parentheses balanced
/// and never below zero, no `;`, no comment. Answers the bare words outside parentheses.
fn scan(field: &str, text: &str) -> Result<Vec<String>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' | '"' | '[' => {
                let close = if c == '[' { ']' } else { c };
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(format!("{field}: unbalanced quote")),
                        Some(&x) if x == close && chars.get(i + 1) == Some(&close) => i += 2,
                        Some(&x) if x == close => break,
                        Some(_) => i += 1,
                    }
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("{field}: unbalanced parenthesis"));
                }
            }
            ';' => return Err(format!("{field}: a `;` outside quotes is not allowed")),
            '-' if chars.get(i + 1) == Some(&'-') => {
                return Err(format!("{field}: a comment is not allowed"));
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                return Err(format!("{field}: a comment is not allowed"));
            }
            c if c.is_alphanumeric() || c == '_' || c == '@' || c == '#' || c == '$' => {
                let start = i;
                while chars.get(i + 1).is_some_and(|c| {
                    c.is_alphanumeric() || *c == '_' || *c == '@' || *c == '#' || *c == '$'
                }) {
                    i += 1;
                }
                if depth == 0 {
                    words.push(
                        chars[start..=i]
                            .iter()
                            .collect::<String>()
                            .to_ascii_uppercase(),
                    );
                }
            }
            _ => {}
        }
        i += 1;
    }
    if depth != 0 {
        return Err(format!("{field}: unbalanced parenthesis"));
    }
    Ok(words)
}

/// An expression the renderer puts in parentheses (a default, a computed column, a filter).
/// Balanced parentheses keep it inside them, so only [`scan`]'s rules apply.
fn expr(field: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    scan(field, text)?;
    Ok(text.to_string())
}

/// A fragment the renderer does not put in parentheses (a constraint body). Besides [`scan`]'s
/// rules, no statement key word outside parentheses, except `UPDATE` and `DELETE` after `ON` and
/// `SET` after them (`ON DELETE SET NULL`).
fn fragment(field: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    let words = scan(field, text)?;
    for (i, w) in words.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| words[p].as_str());
        let allowed = match w.as_str() {
            "UPDATE" | "DELETE" => prev == Some("ON"),
            "SET" => matches!(prev, Some("UPDATE" | "DELETE")),
            _ => false,
        };
        if !allowed && STATEMENT_WORDS.contains(&w.as_str()) {
            return Err(format!("{field}: the key word {w} is not allowed here"));
        }
    }
    Ok(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use MsChange::*;

    fn t() -> TableTarget {
        TableTarget {
            database: "Shop".into(),
            schema: "dbo".into(),
            name: "orders".into(),
        }
    }

    fn here() -> TableTarget {
        TableTarget {
            database: String::new(),
            ..t()
        }
    }

    fn run(c: &MsChange) -> Vec<String> {
        render(c, Render::Run).unwrap()
    }

    fn sql(c: &MsChange) -> String {
        let out = run(c);
        assert_eq!(out.len(), 1, "{out:?}");
        out.into_iter().next().unwrap()
    }

    fn err(c: &MsChange) -> String {
        render(c, Render::Run).unwrap_err()
    }

    #[test]
    fn table_changes() {
        assert_eq!(
            sql(&RenameTable {
                table: t(),
                to: "Sales".into()
            }),
            "EXEC [Shop].sys.sp_rename @objname = N'[dbo].[orders]', @newname = N'Sales', @objtype = N'OBJECT'"
        );
        assert_eq!(
            sql(&RenameTable {
                table: here(),
                to: "it's".into()
            }),
            "EXEC sys.sp_rename @objname = N'[dbo].[orders]', @newname = N'it''s', @objtype = N'OBJECT'"
        );
        assert_eq!(
            sql(&SetOwner {
                table: t(),
                owner: Some("app".into())
            }),
            "EXEC [Shop].sys.sp_executesql N'ALTER AUTHORIZATION ON OBJECT::[dbo].[orders] TO [app]'"
        );
        assert_eq!(
            sql(&SetOwner {
                table: here(),
                owner: None
            }),
            "ALTER AUTHORIZATION ON OBJECT::[dbo].[orders] TO SCHEMA OWNER"
        );
    }

    #[test]
    fn comments_are_extended_properties() {
        assert_eq!(
            sql(&SetTableComment {
                table: t(),
                comment: Some("it's".into())
            }),
            "IF EXISTS (SELECT 1 FROM [Shop].sys.fn_listextendedproperty(N'MS_Description', N'SCHEMA', N'dbo', N'TABLE', N'orders', NULL, NULL)) \
             EXEC [Shop].sys.sp_updateextendedproperty @name = N'MS_Description', @value = N'it''s', \
             @level0type = N'SCHEMA', @level0name = N'dbo', @level1type = N'TABLE', @level1name = N'orders' \
             ELSE EXEC [Shop].sys.sp_addextendedproperty @name = N'MS_Description', @value = N'it''s', \
             @level0type = N'SCHEMA', @level0name = N'dbo', @level1type = N'TABLE', @level1name = N'orders'"
        );
        assert_eq!(
            sql(&SetColumnComment {
                table: here(),
                name: "qty".into(),
                comment: None
            }),
            "IF EXISTS (SELECT 1 FROM sys.fn_listextendedproperty(N'MS_Description', N'SCHEMA', N'dbo', N'TABLE', N'orders', N'COLUMN', N'qty')) \
             EXEC sys.sp_dropextendedproperty @name = N'MS_Description', \
             @level0type = N'SCHEMA', @level0name = N'dbo', @level1type = N'TABLE', @level1name = N'orders', \
             @level2type = N'COLUMN', @level2name = N'qty'"
        );
    }

    #[test]
    fn column_changes() {
        let col = ColumnDef {
            name: "qty".into(),
            data_type: "decimal(10,2)".into(),
            not_null: true,
            default: Some("0".into()),
            collation: None,
            comment: Some("how many".into()),
            ..Default::default()
        };
        let out = run(&AddColumn {
            table: t(),
            column: col,
        });
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0],
            "ALTER TABLE [Shop].[dbo].[orders] ADD [qty] decimal(10,2) CONSTRAINT [DF_orders_qty] DEFAULT (0) NOT NULL"
        );
        assert!(out[1].contains("sp_addextendedproperty") && out[1].contains("N'how many'"));
        let id = ColumnDef {
            name: "id".into(),
            data_type: "bigint".into(),
            not_null: true,
            identity: Some(IdentitySpec {
                seed: 1,
                increment: 1,
            }),
            ..Default::default()
        };
        assert_eq!(
            sql(&AddColumn {
                table: here(),
                column: id
            }),
            "ALTER TABLE [dbo].[orders] ADD [id] bigint IDENTITY(1, 1) NOT NULL"
        );
        let text = ColumnDef {
            name: "note".into(),
            data_type: "nvarchar(max)".into(),
            collation: Some("Latin1_General_CI_AS".into()),
            sparse: true,
            ..Default::default()
        };
        assert_eq!(
            sql(&AddColumn {
                table: here(),
                column: text
            }),
            "ALTER TABLE [dbo].[orders] ADD [note] nvarchar(max) COLLATE Latin1_General_CI_AS SPARSE NULL"
        );
        let computed = ColumnDef {
            name: "twice".into(),
            computed: Some("[qty] * 2".into()),
            persisted: true,
            not_null: true,
            ..Default::default()
        };
        assert_eq!(
            sql(&AddColumn {
                table: here(),
                column: computed
            }),
            "ALTER TABLE [dbo].[orders] ADD [twice] AS ([qty] * 2) PERSISTED NOT NULL"
        );
        assert_eq!(
            sql(&DropColumn {
                table: t(),
                name: "n".into()
            }),
            "ALTER TABLE [Shop].[dbo].[orders] DROP COLUMN [n]"
        );
        assert_eq!(
            sql(&RenameColumn {
                table: t(),
                from: "a".into(),
                to: "b".into()
            }),
            "EXEC [Shop].sys.sp_rename @objname = N'[dbo].[orders].[a]', @newname = N'b', @objtype = N'COLUMN'"
        );
        assert_eq!(
            sql(&AlterColumn {
                table: t(),
                name: "a".into(),
                data_type: "int".into(),
                not_null: true,
                collation: None
            }),
            "ALTER TABLE [Shop].[dbo].[orders] ALTER COLUMN [a] int NOT NULL"
        );
        assert_eq!(
            sql(&AlterColumn {
                table: t(),
                name: "a".into(),
                data_type: "varchar(20)".into(),
                not_null: false,
                collation: Some("Latin1_General_BIN2".into())
            }),
            "ALTER TABLE [Shop].[dbo].[orders] ALTER COLUMN [a] varchar(20) COLLATE Latin1_General_BIN2 NULL"
        );
    }

    #[test]
    fn defaults_are_named_constraints() {
        assert_eq!(
            run(&SetColumnDefault {
                table: t(),
                column: "a".into(),
                drop: Some("DF_old".into()),
                default: Some("getdate()".into()),
                name: None
            }),
            vec![
                "ALTER TABLE [Shop].[dbo].[orders] DROP CONSTRAINT [DF_old]",
                "ALTER TABLE [Shop].[dbo].[orders] ADD CONSTRAINT [DF_orders_a] DEFAULT (getdate()) FOR [a]",
            ]
        );
        assert_eq!(
            sql(&SetColumnDefault {
                table: here(),
                column: "a".into(),
                drop: None,
                default: Some("N'x'".into()),
                name: Some("df_a".into())
            }),
            "ALTER TABLE [dbo].[orders] ADD CONSTRAINT [df_a] DEFAULT (N'x') FOR [a]"
        );
        assert_eq!(
            sql(&SetColumnDefault {
                table: here(),
                column: "a".into(),
                drop: Some("df_a".into()),
                default: None,
                name: None
            }),
            "ALTER TABLE [dbo].[orders] DROP CONSTRAINT [df_a]"
        );
        assert!(
            err(&SetColumnDefault {
                table: here(),
                column: "a".into(),
                drop: None,
                default: None,
                name: None
            })
            .contains("nothing")
        );
    }

    #[test]
    fn constraint_and_index_changes() {
        assert_eq!(
            sql(&AddConstraint {
                table: t(),
                name: Some("pk".into()),
                definition: "PRIMARY KEY CLUSTERED (id)".into(),
                nocheck: false
            }),
            "ALTER TABLE [Shop].[dbo].[orders] ADD CONSTRAINT [pk] PRIMARY KEY CLUSTERED (id)"
        );
        assert_eq!(
            sql(&AddConstraint {
                table: here(),
                name: Some("fk".into()),
                definition:
                    "FOREIGN KEY (c) REFERENCES dbo.t (id) ON DELETE SET NULL ON UPDATE CASCADE"
                        .into(),
                nocheck: true
            }),
            "ALTER TABLE [dbo].[orders] WITH NOCHECK ADD CONSTRAINT [fk] FOREIGN KEY (c) REFERENCES dbo.t (id) ON DELETE SET NULL ON UPDATE CASCADE"
        );
        assert_eq!(
            sql(&DropConstraint {
                table: t(),
                name: "pk".into()
            }),
            "ALTER TABLE [Shop].[dbo].[orders] DROP CONSTRAINT [pk]"
        );
        assert_eq!(
            sql(&CheckConstraint {
                table: t(),
                name: "ck".into()
            }),
            "ALTER TABLE [Shop].[dbo].[orders] WITH CHECK CHECK CONSTRAINT [ck]"
        );
        let index = IndexDef {
            name: "by_ts".into(),
            unique: true,
            columns: vec!["ts DESC".into(), "Region".into(), "a]b asc".into()],
            include: vec!["qty".into()],
            filter: Some("qty > 0".into()),
            fill_factor: Some(80),
            online: true,
            ..Default::default()
        };
        assert_eq!(
            sql(&CreateIndex { table: t(), index }),
            "CREATE UNIQUE NONCLUSTERED INDEX [by_ts] ON [Shop].[dbo].[orders] ([ts] DESC, [Region], [a]]b] ASC) \
             INCLUDE ([qty]) WHERE (qty > 0) WITH (FILLFACTOR = 80, ONLINE = ON)"
        );
        let clustered = IndexDef {
            name: "cx".into(),
            clustered: true,
            columns: vec!["id".into()],
            ..Default::default()
        };
        assert_eq!(
            sql(&CreateIndex {
                table: here(),
                index: clustered
            }),
            "CREATE CLUSTERED INDEX [cx] ON [dbo].[orders] ([id])"
        );
        assert_eq!(
            sql(&DropIndex {
                table: t(),
                name: "by_ts".into()
            }),
            "DROP INDEX [by_ts] ON [Shop].[dbo].[orders]"
        );
        assert_eq!(
            sql(&RenameIndex {
                table: t(),
                from: "a".into(),
                to: "b".into()
            }),
            "EXEC [Shop].sys.sp_rename @objname = N'[dbo].[orders].[a]', @newname = N'b', @objtype = N'INDEX'"
        );
    }

    #[test]
    fn permission_changes() {
        assert_eq!(
            sql(&Grant {
                table: t(),
                grantee: "app".into(),
                permissions: vec!["select".into(), "view  definition".into()],
                columns: vec![],
                with_grant: true
            }),
            "EXEC [Shop].sys.sp_executesql N'GRANT SELECT, VIEW DEFINITION ON OBJECT::[dbo].[orders] TO [app] WITH GRANT OPTION'"
        );
        assert_eq!(
            sql(&Grant {
                table: here(),
                grantee: "o'b".into(),
                permissions: vec!["SELECT".into(), "UPDATE".into()],
                columns: vec!["a".into(), "b".into()],
                with_grant: false
            }),
            "GRANT SELECT ([a], [b]), UPDATE ([a], [b]) ON OBJECT::[dbo].[orders] TO [o'b]"
        );
        assert_eq!(
            sql(&Grant {
                table: t(),
                grantee: "o'b".into(),
                permissions: vec!["SELECT".into()],
                columns: vec![],
                with_grant: false
            }),
            "EXEC [Shop].sys.sp_executesql N'GRANT SELECT ON OBJECT::[dbo].[orders] TO [o''b]'"
        );
        assert_eq!(
            sql(&Deny {
                table: here(),
                grantee: "x".into(),
                permissions: vec!["DELETE".into()],
                columns: vec![],
                cascade: true
            }),
            "DENY DELETE ON OBJECT::[dbo].[orders] TO [x] CASCADE"
        );
        assert_eq!(
            sql(&Revoke {
                table: here(),
                grantee: "x".into(),
                permissions: vec!["INSERT".into()],
                columns: vec![],
                grant_option_only: true,
                cascade: true
            }),
            "REVOKE GRANT OPTION FOR INSERT ON OBJECT::[dbo].[orders] FROM [x] CASCADE"
        );
        assert_eq!(
            sql(&Revoke {
                table: here(),
                grantee: "x".into(),
                permissions: vec!["INSERT".into()],
                columns: vec![],
                grant_option_only: false,
                cascade: false
            }),
            "REVOKE INSERT ON OBJECT::[dbo].[orders] FROM [x]"
        );
        let grant = |p: &[&str], c: &[&str]| Grant {
            table: here(),
            grantee: "x".into(),
            permissions: p.iter().map(|s| s.to_string()).collect(),
            columns: c.iter().map(|s| s.to_string()).collect(),
            with_grant: false,
        };
        assert!(err(&grant(&[], &[])).contains("permissions"));
        assert!(err(&grant(&["ALL"], &[])).contains("unknown"));
        assert!(err(&grant(&["DELETE"], &["a"])).contains("cannot name columns"));
    }

    #[test]
    fn login_changes() {
        let create = CreateLogin {
            name: "app".into(),
            source: LoginSource::Password {
                password: MsPassword("p'w".into()),
                must_change: true,
            },
            options: LoginOptions {
                default_database: Some("Shop".into()),
                default_language: Some("us_english".into()),
                check_policy: Some(true),
                check_expiration: Some(true),
            },
        };
        assert_eq!(
            render(&create, Render::Preview).unwrap(),
            vec![
                "CREATE LOGIN [app] WITH PASSWORD = N'xxxxxx' MUST_CHANGE, DEFAULT_DATABASE = [Shop], DEFAULT_LANGUAGE = [us_english], CHECK_POLICY = ON, CHECK_EXPIRATION = ON"
            ]
        );
        assert_eq!(
            sql(&create),
            "CREATE LOGIN [app] WITH PASSWORD = N'p''w' MUST_CHANGE, DEFAULT_DATABASE = [Shop], DEFAULT_LANGUAGE = [us_english], CHECK_POLICY = ON, CHECK_EXPIRATION = ON"
        );
        assert_eq!(
            sql(&CreateLogin {
                name: "CORP\\ann".into(),
                source: LoginSource::Windows,
                options: LoginOptions::default()
            }),
            "CREATE LOGIN [CORP\\ann] FROM WINDOWS"
        );
        assert_eq!(
            sql(&CreateLogin {
                name: "ann@corp.com".into(),
                source: LoginSource::External,
                options: LoginOptions {
                    default_database: Some("Shop".into()),
                    ..Default::default()
                }
            }),
            "CREATE LOGIN [ann@corp.com] FROM EXTERNAL PROVIDER WITH DEFAULT_DATABASE = [Shop]"
        );
        assert!(
            err(&CreateLogin {
                name: "w".into(),
                source: LoginSource::Windows,
                options: LoginOptions {
                    check_policy: Some(true),
                    ..Default::default()
                }
            })
            .contains("SQL logins only")
        );
        assert!(
            err(&CreateLogin {
                name: "a".into(),
                source: LoginSource::Password {
                    password: MsPassword("x".into()),
                    must_change: true
                },
                options: LoginOptions::default()
            })
            .contains("must change")
        );
        let alter = AlterLogin {
            name: "app".into(),
            options: LoginOptions {
                check_policy: Some(false),
                check_expiration: Some(false),
                ..Default::default()
            },
            password: Some(LoginPassword {
                password: MsPassword("n".into()),
                must_change: false,
                unlock: true,
            }),
        };
        assert_eq!(
            run(&alter),
            vec![
                "ALTER LOGIN [app] WITH CHECK_POLICY = OFF, CHECK_EXPIRATION = OFF",
                "ALTER LOGIN [app] WITH PASSWORD = N'n' UNLOCK",
            ]
        );
        assert!(
            err(&AlterLogin {
                name: "a".into(),
                options: LoginOptions::default(),
                password: None
            })
            .contains("nothing")
        );
        assert!(
            err(&AlterLogin {
                name: "a".into(),
                options: LoginOptions {
                    check_policy: Some(false),
                    check_expiration: Some(true),
                    ..Default::default()
                },
                password: None
            })
            .contains("CHECK_POLICY")
        );
        assert_eq!(
            sql(&RenameLogin {
                from: "a".into(),
                to: "b".into()
            }),
            "ALTER LOGIN [a] WITH NAME = [b]"
        );
        assert_eq!(
            sql(&SetLoginEnabled {
                name: "a".into(),
                enabled: false
            }),
            "ALTER LOGIN [a] DISABLE"
        );
        assert_eq!(
            sql(&SetLoginEnabled {
                name: "a".into(),
                enabled: true
            }),
            "ALTER LOGIN [a] ENABLE"
        );
        assert_eq!(sql(&DropLogin { name: "a".into() }), "DROP LOGIN [a]");
        assert_eq!(
            sql(&CreateServerRole {
                name: "ops".into(),
                owner: Some("sa".into())
            }),
            "CREATE SERVER ROLE [ops] AUTHORIZATION [sa]"
        );
        assert_eq!(
            sql(&DropServerRole { name: "ops".into() }),
            "DROP SERVER ROLE [ops]"
        );
        assert_eq!(
            sql(&AddServerRoleMember {
                role: "sysadmin".into(),
                member: "a".into()
            }),
            "ALTER SERVER ROLE [sysadmin] ADD MEMBER [a]"
        );
        assert_eq!(
            sql(&DropServerRoleMember {
                role: "sysadmin".into(),
                member: "a".into()
            }),
            "ALTER SERVER ROLE [sysadmin] DROP MEMBER [a]"
        );
    }

    #[test]
    fn user_and_role_changes() {
        assert_eq!(
            sql(&CreateUser {
                database: "Shop".into(),
                name: "app".into(),
                source: UserSource::ForLogin("app".into()),
                default_schema: Some("sales".into())
            }),
            "EXEC [Shop].sys.sp_executesql N'CREATE USER [app] FOR LOGIN [app] WITH DEFAULT_SCHEMA = [sales]'"
        );
        assert_eq!(
            sql(&CreateUser {
                database: String::new(),
                name: "svc".into(),
                source: UserSource::WithoutLogin,
                default_schema: None
            }),
            "CREATE USER [svc] WITHOUT LOGIN"
        );
        assert_eq!(
            sql(&CreateUser {
                database: String::new(),
                name: "a@b".into(),
                source: UserSource::External,
                default_schema: None
            }),
            "CREATE USER [a@b] FROM EXTERNAL PROVIDER"
        );
        assert_eq!(
            sql(&AlterUser {
                database: String::new(),
                name: "app".into(),
                attrs: UserAttrs {
                    rename: Some("app2".into()),
                    default_schema: Some(None),
                    login: Some("app".into())
                }
            }),
            "ALTER USER [app] WITH NAME = [app2], DEFAULT_SCHEMA = NULL, LOGIN = [app]"
        );
        assert!(
            err(&AlterUser {
                database: String::new(),
                name: "a".into(),
                attrs: UserAttrs::default()
            })
            .contains("nothing")
        );
        assert_eq!(
            sql(&DropUser {
                database: "Shop".into(),
                name: "a".into()
            }),
            "EXEC [Shop].sys.sp_executesql N'DROP USER [a]'"
        );
        assert_eq!(
            sql(&CreateRole {
                database: String::new(),
                name: "readers".into(),
                owner: Some("dbo".into())
            }),
            "CREATE ROLE [readers] AUTHORIZATION [dbo]"
        );
        assert_eq!(
            sql(&DropRole {
                database: String::new(),
                name: "readers".into()
            }),
            "DROP ROLE [readers]"
        );
        assert_eq!(
            sql(&AddRoleMember {
                database: "Shop".into(),
                role: "db_datareader".into(),
                member: "app".into()
            }),
            "EXEC [Shop].sys.sp_executesql N'ALTER ROLE [db_datareader] ADD MEMBER [app]'"
        );
        assert_eq!(
            sql(&DropRoleMember {
                database: String::new(),
                role: "r".into(),
                member: "m".into()
            }),
            "ALTER ROLE [r] DROP MEMBER [m]"
        );
    }

    #[test]
    fn the_password_is_masked_in_the_preview_only() {
        let change = AlterLogin {
            name: "app".into(),
            options: LoginOptions::default(),
            password: Some(LoginPassword {
                password: MsPassword("s3cret".into()),
                must_change: false,
                unlock: false,
            }),
        };
        let preview = render(&change, Render::Preview).unwrap().join(";");
        assert_eq!(preview, "ALTER LOGIN [app] WITH PASSWORD = N'xxxxxx'");
        assert!(run(&change).join(";").contains("N's3cret'"));
        assert!(!format!("{change:?}").contains("s3cret"));
        assert!(carries_secret(&change));
        assert!(carries_secret(&CreateLogin {
            name: "a".into(),
            source: LoginSource::Password {
                password: MsPassword("x".into()),
                must_change: false
            },
            options: LoginOptions::default()
        }));
        assert!(!carries_secret(&CreateLogin {
            name: "a".into(),
            source: LoginSource::Windows,
            options: LoginOptions::default()
        }));
        assert!(!carries_secret(&DropLogin { name: "a".into() }));
        let empty = AlterLogin {
            name: "a".into(),
            options: LoginOptions::default(),
            password: Some(LoginPassword {
                password: MsPassword(String::new()),
                must_change: false,
                unlock: false,
            }),
        };
        assert!(err(&empty).contains("password"));
    }

    #[test]
    fn a_fragment_cannot_carry_a_second_statement() {
        let def = |d: &str| SetColumnDefault {
            table: here(),
            column: "a".into(),
            drop: None,
            default: Some(d.into()),
            name: None,
        };
        assert!(err(&def("0) DROP TABLE x --")).contains("parenthesis"));
        assert!(err(&def("0 -- x")).contains("comment"));
        assert!(err(&def("0) DROP TABLE x (0")).contains("parenthesis"));
        assert!(err(&def("1; DROP TABLE x")).contains("`;`"));
        assert!(err(&def("1 /* x */")).contains("comment"));
        assert!(err(&def("N'a")).contains("unbalanced"));
        assert!(err(&def("[a")).contains("unbalanced"));
        assert!(err(&def("(1")).contains("parenthesis"));
        // inside its parentheses an expression may hold anything balanced
        assert!(
            render(
                &def("CASE WHEN 1 = 1 THEN N'a;b' ELSE (SELECT 1) END"),
                Render::Run
            )
            .is_ok()
        );
        assert!(render(&def("N'it''s -- fine'"), Render::Run).is_ok());
        assert!(render(&def("[a]]b]"), Render::Run).is_ok());

        let con = |d: &str| AddConstraint {
            table: here(),
            name: None,
            definition: d.into(),
            nocheck: false,
        };
        assert!(err(&con("CHECK (a > 0) DROP TABLE x")).contains("DROP"));
        assert!(err(&con("CHECK (a > 0) EXEC xp_cmdshell 'dir'")).contains("EXEC"));
        assert!(err(&con("UNIQUE (a) UPDATE t SET a = 1")).contains("UPDATE"));
        assert!(err(&con("UNIQUE (a) SET NOCOUNT ON")).contains("SET"));
        assert!(render(&con("CHECK (a IN (SELECT 1))"), Render::Run).is_ok());
        assert!(
            render(
                &con("UNIQUE NONCLUSTERED ([drop]) WITH (FILLFACTOR = 90)"),
                Render::Run
            )
            .is_ok()
        );
        assert!(render(&con("DEFAULT (0) FOR [c]"), Render::Run).is_ok());

        let col = |ty: &str| AddColumn {
            table: here(),
            column: ColumnDef {
                name: "a".into(),
                data_type: ty.into(),
                ..Default::default()
            },
        };
        assert!(err(&col("int DROP TABLE x")).contains("not a type"));
        assert!(err(&col("")).contains("data type"));
        assert!(err(&col("varchar(10) NOT NULL")).contains("not a type"));
        assert!(err(&col("decimal(1,2,3)")).contains("not a type"));
        assert!(err(&col("varchar(x)")).contains("not a type"));
        for ok in [
            "int",
            "nvarchar(MAX)",
            "decimal(10, 2)",
            "[dbo].[Phone]",
            "sys.geography",
            "datetime2 (3)",
            "[my]]type]",
        ] {
            assert!(render(&col(ok), Render::Run).is_ok(), "{ok}");
        }
        let coll = AlterColumn {
            table: here(),
            name: "a".into(),
            data_type: "int".into(),
            not_null: false,
            collation: Some("x DROP".into()),
        };
        assert!(err(&coll).contains("collation"));
    }

    #[test]
    fn invalid_changes_name_the_field() {
        assert!(
            err(&RenameTable {
                table: t(),
                to: " ".into()
            })
            .contains("new table name")
        );
        assert!(
            err(&RenameTable {
                table: TableTarget::default(),
                to: "x".into()
            })
            .contains("schema")
        );
        assert!(
            err(&CreateIndex {
                table: t(),
                index: IndexDef {
                    name: "i".into(),
                    ..Default::default()
                }
            })
            .contains("columns")
        );
        assert!(
            err(&CreateIndex {
                table: t(),
                index: IndexDef {
                    columns: vec!["a".into()],
                    ..Default::default()
                }
            })
            .contains("index name")
        );
        let ix = |f: fn(&mut IndexDef)| {
            let mut i = IndexDef {
                name: "i".into(),
                columns: vec!["a".into()],
                ..Default::default()
            };
            f(&mut i);
            CreateIndex {
                table: t(),
                index: i,
            }
        };
        assert!(err(&ix(|i| i.fill_factor = Some(0))).contains("fill factor"));
        assert!(err(&ix(|i| i.resumable = true)).contains("ONLINE"));
        assert!(
            err(&ix(|i| {
                i.clustered = true;
                i.include = vec!["b".into()];
            }))
            .contains("include")
        );
        assert!(err(&ix(|i| i.filter = Some("a; b".into()))).contains("filter"));
        let col = |f: fn(&mut ColumnDef)| {
            let mut c = ColumnDef {
                name: "c".into(),
                data_type: "int".into(),
                ..Default::default()
            };
            f(&mut c);
            AddColumn {
                table: t(),
                column: c,
            }
        };
        assert!(
            err(&col(|c| {
                c.identity = Some(IdentitySpec {
                    seed: 1,
                    increment: 0,
                });
            }))
            .contains("increment")
        );
        assert!(
            err(&col(|c| {
                c.identity = Some(IdentitySpec {
                    seed: 1,
                    increment: 1,
                });
                c.default = Some("0".into());
            }))
            .contains("identity")
        );
        assert!(
            err(&col(|c| {
                c.sparse = true;
                c.not_null = true;
            }))
            .contains("sparse")
        );
        assert!(
            err(&col(|c| {
                c.computed = Some("1".into());
                c.not_null = true;
            }))
            .contains("PERSISTED")
        );
        assert!(
            err(&CreateUser {
                database: String::new(),
                name: "".into(),
                source: UserSource::WithoutLogin,
                default_schema: None
            })
            .contains("user name")
        );
    }

    #[test]
    fn a_batch_runs_in_phases() {
        let batch = vec![
            DropLogin { name: "old".into() },
            DropUser {
                database: "Shop".into(),
                name: "old".into(),
            },
            Grant {
                table: t(),
                grantee: "app".into(),
                permissions: vec!["SELECT".into()],
                columns: vec![],
                with_grant: false,
            },
            SetOwner {
                table: t(),
                owner: Some("app".into()),
            },
            CreateUser {
                database: "Shop".into(),
                name: "app".into(),
                source: UserSource::ForLogin("app".into()),
                default_schema: None,
            },
            DropColumn {
                table: t(),
                name: "x".into(),
            },
            CreateLogin {
                name: "app".into(),
                source: LoginSource::Windows,
                options: LoginOptions::default(),
            },
            AddRoleMember {
                database: "Shop".into(),
                role: "r".into(),
                member: "app".into(),
            },
        ];
        assert_eq!(run_order(&batch), vec![6, 4, 7, 3, 5, 2, 1, 0]);
        let sql = render_batch(&batch, Render::Run).unwrap();
        assert_eq!(sql.len(), 8);
        assert!(sql[0].starts_with("CREATE LOGIN"));
        assert!(sql[7].starts_with("DROP LOGIN"));
        let bad = vec![
            DropLogin { name: "a".into() },
            DropLogin { name: "".into() },
        ];
        assert!(render_batch(&bad, Render::Run).is_err());
    }

    #[test]
    fn a_resumable_index_runs_alone_and_outside_a_transaction() {
        let plain = CreateIndex {
            table: t(),
            index: IndexDef {
                name: "i".into(),
                columns: vec!["a".into()],
                ..Default::default()
            },
        };
        let resumable = CreateIndex {
            table: t(),
            index: IndexDef {
                name: "r".into(),
                columns: vec!["a".into()],
                online: true,
                resumable: true,
                ..Default::default()
            },
        };
        assert!(validate_batch(std::slice::from_ref(&resumable)).is_ok());
        assert!(validate_batch(&[plain.clone(), plain.clone()]).is_ok());
        let (at, e) = validate_batch(&[plain.clone(), resumable.clone()]).unwrap_err();
        assert_eq!(at, 1);
        assert!(e.contains("on its own"));
        assert!(render_batch(&[resumable.clone(), plain.clone()], Render::Run).is_err());
        assert!(batch_is_transactional(&[
            plain.clone(),
            DropLogin { name: "a".into() }
        ]));
        assert!(!batch_is_transactional(std::slice::from_ref(&resumable)));
        assert!(sql(&resumable).ends_with("WITH (ONLINE = ON, RESUMABLE = ON)"));
    }

    #[test]
    fn the_server_gates_index_options() {
        let at = |major, engine| MsServer {
            major,
            engine_edition: engine,
            ..Default::default()
        };
        let online = CreateIndex {
            table: t(),
            index: IndexDef {
                name: "i".into(),
                columns: vec!["a".into()],
                online: true,
                ..Default::default()
            },
        };
        let resumable = CreateIndex {
            table: t(),
            index: IndexDef {
                name: "r".into(),
                columns: vec!["a".into()],
                online: true,
                resumable: true,
                ..Default::default()
            },
        };
        assert!(check_server(std::slice::from_ref(&online), &at(14, 3)).is_ok());
        let (i, e) = check_server(
            &[DropLogin { name: "a".into() }, online.clone()],
            &at(16, 2),
        )
        .unwrap_err();
        assert_eq!(i, 1);
        assert!(e.contains("Enterprise"));
        assert!(
            check_server(std::slice::from_ref(&resumable), &at(14, 3))
                .unwrap_err()
                .1
                .contains("2019")
        );
        assert!(check_server(std::slice::from_ref(&resumable), &at(15, 3)).is_ok());
        assert!(check_server(std::slice::from_ref(&resumable), &at(12, 5)).is_ok());
    }
}
