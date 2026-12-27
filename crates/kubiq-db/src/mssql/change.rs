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
//! A database-scoped fragment the caller wrote (a type, a default, a computed column, a constraint
//! body) resolves its two-part names in the session's current database, not in the database of
//! the table. [`batch_database`] names the database the session must have for such a batch, and
//! the host selects it.
//!
//! # Names
//!
//! Every change names objects by the name they have **before** the batch runs: a change of a
//! renamed table names the old table, a change of a renamed column names the old column, a
//! change of a renamed login or user names the old principal. The renames run last for that
//! reason. A client that names the new name after a rename (the old convention) still works for
//! the table and column changes: [`original_names`] rewrites those names back, and
//! [`render_in_batch`] renders through it.
//!
//! # Run order and transaction
//!
//! [`run_order`] sorts a batch by [`phase`], stable inside each phase:
//!
//! | Phase | Changes |
//! |---|---|
//! | 0 | `Revoke` |
//! | 1 | `DropRoleMember` |
//! | 2 | `DropServerRoleMember` |
//! | 3 | `DropRole` |
//! | 4 | `DropUser` |
//! | 5 | `DropServerRole` |
//! | 6 | `DropLogin` |
//! | 7 | `CreateLogin`, `AlterLogin`, `SetLoginEnabled`, `CreateServerRole` |
//! | 8 | `AddServerRoleMember` |
//! | 9 | `CreateUser`, `AlterUser` without a rename, `CreateRole` |
//! | 10 | `AddRoleMember` |
//! | 11 | every other table change (`DropColumn` included), in the user's order |
//! | 12 | `Grant`, `Deny` |
//! | 13 | `RenameColumn`, `RenameIndex` |
//! | 14 | `RenameTable` |
//! | 15 | `RenameLogin`, `AlterUser` with a rename |
//!
//! A revoke runs first: it names a column or a principal that a later drop removes. The drops
//! run before the creates, so a batch can drop a principal and create one with its name. A role
//! drops before a user or a login that can own it. The grants and denies run after the table
//! changes, so they can name a column the batch adds. A revoke of a principal or a column that
//! the batch creates has no effect, so its place first costs nothing. [`render_batch`] renders
//! in this order, and the host runs in this order.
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
use super::{COLUMN_PERMISSIONS, MsLoginType, TABLE_PERMISSIONS, quote_ident, quote_literal};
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
    /// `CREATE INDEX`. A memory-optimized table takes its indexes in `CREATE TABLE` or through
    /// `ALTER TABLE … ADD INDEX`, never `CREATE INDEX`: [`TableTarget`] does not say whether the
    /// table is memory-optimized, so the client must not offer this change for one
    /// ([`super::MsTableGeneral::memory_optimized`]), and the server refuses it.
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
    /// The options statement, then the password statement. `login_type` is the login's kind, when
    /// the client knows it: a Windows, Microsoft Entra, certificate or key login takes no
    /// password and no password policy. `None` leaves that check to the server.
    AlterLogin {
        name: String,
        options: LoginOptions,
        password: Option<LoginPassword>,
        #[serde(default)]
        login_type: Option<MsLoginType>,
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
                constraint_body("definition", definition)?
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
            login_type,
        } => {
            let name = ident("login name", name)?;
            let sql_login = login_type.is_none_or(|t| t == MsLoginType::Sql);
            if password.is_some() && !sql_login {
                return Err("password: SQL logins only".into());
            }
            if password.as_ref().is_some_and(|p| p.must_change)
                && (options.check_expiration == Some(false) || options.check_policy == Some(false))
            {
                return Err("must change: needs CHECK_POLICY and CHECK_EXPIRATION on".into());
            }
            let mut out = Vec::new();
            let opts = login_options(options, sql_login)?;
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

/// The phase of a change in [`run_order`]: the table in the module docs. Stable: a client may
/// sort by it to show a batch in the order the host runs it. A new phase number is a change of
/// this contract.
pub fn phase(change: &MsChange) -> u32 {
    use MsChange::*;
    match change {
        Revoke { .. } => 0,
        DropRoleMember { .. } => 1,
        DropServerRoleMember { .. } => 2,
        DropRole { .. } => 3,
        DropUser { .. } => 4,
        DropServerRole { .. } => 5,
        DropLogin { .. } => 6,
        CreateLogin { .. }
        | AlterLogin { .. }
        | SetLoginEnabled { .. }
        | CreateServerRole { .. } => 7,
        AddServerRoleMember { .. } => 8,
        AlterUser { attrs, .. } if attrs.rename.is_some() => 15,
        CreateUser { .. } | AlterUser { .. } | CreateRole { .. } => 9,
        AddRoleMember { .. } => 10,
        SetOwner { .. }
        | SetTableComment { .. }
        | AddColumn { .. }
        | DropColumn { .. }
        | AlterColumn { .. }
        | SetColumnDefault { .. }
        | SetColumnComment { .. }
        | AddConstraint { .. }
        | DropConstraint { .. }
        | CheckConstraint { .. }
        | CreateIndex { .. }
        | DropIndex { .. } => 11,
        Grant { .. } | Deny { .. } => 12,
        RenameColumn { .. } | RenameIndex { .. } => 13,
        RenameTable { .. } => 14,
        RenameLogin { .. } => 15,
    }
}

/// The indexes of `changes` in run order: by [`phase`], stable inside a phase.
pub fn run_order(changes: &[MsChange]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..changes.len()).collect();
    order.sort_by_key(|&i| phase(&changes[i]));
    order
}

/// The table a table-level change acts on.
fn table_of(change: &MsChange) -> Option<&TableTarget> {
    use MsChange::*;
    match change {
        RenameTable { table, .. }
        | SetOwner { table, .. }
        | SetTableComment { table, .. }
        | AddColumn { table, .. }
        | DropColumn { table, .. }
        | RenameColumn { table, .. }
        | AlterColumn { table, .. }
        | SetColumnDefault { table, .. }
        | SetColumnComment { table, .. }
        | AddConstraint { table, .. }
        | DropConstraint { table, .. }
        | CheckConstraint { table, .. }
        | CreateIndex { table, .. }
        | DropIndex { table, .. }
        | RenameIndex { table, .. }
        | Grant { table, .. }
        | Deny { table, .. }
        | Revoke { table, .. } => Some(table),
        _ => None,
    }
}

