//! The catalog reads behind the object properties of the advanced mode: a database, a schema, a
//! view or a materialized view, a sequence, a function or a procedure ([`PgObjectProps`]). The
//! queries follow the server's version. They are unlogged. The `rows` closure runs one query in
//! the object's database and returns its rows as text, so the shaping here is tested without a
//! server.

use super::lit;
use super::props::{Row, ch, flag, group_privileges_in, list, s, st};
use crate::model::{DbError, Result};
use crate::pg::acl::{
    DATABASE_PRIVILEGES, FUNCTION_PRIVILEGES, SCHEMA_PRIVILEGES, SEQUENCE_PRIVILEGES,
};
use crate::pg::objects::{
    self, OwnedBy, PROCEDURES, PgAggregate, PgDatabase, PgFunction, PgObject, PgObjectProps,
    PgObjectRef, PgSchema, PgSequence, SEQUENCE_AS,
};
use crate::pg::version::{self, PgVersion};
use crate::pg::{PgPrivilege, PgStat};

/// Read the properties of `object` and render its DDL.
pub(super) fn read(
    object: &PgObjectRef,
    mut rows: impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<PgObjectProps> {
    let v = rows("SHOW server_version_num")?
        .first()
        .and_then(|r| s(r, 0))
        .and_then(|t| PgVersion::from_num(&t))
        .unwrap_or(PgVersion::MIN);
    let names = |rows: &mut dyn FnMut(&str) -> Result<Vec<Row>>,
                 sql: &str|
     -> Result<Vec<String>> { Ok(rows(sql)?.iter().map(|r| st(r, 0)).collect()) };
    let roles = names(&mut rows, "SELECT rolname::text FROM pg_roles ORDER BY 1")?;
    let tablespaces = names(
        &mut rows,
        "SELECT spcname::text FROM pg_tablespace ORDER BY 1",
    )?;
    let (object, ddl) = match object {
        PgObjectRef::Database { name } => {
            let d = database(name, v, &mut rows)?;
            let ddl = objects::database_ddl(&d);
            (PgObject::Database(d), ddl)
        }
        PgObjectRef::Schema { name, .. } => {
            let sc = schema(name, &mut rows)?;
            let ddl = objects::schema_ddl(&sc);
            (PgObject::Schema(sc), ddl)
        }
        PgObjectRef::View { schema, name, .. } => {
            let props = super::props::read(schema, name, &mut rows)?;
            if !matches!(props.general.relkind, 'v' | 'm') {
                return Err(DbError::NotFound(format!("view {schema}.{name}")));
            }
            let ddl = props.ddl.clone();
            (PgObject::View(Box::new(props)), ddl)
        }
        PgObjectRef::Sequence { schema, name, .. } => {
            if !v.has(SEQUENCE_AS) {
                return Err(DbError::Query(version::too_old(
                    "Sequence properties",
                    SEQUENCE_AS,
                    v,
                )));
            }
            let q = sequence(schema, name, &mut rows)?;
            let ddl = objects::sequence_ddl(&q);
            (PgObject::Sequence(q), ddl)
        }
        PgObjectRef::Function {
            schema, name, args, ..
        } => {
            let f = function(schema, name, args.as_deref(), v, &mut rows)?;
            let ddl = objects::function_ddl(&f);
            (PgObject::Function(f), ddl)
        }
    };
    Ok(PgObjectProps {
        version: v,
        roles,
        tablespaces,
        object,
        ddl,
    })
}

/// The privileges of the object of `oid` in `catalog`, its ACL column `acl` and owner column
/// `owner`, defaulted with `acldefault(kind, owner)`.
fn privileges(
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
    catalog: &str,
    acl: &str,
    owner: &str,
    kind: char,
    oid: &str,
    all: &[&str],
) -> Result<Vec<PgPrivilege>> {
    let acl = rows(&format!(
        "SELECT CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee)::text END, \
           pg_get_userbyid(a.grantor)::text, a.privilege_type, a.is_grantable \
         FROM {catalog} o, aclexplode(COALESCE(o.{acl}, acldefault('{kind}', o.{owner}))) a \
         WHERE o.oid = {oid} ORDER BY 1, 2"
    ))?;
    Ok(group_privileges_in(&acl, all))
}

/// The oid the catalog answered, checked to be a number before it goes into a query.
fn oid_of(r: &Row, i: usize, what: &str) -> Result<String> {
    let oid = st(r, i);
    if oid.is_empty() || !oid.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DbError::Query(format!(
            "the catalog answered a bad {what} oid"
        )));
    }
    Ok(oid)
}

