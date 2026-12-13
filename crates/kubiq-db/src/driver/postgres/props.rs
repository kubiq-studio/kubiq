//! The catalog read behind PostgreSQL's advanced mode: everything the table editor's property
//! tabs show, in a handful of catalog queries (PostgreSQL 13 to 18). The queries are unlogged.
//! The `rows` closure runs one query and returns its rows as text, so the shaping here is tested
//! without a server.

use super::lit;
use crate::model::{DbError, Result};
use crate::pg::ddl::render_table;
use crate::pg::{
    PgColumn, PgConstraint, PgIndex, PgOwnedSequence, PgPrivilege, PgStat, TableGeneral, TableProps,
};

pub(super) type Row = Vec<Option<String>>;

/// Separator of the lists the queries fold into one cell (the ASCII unit separator).
pub(super) const SEP: char = '\u{1f}';

pub(super) fn s(r: &Row, i: usize) -> Option<String> {
    r.get(i).cloned().flatten()
}

pub(super) fn st(r: &Row, i: usize) -> String {
    s(r, i).unwrap_or_default()
}

pub(super) fn flag(r: &Row, i: usize) -> bool {
    s(r, i).is_some_and(|t| t == "t")
}

pub(super) fn ch(r: &Row, i: usize) -> Option<char> {
    s(r, i).and_then(|t| t.chars().next())
}

pub(super) fn list(r: &Row, i: usize) -> Vec<String> {
    s(r, i)
        .filter(|t| !t.is_empty())
        .map(|t| t.split(SEP).map(String::from).collect())
        .unwrap_or_default()
}

/// The owned sequence the column query folds into one cell: the name, the type, start,
/// increment, min, max, cache and cycle. `None` when a field is missing or is not a number.
fn owned_sequence(f: &[String]) -> Option<PgOwnedSequence> {
    let [name, data_type, start, increment, min, max, cache, cycle] = f else {
        return None;
    };
    Some(PgOwnedSequence {
        name: name.clone(),
        data_type: data_type.clone(),
        start: start.parse().ok()?,
        increment: increment.parse().ok()?,
        min: min.parse().ok()?,
        max: max.parse().ok()?,
        cache: cache.parse().ok()?,
        cycle: cycle == "t",
    })
}

