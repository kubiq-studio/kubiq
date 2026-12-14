//! The catalog read behind the Logins and Users panels: the server's logins and server roles
//! (`sys.server_principals`, `sys.sql_logins`, `sys.server_role_members`), and one database's
//! users and roles (`[db].sys.database_principals`, `[db].sys.database_role_members`), with the
//! memberships folded into one cell. A user is matched to its login by SID, and an
//! instance-authenticated user whose SID has no login is orphaned, when the session can see every
//! login (`VIEW ANY DEFINITION` or `ALTER ANY LOGIN`): else the orphan state is unknown. Azure SQL
//! Database shows a user database no other login, so its logins and server roles are not read.
//! The queries are unlogged, and the shaping is tested without a server.

use super::props::{Row, flag, list, s, st};
use crate::model::Result;
use crate::mssql::{
    MsAuthType, MsDatabaseRole, MsLogin, MsLoginType, MsPrincipals, MsServer, MsServerRole, MsUser,
    quote_ident,
};

/// Whether the session sees every login: only then does a SID with no login prove an orphan.
const SEES_EVERY_LOGIN: &str = "SELECT CAST(CASE \
     WHEN HAS_PERMS_BY_NAME(NULL, NULL, 'VIEW ANY DEFINITION') = 1 \
       OR HAS_PERMS_BY_NAME(NULL, NULL, 'ALTER ANY LOGIN') = 1 THEN 1 ELSE 0 END AS nvarchar(1))";

/// Members of a role, or roles of a member, folded with `NCHAR(31)`.
fn agg(name: &str, from_where: &str) -> String {
    format!(
        "CAST((SELECT STRING_AGG(CAST({name} AS nvarchar(max)), NCHAR(31)) \
         WITHIN GROUP (ORDER BY {name}) {from_where}) AS nvarchar(max))"
    )
}

