//! The catalog read behind the Roles panel: every role with its attributes, memberships in both
//! directions, per-role and per-database settings, comment and open sessions, in one query
//! (PostgreSQL 13 to 18).
//! From PostgreSQL 16, `pg_auth_members` keeps one row per grantor: the query folds them into one
//! membership per role, with the admin option when any grant has it, and keeps the grantor names
//! so a revoke can name each grant (`GRANTED BY`). Before 16 the grantor lists stay empty.
//! The `rows` closure runs the query and returns its rows as text, so the shaping is tested
//! without a server.

use crate::model::Result;
use crate::pg::{PgRole, RoleDbParameter, RoleMembership};

type Row = Vec<Option<String>>;

/// Separator of the lists the query folds into one cell (the ASCII unit separator).
const SEP: char = '\u{1f}';
/// Separator inside one list entry (the ASCII record separator).
const PART: char = '\u{1e}';
/// Separator of the grantor names inside one membership (the ASCII group separator).
const GROUP: char = '\u{1d}';

const QUERY: &str = "SELECT r.rolname, r.rolcanlogin, r.rolsuper, r.rolcreatedb, r.rolcreaterole, \
       r.rolinherit, r.rolreplication, r.rolbypassrls, r.rolconnlimit, r.rolvaliduntil::text, \
       COALESCE(r.rolvaliduntil < now(), false), \
       (SELECT string_agg(x.rolname || chr(30) || x.admin::text || chr(30) || COALESCE(x.grantors, '') \
                          || chr(30) || COALESCE(x.admin_grantors, ''), chr(31) ORDER BY x.rolname) \
        FROM (SELECT g.rolname, bool_or(am.admin_option) AS admin, \
                     string_agg(gr.rolname, chr(29) ORDER BY gr.rolname) \
                       FILTER (WHERE current_setting('server_version_num')::int >= 160000) AS grantors, \
                     string_agg(gr.rolname, chr(29) ORDER BY gr.rolname) \
                       FILTER (WHERE am.admin_option \
                               AND current_setting('server_version_num')::int >= 160000) AS admin_grantors \
              FROM pg_auth_members am JOIN pg_roles g ON g.oid = am.roleid \
              LEFT JOIN pg_roles gr ON gr.oid = am.grantor \
              WHERE am.member = r.oid GROUP BY g.rolname) x), \
       (SELECT string_agg(DISTINCT m.rolname, chr(31) ORDER BY m.rolname) \
        FROM pg_auth_members am JOIN pg_roles m ON m.oid = am.member WHERE am.roleid = r.oid), \
       (SELECT string_agg(c, chr(31) ORDER BY c) \
        FROM pg_db_role_setting s, unnest(s.setconfig) c \
        WHERE s.setrole = r.oid AND s.setdatabase = 0), \
       shobj_description(r.oid, 'pg_authid'), \
       (SELECT count(*) FROM pg_stat_activity a WHERE a.usename = r.rolname)::text, \
       (SELECT string_agg(d.datname || chr(30) || c, chr(31) ORDER BY d.datname, c) \
        FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase, \
             unnest(s.setconfig) c WHERE s.setrole = r.oid) \
     FROM pg_roles r ORDER BY r.rolname";

pub fn read(mut rows: impl FnMut(&str) -> Result<Vec<Row>>) -> Result<Vec<PgRole>> {
    Ok(rows(QUERY)?.iter().map(role).collect())
}

fn s(r: &Row, i: usize) -> Option<String> {
    r.get(i).cloned().flatten()
}

fn st(r: &Row, i: usize) -> String {
    s(r, i).unwrap_or_default()
}

fn flag(r: &Row, i: usize) -> bool {
    s(r, i).is_some_and(|t| t == "t")
}

fn list(r: &Row, i: usize) -> Vec<String> {
    s(r, i)
        .filter(|t| !t.is_empty())
        .map(|t| t.split(SEP).map(String::from).collect())
        .unwrap_or_default()
}

