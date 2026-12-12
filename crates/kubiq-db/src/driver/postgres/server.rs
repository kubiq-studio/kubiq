//! The catalog reads behind the Tablespaces and Settings panels (PostgreSQL 13 to 18). The `rows`
//! closure runs one query and returns its rows as text, so the shaping is tested without a server.

use crate::model::Result;
use crate::pg::{PgSetting, PgTablespace, PgTablespaces};

type Row = Vec<Option<String>>;

/// Separator of the lists the queries fold into one cell (the ASCII unit separator).
const SEP: char = '\u{1f}';

/// `pg_tablespace_size` needs CREATE on the tablespace or the rights of `pg_read_all_stats`,
/// except for the current database's own tablespace. It also fails when the tablespace's
/// directory is missing. So the list query only says where the size is allowed, and each size is
/// its own query ([`size_query`]): a size that fails is `None`, and the list still reads.
const TABLESPACES: &str = "SELECT t.spcname, pg_get_userbyid(t.spcowner), pg_tablespace_location(t.oid), \
       t.oid = (SELECT d.dattablespace FROM pg_database d WHERE d.datname = current_database()) \
         OR has_tablespace_privilege(t.oid, 'CREATE') \
         OR pg_has_role('pg_read_all_stats', 'USAGE'), \
       array_to_string(t.spcoptions, chr(31)), shobj_description(t.oid, 'pg_tablespace'), \
       t.oid::text \
     FROM pg_tablespace t ORDER BY t.spcname";

/// The size of one tablespace, by oid.
fn size_query(oid: &str) -> String {
    format!("SELECT pg_tablespace_size({oid}::oid)::text")
}

const ROLE_NAMES: &str = "SELECT rolname FROM pg_roles ORDER BY rolname";

const SETTINGS: &str = "SELECT name, setting, unit, category, short_desc, context, source, \
       pending_restart FROM pg_settings ORDER BY category, name";

fn s(r: &Row, i: usize) -> Option<String> {
    r.get(i).cloned().flatten()
}

fn st(r: &Row, i: usize) -> String {
    s(r, i).unwrap_or_default()
}

/// Every tablespace, and every role name.
pub fn tablespaces(mut rows: impl FnMut(&str) -> Result<Vec<Row>>) -> Result<PgTablespaces> {
    let tablespaces = rows(TABLESPACES)?
        .iter()
        .map(|r| {
            let name = st(r, 0);
            let oid = st(r, 6);
            let size_bytes = if s(r, 3).is_some_and(|t| t == "t")
                && !oid.is_empty()
                && oid.bytes().all(|b| b.is_ascii_digit())
            {
                rows(&size_query(&oid))
                    .ok()
                    .and_then(|v| v.first().and_then(|row| s(row, 0)))
                    .and_then(|t| t.parse().ok())
            } else {
                None
            };
            PgTablespace {
                builtin: name.starts_with("pg_"),
                owner: st(r, 1),
                location: st(r, 2),
                size_bytes,
                options: s(r, 4)
                    .filter(|t| !t.is_empty())
                    .map(|t| t.split(SEP).map(String::from).collect())
                    .unwrap_or_default(),
                comment: s(r, 5),
                name,
            }
        })
        .collect();
    let roles = rows(ROLE_NAMES)?.iter().map(|r| st(r, 0)).collect();
    Ok(PgTablespaces { tablespaces, roles })
}

/// Every server setting, by category then name.
pub fn settings(mut rows: impl FnMut(&str) -> Result<Vec<Row>>) -> Result<Vec<PgSetting>> {
    Ok(rows(SETTINGS)?
        .iter()
        .map(|r| PgSetting {
            name: st(r, 0),
            setting: st(r, 1),
            unit: s(r, 2),
            category: st(r, 3),
            short_desc: st(r, 4),
            context: st(r, 5),
            source: st(r, 6),
            pending_restart: s(r, 7).is_some_and(|t| t == "t"),
        })
        .collect())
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
    fn rows_map_to_tablespaces_and_roles() {
        let mut read = tablespaces(|sql| {
            if sql == size_query("7") {
                return Ok(vec![row(&["8192"])]);
            }
            if sql == size_query("9") {
                // the tablespace's directory is missing
                return Err(crate::model::DbError::Query(
                    "could not open directory".into(),
                ));
            }
            Ok(if sql == ROLE_NAMES {
                vec![row(&["app"]), row(&["postgres"])]
            } else {
                vec![
                    row(&[
                        "fast",
                        "app",
                        "/mnt/fast",
                        "t",
                        &format!("seq_page_cost=1.1{SEP}random_page_cost=1.5"),
                        "SSD",
                        "7",
                    ]),
                    row(&["gone", "app", "/mnt/gone", "t", "", "", "9"]),
                    row(&["pg_global", "postgres", "", "f", "", "", "1664"]),
                ]
            })
        })
        .unwrap();
        assert_eq!(read.tablespaces[1].size_bytes, None);
        read.tablespaces.remove(1);
        let fast = &read.tablespaces[0];
        assert_eq!(fast.name, "fast");
        assert_eq!(fast.owner, "app");
        assert_eq!(fast.location, "/mnt/fast");
        assert_eq!(fast.size_bytes, Some(8192));
        assert_eq!(
            fast.options,
            vec!["seq_page_cost=1.1", "random_page_cost=1.5"]
        );
        assert_eq!(fast.comment.as_deref(), Some("SSD"));
        assert!(!fast.builtin);
        let global = &read.tablespaces[1];
        assert!(global.builtin && global.size_bytes.is_none() && global.options.is_empty());
        assert_eq!(read.roles, vec!["app", "postgres"]);
    }

    #[test]
    fn rows_map_to_settings() {
        let read = settings(|_| {
            Ok(vec![
                row(&[
                    "work_mem",
                    "4096",
                    "kB",
                    "Resource Usage / Memory",
                    "Sets the work memory.",
                    "user",
                    "default",
                    "f",
                ]),
                row(&[
                    "shared_buffers",
                    "16384",
                    "8kB",
                    "Resource Usage / Memory",
                    "x",
                    "postmaster",
                    "configuration file",
                    "t",
                ]),
            ])
        })
        .unwrap();
        assert_eq!(read[0].name, "work_mem");
        assert_eq!(read[0].unit.as_deref(), Some("kB"));
        assert_eq!(read[0].context, "user");
        assert!(!read[0].pending_restart);
        assert!(read[1].pending_restart);
        assert_eq!(read[1].source, "configuration file");
    }

    #[test]
    fn a_failing_query_passes_through() {
        assert!(settings(|_| Err(crate::model::DbError::Query("no".into()))).is_err());
        assert!(tablespaces(|_| Err(crate::model::DbError::Query("no".into()))).is_err());
    }
}