/// Read the server's principals and the principals of `database`. On a server without server
/// principals ([`MsServer::has_server_principals`]) the logins and server roles are left empty
/// and [`MsPrincipals::logins_hidden`] says so.
pub(super) fn read(
    database: &str,
    server: &MsServer,
    mut rows: impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<MsPrincipals> {
    let db = quote_ident(database);
    let visible = server.has_server_principals();
    let orphan_known = visible
        && rows(SEES_EVERY_LOGIN)?
            .first()
            .is_some_and(|r| st(r, 0).trim() == "1");
    let (logins, server_roles) = if visible {
        server_principals(&mut rows)?
    } else {
        (Vec::new(), Vec::new())
    };
    let users = rows(&format!(
        "SELECT CAST(dp.name AS nvarchar(128)), CAST(dp.type AS nvarchar(1)), \
           CAST(dp.authentication_type AS nvarchar(2)), CAST(sp.name AS nvarchar(128)), \
           CONVERT(nvarchar(200), dp.sid, 1), CAST(dp.default_schema_name AS nvarchar(128)), {}, \
           CONVERT(nvarchar(30), dp.create_date, 120), CONVERT(nvarchar(30), dp.modify_date, 120) \
         FROM {db}.sys.database_principals dp \
         LEFT JOIN sys.server_principals sp ON sp.sid = dp.sid \
         WHERE dp.type IN ('S', 'U', 'G', 'E', 'X', 'C', 'K') ORDER BY dp.name",
        agg(
            "r.name",
            &format!(
                "FROM {db}.sys.database_role_members m JOIN {db}.sys.database_principals r \
                 ON r.principal_id = m.role_principal_id WHERE m.member_principal_id = dp.principal_id"
            )
        )
    ))?;
    let roles = rows(&format!(
        "SELECT CAST(r.name AS nvarchar(128)), CAST(r.is_fixed_role AS nvarchar(1)), \
           CAST(r.type AS nvarchar(1)), CAST(o.name AS nvarchar(128)), {} \
         FROM {db}.sys.database_principals r \
         LEFT JOIN {db}.sys.database_principals o ON o.principal_id = r.owning_principal_id \
         WHERE r.type IN ('R', 'A') ORDER BY r.name",
        agg(
            "m.name",
            &format!(
                "FROM {db}.sys.database_role_members rm JOIN {db}.sys.database_principals m \
                 ON m.principal_id = rm.member_principal_id WHERE rm.role_principal_id = r.principal_id"
            )
        )
    ))?;
    Ok(MsPrincipals {
        logins: logins.iter().filter_map(login).collect(),
        server_roles: server_roles.iter().map(server_role).collect(),
        database: database.to_string(),
        users: users.iter().map(|r| user(r, orphan_known)).collect(),
        database_roles: roles.iter().map(database_role).collect(),
        logins_hidden: !visible,
    })
}

/// The rows of the server's logins and of its server roles.
fn server_principals(
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<(Vec<Row>, Vec<Row>)> {
    let logins = rows(&format!(
        "SELECT CAST(sp.name AS nvarchar(128)), CAST(sp.type AS nvarchar(1)), \
           CONVERT(nvarchar(200), sp.sid, 1), CAST(sp.is_disabled AS nvarchar(1)), \
           CAST(sp.default_database_name AS nvarchar(128)), \
           CAST(sp.default_language_name AS nvarchar(128)), \
           CAST(sl.is_policy_checked AS nvarchar(1)), CAST(sl.is_expiration_checked AS nvarchar(1)), \
           CONVERT(nvarchar(30), sp.create_date, 120), CONVERT(nvarchar(30), sp.modify_date, 120), {} \
         FROM sys.server_principals sp \
         LEFT JOIN sys.sql_logins sl ON sl.principal_id = sp.principal_id \
         WHERE sp.type IN ('S', 'U', 'G', 'E', 'X', 'C', 'K') ORDER BY sp.name",
        agg(
            "r.name",
            "FROM sys.server_role_members m JOIN sys.server_principals r \
             ON r.principal_id = m.role_principal_id WHERE m.member_principal_id = sp.principal_id"
        )
    ))?;
    let server_roles = rows(&format!(
        "SELECT CAST(r.name AS nvarchar(128)), CAST(r.is_fixed_role AS nvarchar(1)), {} \
         FROM sys.server_principals r WHERE r.type = 'R' ORDER BY r.name",
        agg(
            "m.name",
            "FROM sys.server_role_members rm JOIN sys.server_principals m \
             ON m.principal_id = rm.member_principal_id WHERE rm.role_principal_id = r.principal_id"
        )
    ))?;
    Ok((logins, server_roles))
}

/// A flag that is `NULL` for a login it does not apply to.
fn opt_flag(r: &Row, i: usize) -> Option<bool> {
    s(r, i).map(|t| t == "1")
}

fn login(r: &Row) -> Option<MsLogin> {
    let name = st(r, 0);
    Some(MsLogin {
        login_type: MsLoginType::from_code(st(r, 1).trim())?,
        sid: st(r, 2),
        disabled: flag(r, 3),
        default_database: s(r, 4),
        default_language: s(r, 5),
        policy_checked: opt_flag(r, 6),
        expiration_checked: opt_flag(r, 7),
        created: st(r, 8),
        modified: st(r, 9),
        server_roles: list(r, 10),
        builtin: name.starts_with("##")
            || name.starts_with("NT SERVICE\\")
            || name.starts_with("NT AUTHORITY\\"),
        name,
    })
}

fn server_role(r: &Row) -> MsServerRole {
    let name = st(r, 0);
    MsServerRole {
        fixed: flag(r, 1) || name == "public",
        members: list(r, 2),
        name,
    }
}

const BUILTIN_USERS: [&str; 4] = ["dbo", "guest", "sys", "INFORMATION_SCHEMA"];

fn user(r: &Row, orphan_known: bool) -> MsUser {
    let name = st(r, 0);
    let auth = MsAuthType::from_code(st(r, 2).trim());
    let login = s(r, 3);
    let builtin = BUILTIN_USERS.contains(&name.as_str());
    MsUser {
        user_type: st(r, 1).trim().to_string(),
        auth,
        orphaned: orphan_known && auth == MsAuthType::Instance && login.is_none() && !builtin,
        orphan_known,
        login,
        sid: st(r, 4),
        default_schema: s(r, 5),
        roles: list(r, 6),
        builtin,
        created: st(r, 7),
        modified: st(r, 8),
        name,
    }
}

fn database_role(r: &Row) -> MsDatabaseRole {
    let name = st(r, 0);
    MsDatabaseRole {
        fixed: flag(r, 1) || name == "public",
        app_role: st(r, 2).trim() == "A",
        owner: s(r, 3),
        members: list(r, 4),
        name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells
            .iter()
            .map(|c| {
                if c.is_empty() {
                    None
                } else {
                    Some(c.to_string())
                }
            })
            .collect()
    }

    fn on_prem() -> MsServer {
        MsServer {
            major: 16,
            engine_edition: crate::mssql::version::ENGINE_ENTERPRISE,
            ..Default::default()
        }
    }

    /// The rows of [`reads_every_principal`]; `sees` answers [`SEES_EVERY_LOGIN`].
    fn catalog(sql: &str, sees: &str) -> Vec<Row> {
        if sql == SEES_EVERY_LOGIN {
            vec![row(&[sees])]
        } else if sql.contains("LEFT JOIN sys.sql_logins") {
            vec![
                row(&[
                    "app",
                    "S",
                    "0x01AB",
                    "0",
                    "Shop",
                    "us_english",
                    "1",
                    "0",
                    "2026-01-01 00:00:00",
                    "2026-01-02 00:00:00",
                    "dbcreator\u{1f}sysadmin",
                ]),
                row(&[
                    "CORP\\ann",
                    "U",
                    "0x0105",
                    "1",
                    "master",
                    "",
                    "",
                    "",
                    "x",
                    "y",
                    "",
                ]),
                row(&[
                    "##MS_PolicyEventProcessingLogin##",
                    "S",
                    "0x02",
                    "1",
                    "",
                    "",
                    "1",
                    "0",
                    "",
                    "",
                    "",
                ]),
                row(&["odd", "Z", "", "", "", "", "", "", "", "", ""]),
            ]
        } else if sql.contains("WHERE r.type = 'R'") {
            vec![
                row(&["public", "0", ""]),
                row(&["sysadmin", "1", "app\u{1f}sa"]),
            ]
        } else if sql.contains("WHERE dp.type") {
            vec![
                row(&[
                    "app",
                    "S",
                    "1",
                    "app",
                    "0x01AB",
                    "sales",
                    "db_datareader",
                    "a",
                    "b",
                ]),
                row(&["ghost", "S", "1", "", "0x99", "dbo", "", "", ""]),
                row(&["svc", "S", "0", "", "0x10", "dbo", "", "", ""]),
                row(&["dbo", "S", "1", "", "0x01", "dbo", "db_owner", "", ""]),
            ]
        } else if sql.contains("WHERE r.type IN ('R', 'A')") {
            vec![
                row(&["db_owner", "1", "R", "dbo", "dbo"]),
                row(&["public", "0", "R", "dbo", ""]),
                row(&["report", "0", "A", "dbo", ""]),
            ]
        } else {
            Vec::new()
        }
    }

    #[test]
    fn reads_every_principal() {
        let mut seen = Vec::new();
        let p = read("Shop", &on_prem(), |sql| {
            seen.push(sql.to_string());
            Ok(catalog(sql, "1"))
        })
        .unwrap();
        assert_eq!(seen.len(), 5);
        assert_eq!(seen[0], SEES_EVERY_LOGIN);
        assert!(seen[3].contains("FROM [Shop].sys.database_principals dp"));
        assert!(seen[4].contains("[Shop].sys.database_role_members rm"));
        assert!(!p.logins_hidden);

        assert_eq!(p.database, "Shop");
        assert_eq!(p.logins.len(), 3, "an unknown type is dropped");
        let app = &p.logins[0];
        assert_eq!(app.login_type, MsLoginType::Sql);
        assert_eq!(app.server_roles, ["dbcreator", "sysadmin"]);
        assert_eq!(
            (app.policy_checked, app.expiration_checked),
            (Some(true), Some(false))
        );
        assert!(!app.disabled && !app.builtin);
        let ann = &p.logins[1];
        assert_eq!(ann.login_type, MsLoginType::WindowsUser);
        assert!(ann.disabled && ann.policy_checked.is_none() && ann.default_language.is_none());
        assert!(p.logins[2].builtin);

        assert!(p.server_roles[0].fixed && p.server_roles[1].fixed);
        assert_eq!(p.server_roles[1].members, ["app", "sa"]);

        let u = &p.users;
        assert_eq!(u[0].login.as_deref(), Some("app"));
        assert_eq!(u[0].roles, ["db_datareader"]);
        assert_eq!(u[0].auth, MsAuthType::Instance);
        assert!(!u[0].orphaned);
        assert!(u[1].orphaned, "an instance user with no login");
        assert!(!u[2].orphaned, "a user without login is not orphaned");
        assert!(u[3].builtin && !u[3].orphaned);
        assert!(u.iter().all(|u| u.orphan_known));

        let r = &p.database_roles;
        assert!(r[0].fixed && !r[0].app_role);
        assert_eq!(r[0].members, ["dbo"]);
        assert!(r[1].fixed);
        assert!(r[2].app_role && !r[2].fixed);
    }

    #[test]
    fn without_view_any_definition_no_user_is_called_orphaned() {
        let p = read("Shop", &on_prem(), |sql| Ok(catalog(sql, "0"))).unwrap();
        assert_eq!(p.logins.len(), 3);
        let ghost = &p.users[1];
        assert_eq!(ghost.name, "ghost");
        assert!(
            !ghost.orphaned && !ghost.orphan_known,
            "unknown, not orphaned"
        );
        assert_eq!(crate::mssql::orphaned_users(&p).count(), 0);
    }

    #[test]
    fn azure_sql_database_reads_no_login_and_no_server_role() {
        let azure = MsServer {
            major: 12,
            engine_edition: crate::mssql::version::ENGINE_AZURE_SQL_DATABASE,
            ..Default::default()
        };
        let mut seen = Vec::new();
        let p = read("Shop", &azure, |sql| {
            seen.push(sql.to_string());
            Ok(catalog(sql, "1"))
        })
        .unwrap();
        assert_eq!(seen.len(), 2, "users and roles only: {seen:?}");
        assert!(p.logins_hidden && p.logins.is_empty() && p.server_roles.is_empty());
        assert_eq!(p.users.len(), 4);
        assert!(p.users.iter().all(|u| !u.orphaned && !u.orphan_known));
        // Managed Instance reads everything
        let mi = MsServer {
            engine_edition: crate::mssql::version::ENGINE_AZURE_MANAGED_INSTANCE,
            ..azure
        };
        let p = read("Shop", &mi, |sql| Ok(catalog(sql, "1"))).unwrap();
        assert!(!p.logins_hidden && p.logins.len() == 3 && p.users[1].orphaned);
    }

    #[test]
    fn a_failing_query_passes_through() {
        let fail = |_: &str| Err(crate::model::DbError::Query("no".into()));
        assert!(read("db", &on_prem(), fail).is_err());
    }
}