/// Read the properties of `schema.name` and render its DDL.
pub(super) fn read(
    schema: &str,
    name: &str,
    mut rows: impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<TableProps> {
    let general = rows(&format!(
        "SELECT n.nspname::text, c.relname::text, pg_get_userbyid(c.relowner)::text, \
           ts.spcname::text, obj_description(c.oid, 'pg_class'), c.relkind::text, \
           c.relpersistence::text, c.relrowsecurity, c.relforcerowsecurity, \
           array_to_string(c.reloptions, chr(31)), \
           (SELECT string_agg(quote_ident(pn.nspname) || '.' || quote_ident(pc.relname), \
                              chr(31) ORDER BY i.inhseqno) \
            FROM pg_inherits i JOIN pg_class pc ON pc.oid = i.inhparent \
            JOIN pg_namespace pn ON pn.oid = pc.relnamespace WHERE i.inhrelid = c.oid), \
           CASE WHEN c.relkind = 'p' THEN pg_get_partkeydef(c.oid) END, \
           CASE WHEN c.relispartition THEN pg_get_expr(c.relpartbound, c.oid) END, \
           c.oid::text, \
           CASE WHEN c.relkind IN ('v', 'm') THEN pg_get_viewdef(c.oid, true) END, \
           fs.srvname::text, array_to_string(ft.ftoptions, chr(31)), \
           CASE WHEN c.relkind = 'm' THEN c.relispopulated END, \
           current_setting('server_version_num')::int >= 170000 \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_tablespace ts ON ts.oid = c.reltablespace \
         LEFT JOIN pg_foreign_table ft ON ft.ftrelid = c.oid \
         LEFT JOIN pg_foreign_server fs ON fs.oid = ft.ftserver \
         WHERE n.nspname = {} AND c.relname = {}",
        lit(schema),
        lit(name)
    ))?;
    let g = general
        .first()
        .ok_or_else(|| DbError::NotFound(format!("table {schema}.{name}")))?;
    let oid = st(g, 13);
    if oid.is_empty() || !oid.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DbError::Query(
            "the catalog answered a bad table oid".into(),
        ));
    }
    let mut props = TableProps {
        general: TableGeneral {
            schema: st(g, 0),
            name: st(g, 1),
            owner: st(g, 2),
            tablespace: s(g, 3),
            comment: s(g, 4),
            relkind: ch(g, 5).unwrap_or('r'),
            persistence: ch(g, 6).unwrap_or('p'),
            row_security: flag(g, 7),
            force_row_security: flag(g, 8),
            options: list(g, 9),
            inherits: list(g, 10),
            partition_key: s(g, 11),
            partition_bound: s(g, 12),
            roles: Vec::new(),
            tablespaces: Vec::new(),
            view_definition: s(g, 14),
            foreign_server: s(g, 15),
            foreign_options: list(g, 16),
            populated: s(g, 17).map(|t| t == "t"),
            rebuild_loses: Vec::new(),
            maintain: flag(g, 18),
        },
        ..TableProps::default()
    };
    if props.general.relkind == 'm' {
        props.general.rebuild_loses = rebuild_loses(&oid, &mut rows)?;
    }
    props.general.roles = rows("SELECT rolname::text FROM pg_roles ORDER BY 1")?
        .iter()
        .map(|r| st(r, 0))
        .collect();
    props.general.tablespaces = rows("SELECT spcname::text FROM pg_tablespace ORDER BY 1")?
        .iter()
        .map(|r| st(r, 0))
        .collect();

    props.columns = rows(&format!(
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
           pg_get_expr(d.adbin, d.adrelid), NULLIF(a.attidentity::text, ''), \
           a.attgenerated::text IN ('s', 'v'), \
           CASE WHEN a.attcollation <> t.typcollation \
                THEN quote_ident(cn.nspname) || '.' || quote_ident(co.collname) END, \
           col_description(a.attrelid, a.attnum), \
           EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid \
                   AND i.indisprimary AND a.attnum = ANY (i.indkey)), \
           a.attgenerated::text = 'v', array_to_string(a.attfdwoptions, chr(31)), \
           (SELECT concat_ws(chr(31), quote_ident(sn.nspname) || '.' || quote_ident(sc.relname), \
                     format_type(sq.seqtypid, NULL), sq.seqstart, sq.seqincrement, sq.seqmin, \
                     sq.seqmax, sq.seqcache, sq.seqcycle) \
            FROM pg_depend dp JOIN pg_class sc ON sc.oid = dp.objid AND sc.relkind = 'S' \
            JOIN pg_namespace sn ON sn.oid = sc.relnamespace \
            JOIN pg_sequence sq ON sq.seqrelid = sc.oid \
            WHERE dp.classid = 'pg_class'::regclass AND dp.refclassid = 'pg_class'::regclass \
              AND dp.refobjid = a.attrelid AND dp.refobjsubid = a.attnum AND dp.deptype = 'a' \
            LIMIT 1) \
         FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         LEFT JOIN pg_collation co ON co.oid = a.attcollation AND a.attcollation <> t.typcollation \
         LEFT JOIN pg_namespace cn ON cn.oid = co.collnamespace \
         WHERE a.attrelid = {oid} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
    ))?
    .iter()
    .map(|r| PgColumn {
        name: st(r, 0),
        data_type: st(r, 1),
        not_null: flag(r, 2),
        default: s(r, 3),
        identity: ch(r, 4),
        generated: flag(r, 5),
        collation: s(r, 6),
        comment: s(r, 7),
        primary_key: flag(r, 8),
        generated_virtual: flag(r, 9),
        fdw_options: list(r, 10),
        owned_sequence: owned_sequence(&list(r, 11)),
    })
    .collect();

    props.constraints = rows(&format!(
        "SELECT conname::text, contype::text, pg_get_constraintdef(oid, true), convalidated, \
           obj_description(oid, 'pg_constraint') \
         FROM pg_constraint WHERE conrelid = {oid} AND contype <> 't' \
         ORDER BY array_position(ARRAY['p','u','f','c','x','n'], contype::text), conname"
    ))?
    .iter()
    .map(|r| PgConstraint {
        name: st(r, 0),
        kind: ch(r, 1).unwrap_or('c'),
        definition: st(r, 2),
        validated: flag(r, 3),
        comment: s(r, 4),
    })
    .collect();

    props.indexes = rows(&format!(
        "SELECT ic.relname::text, pg_get_indexdef(i.indexrelid), am.amname::text, \
           i.indisunique, i.indisprimary, i.indisvalid, pg_relation_size(i.indexrelid)::text, \
           s.idx_scan::text, \
           EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid \
                   AND k.conrelid = i.indrelid AND k.contype IN ('p', 'u', 'x')), \
           EXISTS (SELECT 1 FROM pg_inherits h WHERE h.inhrelid = i.indexrelid) \
         FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
         JOIN pg_am am ON am.oid = ic.relam \
         LEFT JOIN pg_stat_user_indexes s ON s.indexrelid = i.indexrelid \
         WHERE i.indrelid = {oid} ORDER BY i.indisprimary DESC, ic.relname"
    ))?
    .iter()
    .map(|r| PgIndex {
        name: st(r, 0),
        definition: st(r, 1),
        method: st(r, 2),
        unique: flag(r, 3),
        primary: flag(r, 4),
        valid: flag(r, 5),
        size_bytes: s(r, 6).and_then(|t| t.parse().ok()).unwrap_or(0),
        scans: s(r, 7).and_then(|t| t.parse().ok()),
        constraint: flag(r, 8),
        inherited: flag(r, 9),
    })
    .collect();

    // An empty `relacl` is the owner's default grant, which `acldefault` spells out.
    let acl = rows(&format!(
        "SELECT CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee)::text END, \
           pg_get_userbyid(a.grantor)::text, a.privilege_type, a.is_grantable \
         FROM pg_class c, aclexplode(COALESCE(c.relacl, acldefault('r', c.relowner))) a \
         WHERE c.oid = {oid} ORDER BY 1, 2"
    ))?;
    props.privileges = group_privileges(&acl);

    props.statistics = statistics(&rows(&format!(
        "SELECT s.seq_scan::text, s.idx_scan::text, s.n_live_tup::text, s.n_dead_tup::text, \
               s.n_tup_ins::text, s.n_tup_upd::text, s.n_tup_del::text, \
               s.last_vacuum::text, s.last_autovacuum::text, \
               s.last_analyze::text, s.last_autoanalyze::text, \
               pg_size_pretty(pg_relation_size(c.oid)), \
               pg_size_pretty(CASE WHEN c.reltoastrelid <> 0 \
                              THEN pg_total_relation_size(c.reltoastrelid) ELSE 0 END), \
               pg_size_pretty(pg_indexes_size(c.oid)), \
               pg_size_pretty(pg_total_relation_size(c.oid)) \
             FROM pg_class c LEFT JOIN pg_stat_user_tables s ON s.relid = c.oid \
             WHERE c.oid = {oid}"
    ))?);

    props.ddl = render_table(&props);
    Ok(props)
}