fn table_of_mut(change: &mut MsChange) -> Option<&mut TableTarget> {
    use MsChange::*;
    match change {
        RenameTable { table, .. }
        | SetOwner { table, .. }
        | SetTableComment { table, .. }
        | AddColumn { table, .. }
        | DropColumn { table, .. }
        | RenameColumn { table, .. }
        | AlterColumn { table, .. }
        | SetColumnDefault { table, .. }
        | SetColumnComment { table, .. }
        | AddConstraint { table, .. }
        | DropConstraint { table, .. }
        | CheckConstraint { table, .. }
        | CreateIndex { table, .. }
        | DropIndex { table, .. }
        | RenameIndex { table, .. }
        | Grant { table, .. }
        | Deny { table, .. }
        | Revoke { table, .. } => Some(table),
        _ => None,
    }
}

/// The database a change runs in: its table's, or its database principal's. `None` for a login
/// or a server role, which are server-wide. An empty name is the session's current database.
pub fn database_of(change: &MsChange) -> Option<&str> {
    use MsChange::*;
    match change {
        CreateUser { database, .. }
        | AlterUser { database, .. }
        | DropUser { database, .. }
        | CreateRole { database, .. }
        | DropRole { database, .. }
        | AddRoleMember { database, .. }
        | DropRoleMember { database, .. } => Some(database),
        other => table_of(other).map(|t| t.database.as_str()),
    }
}

/// A login or server-role change: server-wide.
fn is_server_level(change: &MsChange) -> bool {
    use MsChange::*;
    matches!(
        change,
        CreateLogin { .. }
            | AlterLogin { .. }
            | RenameLogin { .. }
            | SetLoginEnabled { .. }
            | DropLogin { .. }
            | CreateServerRole { .. }
            | DropServerRole { .. }
            | AddServerRoleMember { .. }
            | DropServerRoleMember { .. }
    )
}

/// A table change whose text the caller wrote can name another object by a two-part name (an
/// alias type, a function, a referenced table), which resolves in the session's current
/// database.
fn carries_names(change: &MsChange) -> bool {
    use MsChange::*;
    match change {
        AddColumn { .. } | AlterColumn { .. } | AddConstraint { .. } => true,
        SetColumnDefault { default, .. } => default.is_some(),
        _ => false,
    }
}