fn database(
    name: &str,
    v: PgVersion,
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<PgDatabase> {
    let provider = if v.has(PgVersion::major(15)) {
        "CASE d.datlocprovider::text WHEN 'c' THEN 'libc' WHEN 'i' THEN 'icu' \
         WHEN 'b' THEN 'builtin' END"
    } else {
        "NULL::text"
    };
    let locale = if v.has(PgVersion::major(17)) {
        "d.datlocale::text"
    } else if v.has(PgVersion::major(15)) {
        "d.daticulocale::text"
    } else {
        "NULL::text"
    };
    let rules = if v.has(PgVersion::major(16)) {
        "d.daticurules::text"
    } else {
        "NULL::text"
    };
    let found = rows(&format!(
        "SELECT d.datname::text, pg_get_userbyid(d.datdba)::text, \
           pg_encoding_to_char(d.encoding)::text, d.datcollate::text, d.datctype::text, \
           {provider}, {locale}, {rules}, t.spcname::text, d.datconnlimit::text, \
           d.datistemplate, d.datallowconn, \
           CASE WHEN has_database_privilege(d.oid, 'CONNECT') \
                THEN pg_database_size(d.oid)::text END, \
           shobj_description(d.oid, 'pg_database'), d.oid::text \
         FROM pg_database d JOIN pg_tablespace t ON t.oid = d.dattablespace \
         WHERE d.datname = {}",
        lit(name)
    ))?;
    let r = found
        .first()
        .ok_or_else(|| DbError::NotFound(format!("database {name}")))?;
    let oid = oid_of(r, 14, "database")?;
    Ok(PgDatabase {
        name: st(r, 0),
        owner: st(r, 1),
        encoding: st(r, 2),
        collate: st(r, 3),
        ctype: st(r, 4),
        locale_provider: s(r, 5),
        locale: s(r, 6),
        icu_rules: s(r, 7),
        tablespace: st(r, 8),
        connection_limit: s(r, 9).and_then(|t| t.parse().ok()).unwrap_or(-1),
        is_template: flag(r, 10),
        allow_connections: flag(r, 11),
        size_bytes: s(r, 12).and_then(|t| t.parse().ok()),
        comment: s(r, 13),
        privileges: privileges(
            rows,
            "pg_database",
            "datacl",
            "datdba",
            'd',
            &oid,
            &DATABASE_PRIVILEGES,
        )?,
    })
}

fn schema(name: &str, rows: &mut impl FnMut(&str) -> Result<Vec<Row>>) -> Result<PgSchema> {
    let found = rows(&format!(
        "SELECT n.nspname::text, pg_get_userbyid(n.nspowner)::text, \
           obj_description(n.oid, 'pg_namespace'), n.oid::text \
         FROM pg_namespace n WHERE n.nspname = {}",
        lit(name)
    ))?;
    let r = found
        .first()
        .ok_or_else(|| DbError::NotFound(format!("schema {name}")))?;
    let oid = oid_of(r, 3, "schema")?;
    let counts = rows(&format!(
        "SELECT \
           (SELECT count(*) FROM pg_class WHERE relnamespace = {oid} AND relkind IN ('r', 'p'))::text, \
           (SELECT count(*) FROM pg_class WHERE relnamespace = {oid} AND relkind = 'v')::text, \
           (SELECT count(*) FROM pg_class WHERE relnamespace = {oid} AND relkind = 'm')::text, \
           (SELECT count(*) FROM pg_class WHERE relnamespace = {oid} AND relkind = 'S')::text, \
           (SELECT count(*) FROM pg_class WHERE relnamespace = {oid} AND relkind = 'f')::text, \
           (SELECT count(*) FROM pg_proc WHERE pronamespace = {oid})::text, \
           (SELECT count(*) FROM pg_type t WHERE t.typnamespace = {oid} \
              AND t.typtype NOT IN ('d', 'p') \
              AND (t.typrelid = 0 OR (SELECT c.relkind FROM pg_class c WHERE c.oid = t.typrelid) = 'c') \
              AND NOT EXISTS (SELECT 1 FROM pg_type e WHERE e.oid = t.typelem AND e.typarray = t.oid))::text, \
           (SELECT count(*) FROM pg_type WHERE typnamespace = {oid} AND typtype = 'd')::text"
    ))?;
    // A type counts the composite, enum, range and base types made with CREATE TYPE: not a
    // table's row type, not an array type.
    const LABELS: [&str; 8] = [
        "Tables",
        "Views",
        "Materialized views",
        "Sequences",
        "Foreign tables",
        "Functions",
        "Types",
        "Domains",
    ];
    let counts = counts
        .first()
        .map(|c| {
            LABELS
                .iter()
                .enumerate()
                .map(|(i, label)| PgStat {
                    label: (*label).to_string(),
                    value: st(c, i),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(PgSchema {
        name: st(r, 0),
        owner: st(r, 1),
        comment: s(r, 2),
        privileges: privileges(
            rows,
            "pg_namespace",
            "nspacl",
            "nspowner",
            'n',
            &oid,
            &SCHEMA_PRIVILEGES,
        )?,
        counts,
    })
}

fn sequence(
    schema: &str,
    name: &str,
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<PgSequence> {
    // the owning column: an `OWNED BY` (`a`) or identity (`i`) dependency on a table column
    let found = rows(&format!(
        "SELECT n.nspname::text, c.relname::text, pg_get_userbyid(c.relowner)::text, \
           format_type(q.seqtypid, NULL), q.seqstart::text, q.seqincrement::text, \
           q.seqmin::text, q.seqmax::text, q.seqcache::text, q.seqcycle, \
           o.relname::text, o.attname::text, \
           CASE WHEN has_sequence_privilege(c.oid, 'SELECT,USAGE') \
                THEN pg_sequence_last_value(c.oid)::text END, \
           obj_description(c.oid, 'pg_class'), c.oid::text, o.deptype::text \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_sequence q ON q.seqrelid = c.oid \
         LEFT JOIN LATERAL ( \
           SELECT t.relname, a.attname, d.deptype FROM pg_depend d \
           JOIN pg_class t ON t.oid = d.refobjid \
           JOIN pg_attribute a ON a.attrelid = d.refobjid AND a.attnum = d.refobjsubid \
           WHERE d.objid = c.oid AND d.classid = 'pg_class'::regclass \
             AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') LIMIT 1 \
         ) o ON true \
         WHERE c.relkind = 'S' AND n.nspname = {} AND c.relname = {}",
        lit(schema),
        lit(name)
    ))?;
    let r = found
        .first()
        .ok_or_else(|| DbError::NotFound(format!("sequence {schema}.{name}")))?;
    let oid = oid_of(r, 14, "sequence")?;
    let num = |i: usize| s(r, i).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
    let owned_by = match (s(r, 10), s(r, 11)) {
        (Some(table), Some(column)) => Some(OwnedBy { table, column }),
        _ => None,
    };
    Ok(PgSequence {
        schema: st(r, 0),
        name: st(r, 1),
        owner: st(r, 2),
        data_type: st(r, 3),
        start: num(4),
        increment: num(5),
        min: num(6),
        max: num(7),
        cache: num(8),
        cycle: flag(r, 9),
        owned_by,
        identity: s(r, 15).as_deref() == Some("i"),
        last_value: s(r, 12).and_then(|t| t.parse().ok()),
        comment: s(r, 13),
        privileges: privileges(
            rows,
            "pg_class",
            "relacl",
            "relowner",
            's',
            &oid,
            &SEQUENCE_PRIVILEGES,
        )?,
    })
}

fn function(
    schema: &str,
    name: &str,
    args: Option<&str>,
    v: PgVersion,
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<PgFunction> {
    let kind = if v.has(PROCEDURES) {
        "p.prokind::text"
    } else {
        "CASE WHEN p.proisagg THEN 'a' WHEN p.proiswindow THEN 'w' ELSE 'f' END"
    };
    let parallel = if v.has(PgVersion(90600)) {
        "p.proparallel::text"
    } else {
        "'u'"
    };
    let narrow = match args {
        Some(a) => format!(
            " AND pg_get_function_identity_arguments(p.oid) = {}",
            lit(a)
        ),
        None => String::new(),
    };
    let found = rows(&format!(
        "SELECT n.nspname::text, p.proname::text, {kind}, pg_get_function_arguments(p.oid), \
           pg_get_function_identity_arguments(p.oid), \
           CASE WHEN {kind} <> 'p' THEN pg_get_function_result(p.oid) END, \
           l.lanname::text, p.provolatile::text, p.proisstrict, p.prosecdef, {parallel}, \
           p.procost::text, p.prorows::text, array_to_string(p.proconfig, chr(31)), p.prosrc, \
           CASE WHEN {kind} IN ('f', 'p', 'w') THEN pg_get_functiondef(p.oid) END, \
           pg_get_userbyid(p.proowner)::text, obj_description(p.oid, 'pg_proc'), p.oid::text \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         JOIN pg_language l ON l.oid = p.prolang \
         WHERE n.nspname = {} AND p.proname = {}{narrow} ORDER BY 5",
        lit(schema),
        lit(name)
    ))?;
    let r = match found.as_slice() {
        [] => return Err(DbError::NotFound(format!("function {schema}.{name}"))),
        [one] => one,
        many => {
            let overloads: Vec<String> = many.iter().map(|r| format!("({})", st(r, 4))).collect();
            return Err(DbError::Query(format!(
                "{schema}.{name} is overloaded: name its arguments, one of {}",
                overloads.join(", ")
            )));
        }
    };
    let oid = oid_of(r, 18, "function")?;
    let kind = ch(r, 2).unwrap_or('f');
    let aggregate = if kind == 'a' && v.has(AGGREGATE_DDL) {
        aggregate(&oid, v, rows)?
    } else {
        None
    };
    Ok(PgFunction {
        aggregate,
        schema: st(r, 0),
        name: st(r, 1),
        kind: ch(r, 2).unwrap_or('f'),
        arguments: st(r, 3),
        identity_arguments: st(r, 4),
        result: s(r, 5),
        language: st(r, 6),
        volatility: ch(r, 7).unwrap_or('v'),
        strict: flag(r, 8),
        security_definer: flag(r, 9),
        parallel: ch(r, 10).unwrap_or('u'),
        cost: st(r, 11),
        rows: st(r, 12),
        config: list(r, 13),
        body: st(r, 14),
        definition: st(r, 15),
        owner: st(r, 16),
        comment: s(r, 17),
        privileges: privileges(
            rows,
            "pg_proc",
            "proacl",
            "proowner",
            'f',
            &oid,
            &FUNCTION_PRIVILEGES,
        )?,
    })
}

/// `aggcombinefn` and the other columns [`aggregate`] reads.
const AGGREGATE_DDL: PgVersion = PgVersion(90600);

/// The `pg_aggregate` row of the aggregate `oid`. `None` when the catalog has none.
fn aggregate(
    oid: &str,
    v: PgVersion,
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<Option<PgAggregate>> {
    let modify = if v.has(PgVersion::major(11)) {
        "a.aggfinalmodify::text, a.aggmfinalmodify::text"
    } else {
        "NULL::text, NULL::text"
    };
    let func = |col: &str| format!("NULLIF({col}::oid, 0)::regproc::text");
    let found = rows(&format!(
        "SELECT a.aggkind::text, a.aggtransfn::regproc::text, format_type(a.aggtranstype, NULL), \
           a.aggtransspace::text, {}, a.aggfinalextra, {modify}, {}, {}, {}, a.agginitval, \
           {}, {}, CASE WHEN a.aggmtranstype <> 0 THEN format_type(a.aggmtranstype, NULL) END, \
           a.aggmtransspace::text, {}, a.aggmfinalextra, a.aggminitval, \
           NULLIF(a.aggsortop, 0)::regoper::text \
         FROM pg_aggregate a WHERE a.aggfnoid = {oid}",
        func("a.aggfinalfn"),
        func("a.aggcombinefn"),
        func("a.aggserialfn"),
        func("a.aggdeserialfn"),
        func("a.aggmtransfn"),
        func("a.aggminvtransfn"),
        func("a.aggmfinalfn"),
    ))?;
    let Some(r) = found.first() else {
        return Ok(None);
    };
    let num = |i: usize| s(r, i).and_then(|t| t.parse::<i32>().ok()).unwrap_or(0);
    Ok(Some(PgAggregate {
        kind: ch(r, 0).unwrap_or('n'),
        sfunc: st(r, 1),
        stype: st(r, 2),
        sspace: num(3),
        finalfunc: s(r, 4),
        finalfunc_extra: flag(r, 5),
        finalfunc_modify: ch(r, 6),
        mfinalfunc_modify: ch(r, 7),
        combinefunc: s(r, 8),
        serialfunc: s(r, 9),
        deserialfunc: s(r, 10),
        initcond: s(r, 11),
        msfunc: s(r, 12),
        minvfunc: s(r, 13),
        mstype: s(r, 14),
        msspace: num(15),
        mfinalfunc: s(r, 16),
        mfinalfunc_extra: flag(r, 17),
        minitcond: s(r, 18),
        sortop: s(r, 19),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[Option<&str>]) -> Row {
        cells.iter().map(|c| c.map(String::from)).collect()
    }

    #[test]
    fn a_missing_object_is_not_found() {
        let r = read(
            &PgObjectRef::Schema {
                database: None,
                name: "nope".into(),
            },
            |_| Ok(Vec::new()),
        );
        assert!(matches!(r, Err(DbError::NotFound(_))));
    }

    #[test]
    fn an_overloaded_function_asks_for_its_arguments() {
        let fun = |args: &str| {
            let mut cells: Vec<Option<&str>> = vec![Some("x"); 19];
            cells[4] = Some(args);
            cells[18] = Some("1");
            row(&cells)
        };
        let r = read(
            &PgObjectRef::Function {
                database: None,
                schema: "public".into(),
                name: "f".into(),
                args: None,
            },
            |sql| {
                Ok(if sql.contains("FROM pg_proc p") {
                    vec![fun("integer"), fun("text")]
                } else {
                    Vec::new()
                })
            },
        );
        let Err(DbError::Query(e)) = r else {
            panic!("expected an error")
        };
        assert!(e.contains("(integer), (text)"));
    }

    #[test]
    fn a_database_reads_and_renders() {
        let r = read(
            &PgObjectRef::Database {
                name: "shop".into(),
            },
            |sql| {
                Ok(if sql.starts_with("SHOW") {
                    vec![row(&[Some("160002")])]
                } else if sql.contains("FROM pg_database d JOIN") {
                    assert!(sql.contains("daticurules"));
                    vec![row(&[
                        Some("shop"),
                        Some("app"),
                        Some("UTF8"),
                        Some("C"),
                        Some("C"),
                        Some("libc"),
                        None,
                        None,
                        Some("pg_default"),
                        Some("-1"),
                        Some("f"),
                        Some("t"),
                        Some("8192"),
                        None,
                        Some("5"),
                    ])]
                } else {
                    Vec::new()
                })
            },
        )
        .expect("reads");
        assert_eq!(r.version, PgVersion(160002));
        let PgObject::Database(d) = &r.object else {
            panic!("a database")
        };
        assert_eq!(d.size_bytes, Some(8192));
        assert!(r.ddl.contains("CREATE DATABASE shop"));
    }
}