/// What a materialized view's rebuild (drop, then `CREATE`) cannot keep, as
/// [`crate::pg::TableGeneral::rebuild_loses`] names it. A default statistics target is `-1`
/// before PostgreSQL 17 and `NULL` from 17.
fn rebuild_loses(
    oid: &str,
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<Vec<String>> {
    let found = rows(&format!(
        "SELECT EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = {oid} AND attnum > 0 \
                        AND attacl IS NOT NULL), \
           EXISTS (SELECT 1 FROM pg_description WHERE objoid = {oid} \
                   AND classoid = 'pg_class'::regclass AND objsubid > 0), \
           EXISTS (SELECT 1 FROM pg_statistic_ext WHERE stxrelid = {oid}), \
           EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = {oid} AND attnum > 0 \
                   AND COALESCE(attstattarget::int, -1) >= 0)"
    ))?;
    let Some(r) = found.first() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (at, what) in [
        "column privileges",
        "column comments",
        "extended statistics",
        "column statistics targets",
    ]
    .into_iter()
    .enumerate()
    {
        if flag(r, at) {
            out.push(what.to_string());
        }
    }
    Ok(out)
}

/// One [`PgPrivilege`] per (grantee, grantor), keywords in table grant order.
fn group_privileges(acl: &[Row]) -> Vec<PgPrivilege> {
    group_privileges_in(acl, &crate::pg::acl::TABLE_PRIVILEGES_17)
}

/// One [`PgPrivilege`] per (grantee, grantor), keywords in the order of `all`. The rows are
/// grantee, grantor, keyword, grantable (`aclexplode`).
pub(super) fn group_privileges_in(acl: &[Row], all: &[&str]) -> Vec<PgPrivilege> {
    let rank = |k: &String| crate::pg::acl::rank_in(all, k);
    let mut out: Vec<PgPrivilege> = Vec::new();
    for r in acl {
        let (grantee, grantor) = (st(r, 0), st(r, 1));
        let at = match out
            .iter()
            .position(|p| p.grantee == grantee && p.grantor == grantor)
        {
            Some(i) => i,
            None => {
                out.push(PgPrivilege {
                    grantee,
                    grantor,
                    ..PgPrivilege::default()
                });
                out.len() - 1
            }
        };
        let kw = st(r, 2);
        if flag(r, 3) {
            out[at].grantable.push(kw.clone());
        }
        out[at].privileges.push(kw);
    }
    for p in &mut out {
        p.privileges.sort_by_key(rank);
        p.grantable.sort_by_key(rank);
    }
    out
}

/// The Statistics rows. A value the server did not report (a partitioned table has no
/// `pg_stat_user_tables` row) is left out.
fn statistics(rows: &[Row]) -> Vec<PgStat> {
    const LABELS: [&str; 15] = [
        "Sequential scans",
        "Index scans",
        "Live tuples",
        "Dead tuples",
        "Inserted tuples",
        "Updated tuples",
        "Deleted tuples",
        "Last vacuum",
        "Last autovacuum",
        "Last analyze",
        "Last autoanalyze",
        "Table size",
        "TOAST size",
        "Indexes size",
        "Total size",
    ];
    let Some(r) = rows.first() else {
        return Vec::new();
    };
    LABELS
        .iter()
        .enumerate()
        .filter_map(|(i, label)| {
            s(r, i).map(|value| PgStat {
                label: (*label).to_string(),
                value,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[Option<&str>]) -> Row {
        cells.iter().map(|c| c.map(String::from)).collect()
    }

    #[test]
    fn privileges_group_by_grantee_and_sort() {
        let acl = vec![
            row(&[Some("bob"), Some("pg"), Some("UPDATE"), Some("f")]),
            row(&[Some("bob"), Some("pg"), Some("SELECT"), Some("t")]),
            row(&[Some("PUBLIC"), Some("pg"), Some("SELECT"), Some("f")]),
        ];
        let g = group_privileges(&acl);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].privileges, ["SELECT", "UPDATE"]);
        assert_eq!(g[0].grantable, ["SELECT"]);
        assert_eq!(g[1].grantee, "PUBLIC");
    }

    #[test]
    fn statistics_skip_missing_values() {
        let mut cells: Vec<Option<&str>> = vec![None; 15];
        cells[2] = Some("10");
        cells[14] = Some("16 kB");
        let stats = statistics(&[row(&cells)]);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[0].label, "Live tuples");
        assert_eq!(stats[1].value, "16 kB");
    }

    #[test]
    fn a_missing_table_is_not_found() {
        let r = read("s", "t", |_| Ok(Vec::new()));
        assert!(matches!(r, Err(DbError::NotFound(_))));
    }

    #[test]
    fn reads_and_renders() {
        let r = read("public", "t", |sql| {
            Ok(if sql.contains("FROM pg_class c JOIN pg_namespace") {
                vec![row(&[
                    Some("public"),
                    Some("t"),
                    Some("pg"),
                    None,
                    None,
                    Some("r"),
                    Some("p"),
                    Some("f"),
                    Some("f"),
                    None,
                    None,
                    None,
                    None,
                    Some("42"),
                ])]
            } else if sql.contains("FROM pg_attribute") {
                vec![row(&[
                    Some("id"),
                    Some("integer"),
                    Some("t"),
                    None,
                    None,
                    Some("f"),
                    None,
                    None,
                    Some("t"),
                ])]
            } else {
                Vec::new()
            })
        })
        .expect("reads");
        assert_eq!(r.general.name, "t");
        assert!(r.ddl.contains("id integer NOT NULL"));
    }
}