/// The batch with every table and column named by its name before the batch runs (module docs,
/// "Names"). A table change that names the new name of a table the batch renames names the old
/// name instead, and so does a column change (`AlterColumn`, `SetColumnDefault`,
/// `SetColumnComment`, a permission's columns) that names the new name of a renamed column. A
/// batch already in that form comes back unchanged. A rename to a name that exists fails on the
/// server anyway, so the rewrite never changes a batch that could run. A column the batch also
/// adds or drops under the new name keeps its name.
pub fn original_names(changes: &[MsChange]) -> Vec<MsChange> {
    use MsChange::*;
    let mut out = changes.to_vec();
    for (r, change) in changes.iter().enumerate() {
        let RenameTable { table: old, to } = change else {
            continue;
        };
        for (i, other) in out.iter_mut().enumerate() {
            if let Some(t) = table_of_mut(other)
                && i != r
                && t.database == old.database
                && t.schema == old.schema
                && t.name == *to
            {
                t.name = old.name.clone();
            }
        }
    }
    let renames: Vec<(TableTarget, String, String)> = out
        .iter()
        .filter_map(|c| match c {
            RenameColumn { table, from, to } => Some((table.clone(), from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    for (table, from, to) in &renames {
        let taken = out.iter().any(|c| match c {
            AddColumn { table: t, column } => t == table && column.name == *to,
            DropColumn { table: t, name } => t == table && name == to,
            _ => false,
        });
        if taken {
            continue;
        }
        for change in out.iter_mut() {
            match change {
                AlterColumn { table: t, name, .. }
                | SetColumnComment { table: t, name, .. }
                | SetColumnDefault {
                    table: t,
                    column: name,
                    ..
                } if *t == *table && *name == *to => *name = from.clone(),
                Grant {
                    table: t, columns, ..
                }
                | Deny {
                    table: t, columns, ..
                }
                | Revoke {
                    table: t, columns, ..
                } if *t == *table => {
                    for c in columns.iter_mut().filter(|c| **c == *to) {
                        *c = from.clone();
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The statements of the change at `item`, rendered as it runs in `changes`: through
/// [`original_names`]. An index outside the batch renders nothing.
pub fn render_in_batch(
    changes: &[MsChange],
    item: usize,
    mode: Render,
) -> Result<Vec<String>, String> {
    if item >= changes.len() {
        return Ok(Vec::new());
    }
    render(&original_names(changes)[item], mode)
}

fn is_resumable(change: &MsChange) -> bool {
    matches!(change, MsChange::CreateIndex { index, .. } if index.resumable)
}

/// Refuse a batch that cannot run as one unit. The error carries the index of the change at
/// fault.
///
/// - A resumable `CREATE INDEX` with any other change: it cannot run inside a transaction, so a
///   failure half-way would leave the earlier changes in place.
/// - A column or an index that the batch adds under a name it also renames away: the add runs
///   before the rename (module docs), so the old name is still taken.
pub fn validate_batch(changes: &[MsChange]) -> Result<(), (usize, String)> {
    use MsChange::*;
    if let Some(at) = changes.iter().position(is_resumable)
        && changes.len() > 1
    {
        return Err((
            at,
            "a resumable index change cannot run in a batch with other changes. Apply it on its own"
                .into(),
        ));
    }
    let named = original_names(changes);
    for (at, change) in named.iter().enumerate() {
        let clash = match change {
            AddColumn { table, column } => named.iter().any(|c| {
                matches!(c, RenameColumn { table: t, from, .. } if t == table && *from == column.name)
            }),
            CreateIndex { table, index } => named.iter().any(|c| {
                matches!(c, RenameIndex { table: t, from, .. } if t == table && *from == index.name)
            }),
            _ => false,
        };
        if clash {
            return Err((
                at,
                "name: the batch renames this name away and adds a new object with it. The \
                 rename runs last, so apply it in a batch of its own first"
                    .into(),
            ));
        }
    }
    Ok(())
}

/// The database the session must have when the batch runs, when it is not `current` (the
/// session's current database, `None` when unknown). A table change whose text names other
/// objects by two-part names ([`carries_names`]: a type, a default, a computed column, a
/// constraint body) resolves them in the current database, so every such change must act on one
/// database, and the host selects it. Answers `None` when the current database serves. Refused,
/// with the index of the change at fault: two such changes in two databases, and a change that
/// must move the session while another change names the current database by an empty name (the
/// move would change what that empty name means).
pub fn batch_database(
    changes: &[MsChange],
    current: Option<&str>,
) -> Result<Option<String>, (usize, String)> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut need: Option<(usize, &str)> = None;
    for (at, change) in changes.iter().enumerate() {
        if !carries_names(change) {
            continue;
        }
        let Some(db) =
            database_of(change).and_then(|d| if d.is_empty() { current } else { Some(d) })
        else {
            continue;
        };
        match need {
            Some((_, first)) if !same(first, db) => {
                return Err((
                    at,
                    format!(
                        "database: this change names objects in {db}, and another change in \
                         {first}. Apply them in separate batches"
                    ),
                ));
            }
            Some(_) => {}
            None => need = Some((at, db)),
        }
    }
    let Some((first, db)) = need else {
        return Ok(None);
    };
    if current.is_some_and(|c| same(c, db)) {
        return Ok(None);
    }
    if let Some(at) = changes
        .iter()
        .position(|c| database_of(c).is_some_and(str::is_empty))
    {
        return Err((
            at,
            format!(
                "database: change {} names objects in {db}, which is not the session's \
                 database, and this change names no database. Name its database",
                first + 1
            ),
        ));
    }
    Ok(Some(db.to_string()))
}

/// Refuse what the server does not support. The error carries the change's index.
///
/// - `ONLINE = ON` needs Enterprise, Developer or Azure, `RESUMABLE = ON` SQL Server 2019 or
///   Azure.
/// - Azure SQL Database ([`MsServer::has_server_principals`]) runs login and server-role DDL in
///   `master` only, alone and outside a transaction: such a change is refused. It also refuses a
///   name in another database (Msg 40515, [`MsServer::allows_cross_database`]): a change whose
///   database is not `current` (the session's current database) is refused.
pub fn check_server(
    changes: &[MsChange],
    server: &MsServer,
    current: Option<&str>,
) -> Result<(), (usize, String)> {
    for (at, change) in changes.iter().enumerate() {
        if !server.has_server_principals() && is_server_level(change) {
            return Err((
                at,
                "Azure SQL Database: logins and server roles are managed in master, alone and \
                 outside a transaction. Run that statement in master"
                    .into(),
            ));
        }
        if !server.allows_cross_database()
            && let Some(db) = database_of(change).filter(|d| !d.is_empty())
            && !current.is_some_and(|c| c.eq_ignore_ascii_case(db))
        {
            return Err((
                at,
                format!(
                    "database: Azure SQL Database runs no statement in another database ({db}). \
                     Connect to that database"
                ),
            ));
        }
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

/// The statement that undoes an interrupted change: `ALTER INDEX … ABORT` for a resumable
/// `CREATE INDEX`, which a timeout or a cancel leaves paused (it keeps its partial index and
/// blocks some DDL on the table). `None` for any other change.
pub fn abort_statement(change: &MsChange) -> Option<String> {
    match change {
        MsChange::CreateIndex { table, index } if index.resumable => Some(format!(
            "ALTER INDEX {} ON {} ABORT",
            ident("index name", &index.name).ok()?,
            tbl(table).ok()?
        )),
        _ => None,
    }
}

/// Every statement of a batch, in [`run_order`], each change through [`original_names`]. A batch
/// [`validate_batch`] refuses is an error.
pub fn render_batch(changes: &[MsChange], mode: Render) -> Result<Vec<String>, String> {
    validate_batch(changes).map_err(|(_, e)| e)?;
    let named = original_names(changes);
    let mut out = Vec::new();
    for i in run_order(&named) {
        out.extend(render(&named[i], mode)?);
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
        if c.sparse {
            return Err("sparse: a computed column cannot be sparse".into());
        }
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
        if c.default.is_some() {
            return Err("sparse: a sparse column has no default".into());
        }
        if c.identity.is_some() {
            return Err("sparse: an identity column cannot be sparse".into());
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

/// One token of a fragment the caller wrote.
#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A bare word (a key word, a name, a function, a variable), as written.
    Word(String),
    /// A quoted name, `[…]` or `"…"`, as written.
    Name(String),
    /// A string literal, `'…'` or `N'…'`.
    Str,
    /// A number, as written.
    Num(String),
    /// One punctuation character.
    Sym(char),
}

impl Tok {
    fn is_word(&self, word: &str) -> bool {
        matches!(self, Tok::Word(w) if w.eq_ignore_ascii_case(word))
    }

    fn shown(&self) -> String {
        match self {
            Tok::Word(w) => w.to_ascii_uppercase(),
            Tok::Name(n) | Tok::Num(n) => n.clone(),
            Tok::Str => "a string".into(),
            Tok::Sym(c) => format!("`{c}`"),
        }
    }
}

/// The punctuation a fragment may hold outside quotes.
const SYMBOLS: &str = "(),.=+-*/<>!%&|^~:";

/// Split a fragment the caller wrote into tokens. Refused: a `;` or a comment outside quotes, an
/// unbalanced quote, a control character outside quotes, and any character outside quotes that
/// is not ASCII whitespace, a letter, a digit or [`SYMBOLS`] (a Unicode look-alike of `;` or `'`
/// included). T-SQL needs no `;` between statements, so these rules alone do not stop a second
/// statement: the grammar of each field does.
fn lex(field: &str, text: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let quoted = |i: &mut usize, close: char| -> Result<String, String> {
        let start = *i;
        *i += 1;
        loop {
            match chars.get(*i) {
                None => return Err(format!("{field}: unbalanced quote")),
                Some(&x) if x == close && chars.get(*i + 1) == Some(&close) => *i += 2,
                Some(&x) if x == close => {
                    *i += 1;
                    return Ok(chars[start..*i].iter().collect());
                }
                Some(_) => *i += 1,
            }
        }
    };
    let word_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '$');
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\r' | '\n' => i += 1,
            ';' => return Err(format!("{field}: a `;` outside quotes is not allowed")),
            '-' if chars.get(i + 1) == Some(&'-') => {
                return Err(format!("{field}: a comment is not allowed"));
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                return Err(format!("{field}: a comment is not allowed"));
            }
            '\'' => {
                quoted(&mut i, '\'')?;
                out.push(Tok::Str);
            }
            '[' => out.push(Tok::Name(quoted(&mut i, ']')?)),
            '"' => out.push(Tok::Name(quoted(&mut i, '"')?)),
            c if c.is_ascii_digit() => {
                let start = i;
                while chars
                    .get(i)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '.')
                {
                    i += 1;
                }
                out.push(Tok::Num(chars[start..i].iter().collect()));
            }
            c if word_char(c) => {
                let start = i;
                while chars.get(i).is_some_and(|c| word_char(*c)) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                if word.eq_ignore_ascii_case("N") && chars.get(i) == Some(&'\'') {
                    quoted(&mut i, '\'')?;
                    out.push(Tok::Str);
                } else {
                    out.push(Tok::Word(word));
                }
            }
            c if SYMBOLS.contains(c) => {
                out.push(Tok::Sym(c));
                i += 1;
            }
            c => {
                return Err(format!(
                    "{field}: the character {:?} is not allowed outside quotes",
                    c
                ));
            }
        }
    }
    Ok(out)
}

/// Check that the parentheses of `toks` balance and never go below zero.
fn balanced(field: &str, toks: &[Tok]) -> Result<(), String> {
    let mut depth = 0i32;
    for t in toks {
        match t {
            Tok::Sym('(') => depth += 1,
            Tok::Sym(')') => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("{field}: unbalanced parenthesis"));
                }
            }
            _ => {}
        }
    }
    if depth == 0 {
        Ok(())
    } else {
        Err(format!("{field}: unbalanced parenthesis"))
    }
}

/// An expression the renderer puts in parentheses (a default, a computed column, a filter).
/// [`lex`]'s rules, and balanced parentheses keep it inside the renderer's own.
fn expr(field: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    balanced(field, &lex(field, text)?)?;
    Ok(text.to_string())
}

/// A cursor over the tokens of a constraint body.
struct Parser<'a> {
    field: &'a str,
    toks: Vec<Tok>,
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn unexpected(&self, wanted: &str) -> String {
        match self.peek() {
            Some(t) => format!(
                "{}: {} is not allowed here ({wanted})",
                self.field,
                t.shown()
            ),
            None => format!("{}: ends early ({wanted})", self.field),
        }
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let hit = self.peek().is_some_and(|t| t.is_word(word));
        if hit {
            self.at += 1;
        }
        hit
    }

    fn word(&mut self, word: &str) -> Result<(), String> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("expected {word}")))
        }
    }

    fn eat_sym(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(&Tok::Sym(c));
        if hit {
            self.at += 1;
        }
        hit
    }

    fn sym(&mut self, c: char) -> Result<(), String> {
        if self.eat_sym(c) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("expected `{c}`")))
        }
    }

    /// One name part: a bare word or a quoted name.
    fn name(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(Tok::Word(_) | Tok::Name(_)) => {
                self.at += 1;
                Ok(())
            }
            _ => Err(self.unexpected("expected a name")),
        }
    }

    /// `( … )` with anything balanced inside.
    fn group(&mut self) -> Result<(), String> {
        self.sym('(')?;
        let mut depth = 1;
        while depth > 0 {
            match self.peek() {
                None => return Err(format!("{}: unbalanced parenthesis", self.field)),
                Some(Tok::Sym('(')) => depth += 1,
                Some(Tok::Sym(')')) => depth -= 1,
                Some(_) => {}
            }
            self.at += 1;
        }
        Ok(())
    }

    /// `( name [ASC|DESC], … )`; the direction only when `sorted`.
    fn columns(&mut self, sorted: bool) -> Result<(), String> {
        self.sym('(')?;
        loop {
            self.name()?;
            if sorted && !self.eat_word("ASC") {
                self.eat_word("DESC");
            }
            if !self.eat_sym(',') {
                break;
            }
        }
        self.sym(')')
    }

    /// `PRIMARY KEY` / `UNIQUE` after its key words: `[CLUSTERED | NONCLUSTERED [HASH]] (cols)
    /// [WITH (option = value, …) | WITH FILLFACTOR = n] [ON filegroup | ON scheme (col)]`.
    fn key(&mut self) -> Result<(), String> {
        if !self.eat_word("CLUSTERED") && self.eat_word("NONCLUSTERED") {
            self.eat_word("HASH");
        }
        self.columns(true)?;
        if self.eat_word("WITH") {
            if self.eat_sym('(') {
                loop {
                    self.option()?;
                    if !self.eat_sym(',') {
                        break;
                    }
                }
                self.sym(')')?;
            } else {
                self.option()?;
            }
        }
        if self.eat_word("ON") {
            self.name()?;
            if self.peek() == Some(&Tok::Sym('(')) {
                self.sym('(')?;
                self.name()?;
                self.sym(')')?;
            }
        }
        Ok(())
    }

    /// `option = value`: a word, then a word or a number.
    fn option(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(Tok::Word(_)) => self.at += 1,
            _ => return Err(self.unexpected("expected an index option")),
        }
        self.sym('=')?;
        match self.peek() {
            Some(Tok::Word(_) | Tok::Num(_)) => {
                self.at += 1;
                Ok(())
            }
            _ => Err(self.unexpected("expected an option value")),
        }
    }

    /// `FOREIGN KEY (cols) REFERENCES [schema.]table [(cols)] [ON DELETE action]
    /// [ON UPDATE action] [NOT FOR REPLICATION]`, after `FOREIGN`.
    fn foreign_key(&mut self) -> Result<(), String> {
        self.word("KEY")?;
        self.columns(false)?;
        self.word("REFERENCES")?;
        self.name()?;
        if self.eat_sym('.') {
            self.name()?;
        }
        if self.peek() == Some(&Tok::Sym('(')) {
            self.columns(false)?;
        }
        let (mut delete, mut update) = (false, false);
        while self.eat_word("ON") {
            let seen = if self.eat_word("DELETE") {
                &mut delete
            } else if self.eat_word("UPDATE") {
                &mut update
            } else {
                return Err(self.unexpected("expected DELETE or UPDATE"));
            };
            if std::mem::replace(seen, true) {
                return Err(self.unexpected("each of ON DELETE and ON UPDATE once"));
            }
            if self.eat_word("NO") {
                self.word("ACTION")?;
            } else if self.eat_word("SET") {
                if !self.eat_word("NULL") {
                    self.word("DEFAULT")?;
                }
            } else {
                self.word("CASCADE")?;
            }
        }
        if self.eat_word("NOT") {
            self.word("FOR")?;
            self.word("REPLICATION")?;
        }
        Ok(())
    }

    /// The value of `DEFAULT value FOR col`: a parenthesized expression, a signed number, a
    /// string, `NULL`, a niladic function or a function call `[schema.]name(…)`.
    fn default_value(&mut self) -> Result<(), String> {
        const NILADIC: [&str; 6] = [
            "NULL",
            "CURRENT_TIMESTAMP",
            "CURRENT_USER",
            "SESSION_USER",
            "SYSTEM_USER",
            "USER",
        ];
        match self.peek().cloned() {
            Some(Tok::Sym('(')) => self.group(),
            Some(Tok::Sym('+' | '-')) => {
                self.at += 1;
                match self.peek() {
                    Some(Tok::Num(_)) => {
                        self.at += 1;
                        Ok(())
                    }
                    _ => Err(self.unexpected("expected a number")),
                }
            }
            Some(Tok::Num(_) | Tok::Str) => {
                self.at += 1;
                Ok(())
            }
            Some(Tok::Word(w)) if NILADIC.iter().any(|n| w.eq_ignore_ascii_case(n)) => {
                self.at += 1;
                Ok(())
            }
            Some(Tok::Word(_) | Tok::Name(_)) => {
                self.at += 1;
                if self.eat_sym('.') {
                    self.name()?;
                }
                if self.peek() == Some(&Tok::Sym('(')) {
                    self.group()
                } else {
                    Err(self.unexpected("expected a function call"))
                }
            }
            _ => Err(self.unexpected("expected a default value")),
        }
    }
}