fn role(r: &Row) -> PgRole {
    let name = st(r, 0);
    let member_of = list(r, 11)
        .iter()
        .map(|entry| {
            let mut parts = entry.split(PART);
            let role = parts.next().unwrap_or_default();
            let admin = parts.next().unwrap_or("f");
            let names = |part: Option<&str>| -> Vec<String> {
                part.filter(|p| !p.is_empty())
                    .map(|p| p.split(GROUP).map(String::from).collect())
                    .unwrap_or_default()
            };
            RoleMembership {
                role: role.to_string(),
                admin: admin == "true" || admin == "t",
                grantors: names(parts.next()),
                admin_grantors: names(parts.next()),
            }
        })
        .collect();
    PgRole {
        builtin: name.starts_with("pg_"),
        login: flag(r, 1),
        superuser: flag(r, 2),
        createdb: flag(r, 3),
        createrole: flag(r, 4),
        inherit: flag(r, 5),
        replication: flag(r, 6),
        bypassrls: flag(r, 7),
        connection_limit: st(r, 8).parse().unwrap_or(-1),
        valid_until: s(r, 9),
        expired: flag(r, 10),
        member_of,
        members: list(r, 12),
        parameters: list(r, 13),
        db_parameters: list(r, 16)
            .iter()
            .filter_map(|entry| {
                let (database, setting) = entry.split_once(PART)?;
                Some(RoleDbParameter {
                    database: database.to_string(),
                    setting: setting.to_string(),
                })
            })
            .collect(),
        comment: s(r, 14),
        sessions: st(r, 15).parse().unwrap_or(0),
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

    #[test]
    fn a_row_maps_to_a_role() {
        let app = row(&[
            "app",
            "t",
            "f",
            "t",
            "f",
            "t",
            "f",
            "f",
            "10",
            "2030-01-01 00:00:00+00",
            "f",
            &format!("staff{PART}true{PART}admin{GROUP}boss{PART}boss{SEP}ro{PART}false"),
            "",
            &format!("search_path=a{SEP}work_mem=4MB"),
            "the app",
            "3",
            &format!("shop{PART}work_mem=64MB{SEP}stats{PART}search_path=a, b"),
        ]);
        let roles = read(|_| Ok(vec![app.clone()])).unwrap();
        let r = &roles[0];
        assert_eq!(r.name, "app");
        assert!(r.login && r.createdb && r.inherit && !r.superuser && !r.builtin && !r.expired);
        assert_eq!(r.connection_limit, 10);
        assert_eq!(r.valid_until.as_deref(), Some("2030-01-01 00:00:00+00"));
        assert_eq!(
            r.member_of,
            vec![
                RoleMembership {
                    role: "staff".into(),
                    admin: true,
                    grantors: vec!["admin".into(), "boss".into()],
                    admin_grantors: vec!["boss".into()],
                },
                RoleMembership {
                    role: "ro".into(),
                    admin: false,
                    ..Default::default()
                }
            ]
        );
        assert!(r.members.is_empty());
        assert_eq!(r.parameters, vec!["search_path=a", "work_mem=4MB"]);
        assert_eq!(
            r.db_parameters,
            vec![
                RoleDbParameter {
                    database: "shop".into(),
                    setting: "work_mem=64MB".into()
                },
                RoleDbParameter {
                    database: "stats".into(),
                    setting: "search_path=a, b".into()
                },
            ]
        );
        assert_eq!(r.comment.as_deref(), Some("the app"));
        assert_eq!(r.sessions, 3);
    }

    #[test]
    fn built_in_and_expired_roles_are_marked() {
        let builtin = row(&[
            "pg_monitor",
            "f",
            "f",
            "f",
            "f",
            "t",
            "f",
            "f",
            "-1",
            "",
            "f",
            "",
            "x",
            "",
            "",
            "0",
        ]);
        let old = row(&[
            "old",
            "t",
            "f",
            "f",
            "f",
            "t",
            "f",
            "f",
            "-1",
            "2001-01-01",
            "t",
            "",
            "",
            "",
            "",
            "1",
        ]);
        let roles = read(|_| Ok(vec![builtin.clone(), old.clone()])).unwrap();
        assert!(roles[0].builtin && roles[0].valid_until.is_none());
        assert_eq!(roles[0].members, vec!["x"]);
        assert_eq!(roles[0].connection_limit, -1);
        assert!(roles[1].expired && !roles[1].builtin);
    }

    #[test]
    fn a_failing_query_passes_through() {
        let err = read(|_| Err(crate::model::DbError::Query("no".into())));
        assert!(err.is_err());
    }
}