/// A constraint body (`AddConstraint::definition`), which the renderer does not put in
/// parentheses. [`lex`]'s rules, then a strict grammar for each kind, and nothing after it:
///
/// - `PRIMARY KEY | UNIQUE [CLUSTERED | NONCLUSTERED [HASH]] (cols) [WITH (…)] [ON filegroup]`
/// - `CHECK [NOT FOR REPLICATION] (expr)`
/// - `FOREIGN KEY (cols) REFERENCES name [(cols)] [ON DELETE | ON UPDATE action]
///   [NOT FOR REPLICATION]`, an action being `NO ACTION`, `CASCADE`, `SET NULL` or `SET DEFAULT`
/// - `DEFAULT value FOR col [WITH VALUES]`
///
/// T-SQL needs no `;` between statements, so a trailing word could start a second statement:
/// anything after the grammar ends is refused.
fn constraint_body(field: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    let toks = lex(field, text)?;
    balanced(field, &toks)?;
    let mut p = Parser { field, toks, at: 0 };
    if p.eat_word("PRIMARY") {
        p.word("KEY")?;
        p.key()?;
    } else if p.eat_word("UNIQUE") {
        p.key()?;
    } else if p.eat_word("CHECK") {
        if p.eat_word("NOT") {
            p.word("FOR")?;
            p.word("REPLICATION")?;
        }
        p.group()?;
    } else if p.eat_word("FOREIGN") {
        p.foreign_key()?;
    } else if p.eat_word("DEFAULT") {
        p.default_value()?;
        p.word("FOR")?;
        p.name()?;
        if p.eat_word("WITH") {
            p.word("VALUES")?;
        }
    } else {
        return Err(p.unexpected("expected PRIMARY KEY, UNIQUE, CHECK, FOREIGN KEY or DEFAULT"));
    }
    if p.peek().is_some() {
        return Err(p.unexpected("the constraint has ended"));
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
            login_type: None,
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
                password: None,
                login_type: None,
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
                password: None,
                login_type: None,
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
            login_type: None,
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
            login_type: None,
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
        assert!(err(&def("0) DROP TABLE x --")).contains("comment"));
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
        // an interrupted resumable index is aborted, not left paused
        assert_eq!(
            abort_statement(&resumable).as_deref(),
            Some("ALTER INDEX [r] ON [Shop].[dbo].[orders] ABORT")
        );
        assert_eq!(abort_statement(&plain), None);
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
        assert_eq!(run_order(&batch), vec![1, 0, 6, 4, 7, 3, 5, 2]);
        let sql = render_batch(&batch, Render::Run).unwrap();
        assert_eq!(sql.len(), 8);
        assert!(sql[1].starts_with("DROP LOGIN"));
        assert!(sql[2].starts_with("CREATE LOGIN"));
        assert!(sql[7].contains("GRANT SELECT"));
        let bad = vec![
            DropLogin { name: "a".into() },
            DropLogin { name: "".into() },
        ];
        assert!(render_batch(&bad, Render::Run).is_err());
    }

    #[test]
    fn the_phase_table_is_stable() {
        let table = || t();
        let cases: Vec<(MsChange, u32)> = vec![
            (
                Revoke {
                    table: table(),
                    grantee: "g".into(),
                    permissions: vec!["SELECT".into()],
                    columns: vec![],
                    grant_option_only: false,
                    cascade: false,
                },
                0,
            ),
            (
                DropRoleMember {
                    database: String::new(),
                    role: "r".into(),
                    member: "m".into(),
                },
                1,
            ),
            (
                DropServerRoleMember {
                    role: "r".into(),
                    member: "m".into(),
                },
                2,
            ),
            (
                DropRole {
                    database: String::new(),
                    name: "r".into(),
                },
                3,
            ),
            (
                DropUser {
                    database: String::new(),
                    name: "u".into(),
                },
                4,
            ),
            (DropServerRole { name: "r".into() }, 5),
            (DropLogin { name: "l".into() }, 6),
            (
                SetLoginEnabled {
                    name: "l".into(),
                    enabled: true,
                },
                7,
            ),
            (
                AddServerRoleMember {
                    role: "r".into(),
                    member: "m".into(),
                },
                8,
            ),
            (
                AlterUser {
                    database: String::new(),
                    name: "u".into(),
                    attrs: UserAttrs {
                        default_schema: Some(None),
                        ..Default::default()
                    },
                },
                9,
            ),
            (
                AddRoleMember {
                    database: String::new(),
                    role: "r".into(),
                    member: "m".into(),
                },
                10,
            ),
            (
                DropColumn {
                    table: table(),
                    name: "c".into(),
                },
                11,
            ),
            (
                Deny {
                    table: table(),
                    grantee: "g".into(),
                    permissions: vec!["SELECT".into()],
                    columns: vec![],
                    cascade: false,
                },
                12,
            ),
            (
                RenameColumn {
                    table: table(),
                    from: "a".into(),
                    to: "b".into(),
                },
                13,
            ),
            (
                RenameIndex {
                    table: table(),
                    from: "a".into(),
                    to: "b".into(),
                },
                13,
            ),
            (
                RenameTable {
                    table: table(),
                    to: "x".into(),
                },
                14,
            ),
            (
                RenameLogin {
                    from: "a".into(),
                    to: "b".into(),
                },
                15,
            ),
            (
                AlterUser {
                    database: String::new(),
                    name: "u".into(),
                    attrs: UserAttrs {
                        rename: Some("v".into()),
                        ..Default::default()
                    },
                },
                15,
            ),
        ];
        for (change, want) in cases {
            assert_eq!(phase(&change), want, "{change:?}");
        }
    }

    #[test]
    fn drops_run_before_the_creates_that_reuse_a_name() {
        // drop a login and create one with its name
        let batch = vec![
            CreateLogin {
                name: "x".into(),
                source: LoginSource::Windows,
                options: LoginOptions::default(),
            },
            DropLogin { name: "x".into() },
        ];
        assert_eq!(run_order(&batch), [1, 0]);
        // drop user A, then map user B to A's login
        let batch = vec![
            CreateUser {
                database: "Shop".into(),
                name: "b".into(),
                source: UserSource::ForLogin("l".into()),
                default_schema: None,
            },
            DropUser {
                database: "Shop".into(),
                name: "a".into(),
            },
        ];
        assert_eq!(run_order(&batch), [1, 0]);
        // drop login B, then rename login A to B
        let batch = vec![
            RenameLogin {
                from: "a".into(),
                to: "b".into(),
            },
            DropLogin { name: "b".into() },
        ];
        assert_eq!(run_order(&batch), [1, 0]);
        // member drops, then role drops, then user drops, then server roles, then logins
        let batch = vec![
            DropLogin { name: "l".into() },
            DropServerRole { name: "sr".into() },
            DropUser {
                database: "Shop".into(),
                name: "u".into(),
            },
            DropRole {
                database: "Shop".into(),
                name: "r".into(),
            },
            DropServerRoleMember {
                role: "sr".into(),
                member: "l".into(),
            },
            DropRoleMember {
                database: "Shop".into(),
                role: "r".into(),
                member: "u".into(),
            },
        ];
        assert_eq!(run_order(&batch), [5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn every_change_names_the_object_before_its_rename() {
        let revoke = Revoke {
            table: t(),
            grantee: "g".into(),
            permissions: vec!["SELECT".into()],
            columns: vec!["c".into()],
            grant_option_only: false,
            cascade: false,
        };
        let batch = vec![
            RenameTable {
                table: t(),
                to: "sales".into(),
            },
            RenameColumn {
                table: t(),
                from: "c".into(),
                to: "d".into(),
            },
            SetOwner {
                table: t(),
                owner: Some("app".into()),
            },
            DropColumn {
                table: t(),
                name: "e".into(),
            },
            revoke.clone(),
            Grant {
                table: t(),
                grantee: "g".into(),
                permissions: vec!["UPDATE".into()],
                columns: vec!["c".into()],
                with_grant: false,
            },
        ];
        // the column revoke first, the owner and the drop, the grant, then the renames
        assert_eq!(run_order(&batch), [4, 2, 3, 5, 1, 0]);
        let sql = render_batch(&batch, Render::Run).unwrap();
        assert!(sql[0].starts_with("EXEC [Shop].sys.sp_executesql N'REVOKE SELECT ([c])"));
        assert!(sql[1].contains("ALTER AUTHORIZATION ON OBJECT::[dbo].[orders]"));
        assert!(sql[4].contains("@objname = N'[dbo].[orders].[c]'"));
        assert!(sql[5].contains("@objname = N'[dbo].[orders]', @newname = N'sales'"));
        // a column revoke runs before the drop of its column
        let drop = DropColumn {
            table: t(),
            name: "c".into(),
        };
        assert_eq!(run_order(&[drop, revoke]), [1, 0]);
    }

    #[test]
    fn a_change_that_names_the_new_name_is_rewritten_to_the_old() {
        let renamed = TableTarget {
            name: "sales".into(),
            ..t()
        };
        // the old convention: a change after a rename names the new name
        let batch = vec![
            RenameTable {
                table: t(),
                to: "sales".into(),
            },
            RenameColumn {
                table: renamed.clone(),
                from: "c".into(),
                to: "d".into(),
            },
            SetOwner {
                table: renamed.clone(),
                owner: None,
            },
            AlterColumn {
                table: renamed.clone(),
                name: "d".into(),
                data_type: "int".into(),
                not_null: true,
                collation: None,
            },
            SetColumnComment {
                table: renamed.clone(),
                name: "d".into(),
                comment: None,
            },
            Grant {
                table: renamed.clone(),
                grantee: "g".into(),
                permissions: vec!["SELECT".into()],
                columns: vec!["d".into()],
                with_grant: false,
            },
        ];
        let named = original_names(&batch);
        assert_eq!(named[0], batch[0], "the rename itself keeps its table");
        assert!(named[1..].iter().all(|c| table_of(c) == Some(&t())));
        assert!(matches!(&named[3], AlterColumn { name, .. } if name == "c"));
        assert!(matches!(&named[4], SetColumnComment { name, .. } if name == "c"));
        assert!(matches!(&named[5], Grant { columns, .. } if columns == &["c".to_string()]));
        assert!(
            render_in_batch(&batch, 3, Render::Run).unwrap()[0]
                .starts_with("ALTER TABLE [Shop].[dbo].[orders] ALTER COLUMN [c] int NOT NULL")
        );
        assert!(render_in_batch(&batch, 9, Render::Run).unwrap().is_empty());
        // a batch already in the original names comes back unchanged
        assert_eq!(original_names(&named), named);
        // a drop of the new name is a drop of the column that has it now
        let swap = vec![
            DropColumn {
                table: t(),
                name: "d".into(),
            },
            RenameColumn {
                table: t(),
                from: "c".into(),
                to: "d".into(),
            },
            AlterColumn {
                table: t(),
                name: "d".into(),
                data_type: "int".into(),
                not_null: false,
                collation: None,
            },
        ];
        assert_eq!(original_names(&swap), swap);
    }

    #[test]
    fn a_name_renamed_away_cannot_be_reused_in_the_batch() {
        let batch = vec![
            RenameColumn {
                table: t(),
                from: "a".into(),
                to: "b".into(),
            },
            AddColumn {
                table: t(),
                column: ColumnDef {
                    name: "a".into(),
                    data_type: "int".into(),
                    ..Default::default()
                },
            },
        ];
        let (at, e) = validate_batch(&batch).unwrap_err();
        assert_eq!(at, 1);
        assert!(e.contains("rename"), "{e}");
        let batch = vec![
            RenameIndex {
                table: t(),
                from: "i".into(),
                to: "j".into(),
            },
            CreateIndex {
                table: t(),
                index: IndexDef {
                    name: "i".into(),
                    columns: vec!["a".into()],
                    ..Default::default()
                },
            },
        ];
        assert_eq!(validate_batch(&batch).unwrap_err().0, 1);
        // a drop and a create of an index with one name stay in order
        let batch = vec![
            DropIndex {
                table: t(),
                name: "i".into(),
            },
            CreateIndex {
                table: t(),
                index: IndexDef {
                    name: "i".into(),
                    columns: vec!["a".into()],
                    ..Default::default()
                },
            },
        ];
        assert!(validate_batch(&batch).is_ok());
        assert_eq!(run_order(&batch), [0, 1]);
    }

    #[test]
    fn the_session_takes_the_database_the_fragments_name() {
        let add = |db: &str| AddConstraint {
            table: TableTarget {
                database: db.into(),
                ..t()
            },
            name: None,
            definition: "FOREIGN KEY (c) REFERENCES dbo.c (id)".into(),
            nocheck: false,
        };
        let comment = |db: &str| SetTableComment {
            table: TableTarget {
                database: db.into(),
                ..t()
            },
            comment: None,
        };
        // the session is already there
        assert_eq!(batch_database(&[add("Shop")], Some("shop")), Ok(None));
        assert_eq!(batch_database(&[add("")], Some("Shop")), Ok(None));
        // another database: the host selects it
        assert_eq!(
            batch_database(&[add("Shop"), comment("Other")], Some("master")),
            Ok(Some("Shop".into()))
        );
        assert_eq!(
            batch_database(&[add("Shop")], None),
            Ok(Some("Shop".into()))
        );
        // two databases
        let (at, e) = batch_database(&[add("Shop"), add("Other")], Some("master")).unwrap_err();
        assert_eq!(at, 1);
        assert!(e.contains("separate batches"), "{e}");
        // an empty name would change its meaning
        let (at, _) = batch_database(&[add("Shop"), comment("")], Some("master")).unwrap_err();
        assert_eq!(at, 1);
        // changes with no fragment need nothing
        assert_eq!(
            batch_database(&[comment("Other")], Some("master")),
            Ok(None)
        );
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
        let shop = Some("Shop");
        assert!(check_server(std::slice::from_ref(&online), &at(14, 3), shop).is_ok());
        let (i, e) = check_server(
            &[DropLogin { name: "a".into() }, online.clone()],
            &at(16, 2),
            shop,
        )
        .unwrap_err();
        assert_eq!(i, 1);
        assert!(e.contains("Enterprise"));
        assert!(
            check_server(std::slice::from_ref(&resumable), &at(14, 3), shop)
                .unwrap_err()
                .1
                .contains("2019")
        );
        assert!(check_server(std::slice::from_ref(&resumable), &at(15, 3), shop).is_ok());
        assert!(check_server(std::slice::from_ref(&resumable), &at(12, 5), shop).is_ok());
    }

    #[test]
    fn azure_sql_database_refuses_server_principals_and_other_databases() {
        let azure = MsServer {
            major: 12,
            engine_edition: super::super::version::ENGINE_AZURE_SQL_DATABASE,
            ..Default::default()
        };
        let mi = MsServer {
            engine_edition: super::super::version::ENGINE_AZURE_MANAGED_INSTANCE,
            ..azure.clone()
        };
        for server_level in [
            CreateLogin {
                name: "l".into(),
                source: LoginSource::External,
                options: LoginOptions::default(),
            },
            DropLogin { name: "l".into() },
            CreateServerRole {
                name: "r".into(),
                owner: None,
            },
            AddServerRoleMember {
                role: "r".into(),
                member: "m".into(),
            },
        ] {
            let batch = [
                SetTableComment {
                    table: t(),
                    comment: None,
                },
                server_level,
            ];
            let (at, e) = check_server(&batch, &azure, Some("Shop")).unwrap_err();
            assert_eq!(at, 1);
            assert!(e.contains("master"), "{e}");
            assert!(check_server(&batch, &mi, Some("Shop")).is_ok());
        }
        let user = |db: &str| CreateUser {
            database: db.into(),
            name: "u".into(),
            source: UserSource::External,
            default_schema: None,
        };
        assert!(check_server(&[user("Shop")], &azure, Some("shop")).is_ok());
        assert!(check_server(&[user("")], &azure, Some("Shop")).is_ok());
        let (_, e) = check_server(&[user("Other")], &azure, Some("Shop")).unwrap_err();
        assert!(e.contains("Other"), "{e}");
        assert!(check_server(&[user("Shop")], &azure, None).is_err());
        let grant = Grant {
            table: TableTarget {
                database: "Other".into(),
                ..t()
            },
            grantee: "g".into(),
            permissions: vec!["SELECT".into()],
            columns: vec![],
            with_grant: false,
        };
        assert!(check_server(std::slice::from_ref(&grant), &azure, Some("Shop")).is_err());
        assert!(check_server(std::slice::from_ref(&grant), &mi, Some("Shop")).is_ok());
    }

    #[test]
    fn a_constraint_body_follows_its_grammar_and_ends_there() {
        let con = |d: &str| AddConstraint {
            table: here(),
            name: None,
            definition: d.into(),
            nocheck: false,
        };
        // the review's injections: T-SQL needs no `;`
        for bad in [
            "PRIMARY KEY ([id]) ON [PRIMARY] DELETE FROM [dbo].[victims]",
            "UNIQUE ([id]) ON [PRIMARY] UPDATE [dbo].[accounts] SET [balance] = 0",
            // a quoted word after the grammar
            "PRIMARY KEY ([id]) ON [PRIMARY] [x]",
            "CHECK (a > 0) [DELETE]",
            "CHECK (a > 0) \"x\"",
            "CHECK (a > 0) N'x'",
            "DEFAULT 0 FOR [c] DELETE FROM t",
            "DEFAULT 0 FOR [c] WITH VALUES DROP TABLE t",
            "FOREIGN KEY (c) REFERENCES t (id) DELETE FROM t",
            "FOREIGN KEY (c) REFERENCES t (id) ON DELETE CASCADE ON DELETE CASCADE",
            "FOREIGN KEY (c) REFERENCES t (id) ON DELETE SET NULL TRUNCATE TABLE t",
            "FOREIGN KEY (c) REFERENCES t (id) NOT FOR REPLICATION EXEC x",
            // a batch separator, a `;`, comments
            "CHECK (a > 0) GO DROP TABLE x",
            "CHECK (a > 0); DROP TABLE x",
            "CHECK (a > 0) -- DROP TABLE x",
            "CHECK (a > 0) /* */ DROP TABLE x",
            // Unicode look-alikes and invisible characters
            "CHECK (a > 0)\u{FF1B} DROP TABLE x",
            "CHECK (a > 0)\u{2028}DROP TABLE x",
            "CHECK (a > 0)\u{200B}DROP TABLE x",
            "CHECK (a > 0)\u{0}DROP TABLE x",
            "CHECK (a > 0)\u{2019} DROP TABLE x",
            // nested and doubled brackets
            "PRIMARY KEY ([a]]] DELETE FROM x)",
            "PRIMARY KEY ([a]) ON [x]]] DELETE FROM y",
            "UNIQUE ([a] DELETE)",
            // the grammar's other gaps
            "UNIQUE (a) WITH (FILLFACTOR = 90) DELETE FROM t",
            "UNIQUE (a) WITH (FILLFACTOR = (SELECT 1))",
            "UNIQUE (a) ON fg (c) DELETE FROM t",
            "DEFAULT getdate FOR c",
            "DEFAULT 1 + 1 FOR c",
            "SELECT 1",
            "CONSTRAINT x CHECK (a > 0)",
            "CHECK a > 0",
        ] {
            assert!(render(&con(bad), Render::Run).is_err(), "{bad:?}");
        }
        assert!(
            err(&con(
                "PRIMARY KEY ([id]) ON [PRIMARY] DELETE FROM [dbo].[victims]"
            ))
            .contains("DELETE")
        );
        assert!(err(&con("CHECK (a > 0)\u{FF1B} DROP TABLE x")).contains("not allowed"));
        // what the server scripts and what a user writes
        for ok in [
            "PRIMARY KEY CLUSTERED ([id] ASC)",
            "PRIMARY KEY (id)",
            "PRIMARY KEY NONCLUSTERED HASH ([id]) WITH (BUCKET_COUNT = 1024)",
            "UNIQUE NONCLUSTERED ([a] ASC, [b] DESC) WITH (FILLFACTOR = 90, PAD_INDEX = ON) ON [PRIMARY]",
            "UNIQUE (a) WITH FILLFACTOR = 80",
            "UNIQUE (a) ON ps ([d])",
            "CHECK ([qty]>(0))",
            "CHECK NOT FOR REPLICATION (a IN (N'x;y', 'it''s'))",
            "FOREIGN KEY ([c]) REFERENCES [dbo].[t] ([id]) ON DELETE CASCADE",
            "FOREIGN KEY (c) REFERENCES t ON UPDATE NO ACTION ON DELETE SET DEFAULT NOT FOR REPLICATION",
            "DEFAULT ((0)) FOR [qty]",
            "DEFAULT -1 FOR c",
            "DEFAULT N'x' FOR c WITH VALUES",
            "DEFAULT NULL FOR c",
            "DEFAULT CURRENT_TIMESTAMP FOR c",
            "DEFAULT getdate() FOR c",
            "DEFAULT dbo.next_id() FOR c",
        ] {
            assert!(
                render(&con(ok), Render::Run).is_ok(),
                "{ok:?}: {:?}",
                render(&con(ok), Render::Run)
            );
        }
    }

    #[test]
    fn an_expression_refuses_what_could_leave_its_parentheses() {
        let def = |d: &str| SetColumnDefault {
            table: here(),
            column: "a".into(),
            drop: None,
            default: Some(d.into()),
            name: None,
        };
        for bad in [
            "0\u{FF1B} DROP TABLE x",
            "0\u{0}",
            "0\u{200B}",
            "0 ` x",
            "0 \\ x",
            "0) DROP TABLE x (0",
            "0)) ((0",
        ] {
            assert!(render(&def(bad), Render::Run).is_err(), "{bad:?}");
        }
        for ok in [
            "N'a\u{2028}b'",
            "[a\u{0}b]",
            "x.y::Point(1, 2)",
            "-1.5e3",
            "#t",
        ] {
            assert!(render(&def(ok), Render::Run).is_ok(), "{ok:?}");
        }
        let filter = CreateIndex {
            table: here(),
            index: IndexDef {
                name: "i".into(),
                columns: vec!["a".into()],
                filter: Some("a > 0) DELETE FROM t WHERE (1 = 1".into()),
                ..Default::default()
            },
        };
        assert!(err(&filter).contains("parenthesis"));
    }

    #[test]
    fn a_login_change_follows_its_login_type() {
        let alter = |t: Option<MsLoginType>, options: LoginOptions, password: bool| AlterLogin {
            name: "CORP\\ann".into(),
            options,
            password: password.then(|| LoginPassword {
                password: MsPassword("p".into()),
                must_change: true,
                unlock: false,
            }),
            login_type: t,
        };
        let policy = LoginOptions {
            check_policy: Some(true),
            ..Default::default()
        };
        let windows = Some(MsLoginType::WindowsUser);
        assert!(err(&alter(windows, policy.clone(), false)).contains("SQL logins only"));
        assert!(err(&alter(windows, LoginOptions::default(), true)).contains("SQL logins only"));
        assert!(
            err(&alter(
                Some(MsLoginType::ExternalUser),
                LoginOptions {
                    check_expiration: Some(false),
                    ..Default::default()
                },
                false
            ))
            .contains("SQL logins only")
        );
        let db = LoginOptions {
            default_database: Some("Shop".into()),
            ..Default::default()
        };
        assert!(render(&alter(windows, db, false), Render::Run).is_ok());
        assert!(
            render(
                &alter(Some(MsLoginType::Sql), policy.clone(), true),
                Render::Run
            )
            .is_ok()
        );
        assert!(render(&alter(None, policy, false), Render::Run).is_ok());
        // MUST_CHANGE with a policy turned off
        let off = LoginOptions {
            check_expiration: Some(false),
            ..Default::default()
        };
        assert!(err(&alter(Some(MsLoginType::Sql), off, true)).contains("must change"));
    }

    #[test]
    fn a_sparse_column_has_no_default_identity_or_expression() {
        let col = |f: fn(&mut ColumnDef)| {
            let mut c = ColumnDef {
                name: "c".into(),
                data_type: "int".into(),
                sparse: true,
                ..Default::default()
            };
            f(&mut c);
            AddColumn {
                table: t(),
                column: c,
            }
        };
        assert!(render(&col(|_| {}), Render::Run).is_ok());
        assert!(err(&col(|c| c.default = Some("0".into()))).contains("sparse"));
        assert!(
            err(&col(|c| {
                c.identity = Some(IdentitySpec {
                    seed: 1,
                    increment: 1,
                })
            }))
            .contains("sparse")
        );
        assert!(err(&col(|c| c.computed = Some("1".into()))).contains("sparse"));
        assert!(err(&col(|c| c.not_null = true)).contains("sparse"));
    }
}
