//! The catalog read behind SQL Server's advanced mode: everything the table editor's property tabs
//! show, in a handful of catalog queries (SQL Server 2017 and later, Azure). Every catalog view is
//! three-part qualified with the database, so the session never switches database. The queries
//! are unlogged. Every cell is cast to `nvarchar`, and the `rows` closure answers it as text, so
//! the shaping here is tested without a server.
//!
//! Two reads are best effort, and a failure leaves their fields empty: the index usage counters
//! (`sys.dm_db_index_usage_stats`, which needs `VIEW SERVER STATE`) and the statistics properties
//! (`sys.dm_db_stats_properties`, run through `[db].sys.sp_executesql` because it reads the
//! current database).

use super::NATIVE_TYPE;
use crate::model::{DbError, Result};
use crate::mssql::ddl::{render_index, render_table};
use crate::mssql::{
    MsColumn, MsConstraint, MsConstraintKind, MsGrantState, MsIdentity, MsIndex, MsPermission,
    MsStat, MsStatistic, MsTableGeneral, TableProps, permission_rank, quote_ident, quote_literal,
};

pub(super) type Row = Vec<Option<String>>;

/// Separator of the lists the queries fold into one cell (`NCHAR(31)`, the unit separator).
pub(super) const SEP: char = '\u{1f}';

pub(super) fn s(r: &Row, i: usize) -> Option<String> {
    r.get(i).cloned().flatten()
}

pub(super) fn st(r: &Row, i: usize) -> String {
    s(r, i).unwrap_or_default()
}

/// A `bit` cast to text.
pub(super) fn flag(r: &Row, i: usize) -> bool {
    s(r, i).is_some_and(|t| t == "1")
}

pub(super) fn num(r: &Row, i: usize) -> Option<i64> {
    s(r, i).and_then(|t| t.trim().parse().ok())
}

pub(super) fn list(r: &Row, i: usize) -> Vec<String> {
    s(r, i)
        .filter(|t| !t.is_empty())
        .map(|t| t.split(SEP).map(String::from).collect())
        .unwrap_or_default()
}

/// `STRING_AGG` of `expr` over `from_where`, ordered by `order`, folded with [`SEP`].
fn agg(expr: &str, order: &str, from_where: &str) -> String {
    format!(
        "CAST((SELECT STRING_AGG(CAST({expr} AS nvarchar(max)), NCHAR(31)) \
         WITHIN GROUP (ORDER BY {order}) {from_where}) AS nvarchar(max))"
    )
}

/// Read the properties of `[database].[schema].[name]` and script its DDL.
pub(super) fn read(
    database: &str,
    schema: &str,
    name: &str,
    mut rows: impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<TableProps> {
    let db = quote_ident(database);
    let general = rows(&format!(
        "SELECT CAST(s.name AS nvarchar(128)), CAST(t.name AS nvarchar(128)), \
           CAST(op.name AS nvarchar(128)), CAST(so.name AS nvarchar(128)), \
           CAST(CASE WHEN ds.type = 'FG' THEN ds.name END AS nvarchar(128)), \
           CAST(CASE WHEN ds.type = 'PS' THEN ds.name END AS nvarchar(128)), \
           CAST(pc.name AS nvarchar(128)), \
           CAST(CASE WHEN lob.data_space_id <> ds.data_space_id THEN lob.name END AS nvarchar(128)), \
           CAST(p.data_compression_desc AS nvarchar(60)), CAST(ep.value AS nvarchar(4000)), \
           CAST(t.temporal_type AS nvarchar(3)), \
           CAST(QUOTENAME(hs.name) + N'.' + QUOTENAME(ht.name) AS nvarchar(300)), \
           CAST(pcs.name AS nvarchar(128)), CAST(pce.name AS nvarchar(128)), \
           CAST(t.is_memory_optimized AS nvarchar(1)), \
           CAST(CASE WHEN t.is_memory_optimized = 1 THEN t.durability_desc END AS nvarchar(60)), \
           CAST(t.lock_escalation_desc AS nvarchar(60)), \
           CAST(t.is_node AS nvarchar(1)), CAST(t.is_edge AS nvarchar(1)), \
           CONVERT(nvarchar(30), t.create_date, 120), CONVERT(nvarchar(30), t.modify_date, 120), \
           CAST(t.object_id AS nvarchar(20)) \
         FROM {db}.sys.tables t \
         JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         LEFT JOIN {db}.sys.database_principals op ON op.principal_id = t.principal_id \
         LEFT JOIN {db}.sys.database_principals so ON so.principal_id = s.principal_id \
         LEFT JOIN {db}.sys.indexes i ON i.object_id = t.object_id AND i.index_id IN (0, 1) \
         LEFT JOIN {db}.sys.data_spaces ds ON ds.data_space_id = i.data_space_id \
         LEFT JOIN {db}.sys.index_columns pic ON pic.object_id = t.object_id \
           AND pic.index_id = i.index_id AND pic.partition_ordinal = 1 \
         LEFT JOIN {db}.sys.columns pc ON pc.object_id = t.object_id AND pc.column_id = pic.column_id \
         LEFT JOIN {db}.sys.data_spaces lob ON lob.data_space_id = t.lob_data_space_id \
         LEFT JOIN {db}.sys.partitions p ON p.object_id = t.object_id AND p.index_id = i.index_id \
           AND p.partition_number = 1 \
         LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 1 AND ep.major_id = t.object_id \
           AND ep.minor_id = 0 AND ep.name = N'MS_Description' \
         LEFT JOIN {db}.sys.tables ht ON ht.object_id = t.history_table_id \
         LEFT JOIN {db}.sys.schemas hs ON hs.schema_id = ht.schema_id \
         LEFT JOIN {db}.sys.periods pe ON pe.object_id = t.object_id \
         LEFT JOIN {db}.sys.columns pcs ON pcs.object_id = t.object_id AND pcs.column_id = pe.start_column_id \
         LEFT JOIN {db}.sys.columns pce ON pce.object_id = t.object_id AND pce.column_id = pe.end_column_id \
         WHERE s.name = {} AND t.name = {}",
        quote_literal(schema),
        quote_literal(name)
    ))?;
    let g = general
        .first()
        .ok_or_else(|| DbError::NotFound(format!("table {database}.{schema}.{name}")))?;
    let oid = st(g, 21);
    if oid.is_empty()
        || !oid
            .trim_start_matches('-')
            .bytes()
            .all(|b| b.is_ascii_digit())
    {
        return Err(DbError::Query(
            "the catalog answered a bad object id".into(),
        ));
    }
    let period = match (s(g, 12), s(g, 13)) {
        (Some(a), Some(b)) => Some((a, b)),
        _ => None,
    };
    let mut props = TableProps {
        general: MsTableGeneral {
            database: database.to_string(),
            schema: st(g, 0),
            name: st(g, 1),
            owner: s(g, 2),
            schema_owner: st(g, 3),
            filegroup: s(g, 4),
            partition_scheme: s(g, 5),
            partition_column: s(g, 6),
            lob_filegroup: s(g, 7),
            compression: s(g, 8),
            comment: s(g, 9),
            temporal_type: num(g, 10).and_then(|n| u8::try_from(n).ok()).unwrap_or(0),
            history_table: s(g, 11),
            period,
            memory_optimized: flag(g, 14),
            durability: s(g, 15),
            lock_escalation: st(g, 16),
            is_node: flag(g, 17),
            is_edge: flag(g, 18),
            created: st(g, 19),
            modified: st(g, 20),
            principals: Vec::new(),
            filegroups: Vec::new(),
        },
        ..TableProps::default()
    };
    props.general.principals = rows(&format!(
        "SELECT CAST(name AS nvarchar(128)) FROM {db}.sys.database_principals \
         WHERE type IN ('S', 'U', 'G', 'E', 'X', 'R') \
           AND name NOT IN (N'guest', N'sys', N'INFORMATION_SCHEMA', N'public') ORDER BY name"
    ))?
    .iter()
    .map(|r| st(r, 0))
    .collect();
    props.general.filegroups = rows(&format!(
        "SELECT CAST(name AS nvarchar(128)) FROM {db}.sys.filegroups ORDER BY name"
    ))?
    .iter()
    .map(|r| st(r, 0))
    .collect();

    props.columns = rows(&format!(
        "SELECT CAST(c.name AS nvarchar(128)), \
           CAST(CASE WHEN ty.is_user_defined = 1 THEN QUOTENAME(ts.name) + N'.' + QUOTENAME(ty.name) \
                ELSE {NATIVE_TYPE} END AS nvarchar(300)), \
           CAST(c.is_nullable AS nvarchar(1)), \
           CAST(dc.definition AS nvarchar(4000)), CAST(dc.name AS nvarchar(128)), \
           CAST(ic.seed_value AS nvarchar(40)), CAST(ic.increment_value AS nvarchar(40)), \
           CAST(ic.is_not_for_replication AS nvarchar(1)), \
           CAST(cc.definition AS nvarchar(4000)), CAST(cc.is_persisted AS nvarchar(1)), \
           CAST(c.collation_name AS nvarchar(128)), \
           CAST(c.is_sparse AS nvarchar(1)), CAST(c.is_rowguidcol AS nvarchar(1)), \
           CAST(mc.masking_function AS nvarchar(4000)), \
           CAST(CASE c.generated_always_type WHEN 1 THEN N'ROW START' WHEN 2 THEN N'ROW END' END \
                AS nvarchar(20)), \
           CAST(c.is_hidden AS nvarchar(1)), CAST(ep.value AS nvarchar(4000)), \
           CAST(CASE WHEN EXISTS (SELECT 1 FROM {db}.sys.indexes pk \
                  JOIN {db}.sys.index_columns k ON k.object_id = pk.object_id AND k.index_id = pk.index_id \
                  WHERE pk.object_id = c.object_id AND pk.is_primary_key = 1 \
                    AND k.column_id = c.column_id) THEN 1 ELSE 0 END AS nvarchar(1)) \
         FROM {db}.sys.columns c \
         JOIN {db}.sys.types ty ON ty.user_type_id = c.user_type_id \
         JOIN {db}.sys.schemas ts ON ts.schema_id = ty.schema_id \
         LEFT JOIN {db}.sys.default_constraints dc ON dc.object_id = c.default_object_id \
         LEFT JOIN {db}.sys.identity_columns ic ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
         LEFT JOIN {db}.sys.computed_columns cc ON cc.object_id = c.object_id AND cc.column_id = c.column_id \
         LEFT JOIN {db}.sys.masked_columns mc ON mc.object_id = c.object_id AND mc.column_id = c.column_id \
         LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 1 AND ep.major_id = c.object_id \
           AND ep.minor_id = c.column_id AND ep.name = N'MS_Description' \
         WHERE c.object_id = {oid} AND c.graph_type IS NULL ORDER BY c.column_id"
    ))?
    .iter()
    .map(column)
    .collect();

    props.constraints = constraints(&db, &oid, &mut rows)?;

    let index_cols = |cond: &str, desc: &str| {
        agg(
            &format!("QUOTENAME(col.name){desc}"),
            "ic.key_ordinal, ic.index_column_id",
            &format!(
                "FROM {db}.sys.index_columns ic JOIN {db}.sys.columns col \
                 ON col.object_id = ic.object_id AND col.column_id = ic.column_id \
                 CROSS JOIN (SELECT i.type AS itype) o \
                 WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id AND {cond}"
            ),
        )
    };
    let keys = index_cols(
        "(ic.key_ordinal > 0 OR (i.type = 6 AND ic.is_included_column = 1))",
        " + CASE WHEN o.itype IN (5, 6, 7) THEN N'' WHEN ic.is_descending_key = 1 THEN N' DESC' \
         ELSE N' ASC' END",
    );
    let included = index_cols("ic.is_included_column = 1 AND i.type NOT IN (5, 6)", "");
    let index_rows = rows(&format!(
        "SELECT CAST(i.name AS nvarchar(128)), CAST(i.type_desc AS nvarchar(60)), \
           CAST(i.is_unique AS nvarchar(1)), CAST(i.is_primary_key AS nvarchar(1)), \
           CAST(i.is_unique_constraint AS nvarchar(1)), {keys}, {included}, \
           CAST(i.filter_definition AS nvarchar(4000)), CAST(i.is_disabled AS nvarchar(1)), \
           CAST(i.fill_factor AS nvarchar(3)), CAST(ds.name AS nvarchar(128)), \
           CAST(p.data_compression_desc AS nvarchar(60)), \
           CAST((SELECT SUM(au.used_pages) FROM {db}.sys.partitions pp \
                 JOIN {db}.sys.allocation_units au ON au.container_id = pp.partition_id \
                 WHERE pp.object_id = i.object_id AND pp.index_id = i.index_id) AS nvarchar(20)), \
           CAST(ep.value AS nvarchar(4000)), CAST(i.index_id AS nvarchar(10)), \
           CAST(hi.bucket_count AS nvarchar(20)) \
         FROM {db}.sys.indexes i \
         LEFT JOIN {db}.sys.hash_indexes hi ON hi.object_id = i.object_id AND hi.index_id = i.index_id \
         LEFT JOIN {db}.sys.data_spaces ds ON ds.data_space_id = i.data_space_id AND ds.type = 'FG' \
         LEFT JOIN {db}.sys.partitions p ON p.object_id = i.object_id AND p.index_id = i.index_id \
           AND p.partition_number = 1 \
         LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 7 AND ep.major_id = i.object_id \
           AND ep.minor_id = i.index_id AND ep.name = N'MS_Description' \
         WHERE i.object_id = {oid} AND i.type > 0 AND i.is_hypothetical = 0 \
         ORDER BY i.is_primary_key DESC, i.name"
    ))?;
    let usage = rows(&format!(
        "SELECT CAST(index_id AS nvarchar(10)), CAST(user_seeks AS nvarchar(20)), \
           CAST(user_scans AS nvarchar(20)), CAST(user_lookups AS nvarchar(20)), \
           CAST(user_updates AS nvarchar(20)) \
         FROM sys.dm_db_index_usage_stats \
         WHERE database_id = DB_ID({}) AND object_id = {oid}",
        quote_literal(database)
    ))
    .unwrap_or_default();
    props.indexes = indexes(&props.general, &index_rows, &usage);

    let perms = rows(&format!(
        "SELECT CAST(gp.name AS nvarchar(128)), CAST(gr.name AS nvarchar(128)), \
           CAST(p.permission_name AS nvarchar(128)), CAST(c.name AS nvarchar(128)), \
           CAST(p.state AS nvarchar(1)) \
         FROM {db}.sys.database_permissions p \
         JOIN {db}.sys.database_principals gp ON gp.principal_id = p.grantee_principal_id \
         JOIN {db}.sys.database_principals gr ON gr.principal_id = p.grantor_principal_id \
         LEFT JOIN {db}.sys.columns c ON p.minor_id <> 0 AND c.object_id = p.major_id \
           AND c.column_id = p.minor_id \
         WHERE p.class = 1 AND p.major_id = {oid}"
    ))?;
    props.permissions = permissions(&perms);

    let stats = rows(&format!(
        "SELECT CAST(st.name AS nvarchar(128)), {}, \
           CAST(st.auto_created AS nvarchar(1)), CAST(st.user_created AS nvarchar(1)), \
           CAST(st.no_recompute AS nvarchar(1)), CAST(st.filter_definition AS nvarchar(4000)), \
           CAST(st.stats_id AS nvarchar(10)) \
         FROM {db}.sys.stats st WHERE st.object_id = {oid} ORDER BY st.name",
        agg(
            "QUOTENAME(c.name)",
            "sc.stats_column_id",
            &format!(
                "FROM {db}.sys.stats_columns sc JOIN {db}.sys.columns c \
                 ON c.object_id = sc.object_id AND c.column_id = sc.column_id \
                 WHERE sc.object_id = st.object_id AND sc.stats_id = st.stats_id"
            )
        )
    ))?;
    let stats_props = rows(&format!(
        "EXEC {db}.sys.sp_executesql {}",
        quote_literal(&format!(
            "SELECT CAST(s.stats_id AS nvarchar(10)), CONVERT(nvarchar(30), sp.last_updated, 120), \
               CAST(sp.rows AS nvarchar(20)), CAST(sp.modification_counter AS nvarchar(20)) \
             FROM sys.stats s CROSS APPLY sys.dm_db_stats_properties(s.object_id, s.stats_id) sp \
             WHERE s.object_id = {oid}"
        ))
    ))
    .unwrap_or_default();
    props.statistics = statistics(&stats, &stats_props);

    props.usage = space(&rows(&format!(
        "SELECT CAST((SELECT SUM(rows) FROM {db}.sys.partitions \
                      WHERE object_id = {oid} AND index_id IN (0, 1)) AS nvarchar(20)), \
           CAST(SUM(au.total_pages) * 8 AS nvarchar(20)), \
           CAST(SUM(au.used_pages) * 8 AS nvarchar(20)), \
           CAST(SUM(CASE WHEN p.index_id IN (0, 1) THEN au.data_pages ELSE 0 END) * 8 AS nvarchar(20)), \
           CAST(SUM(CASE WHEN p.index_id > 1 THEN au.used_pages ELSE 0 END) * 8 AS nvarchar(20)), \
           CAST((SELECT COUNT(*) FROM {db}.sys.partitions \
                 WHERE object_id = {oid} AND index_id IN (0, 1)) AS nvarchar(10)) \
         FROM {db}.sys.partitions p \
         JOIN {db}.sys.allocation_units au ON au.container_id = p.partition_id \
         WHERE p.object_id = {oid}"
    ))?);

    props.ddl = render_table(&props);
    Ok(props)
}

fn column(r: &Row) -> MsColumn {
    let identity = s(r, 5).map(|seed| MsIdentity {
        seed,
        increment: st(r, 6),
        not_for_replication: flag(r, 7),
    });
    let computed = s(r, 8);
    MsColumn {
        name: st(r, 0),
        data_type: st(r, 1),
        not_null: !flag(r, 2),
        default: s(r, 3),
        default_name: s(r, 4),
        identity,
        persisted: computed.is_some() && flag(r, 9),
        computed,
        collation: s(r, 10),
        sparse: flag(r, 11),
        rowguid: flag(r, 12),
        masking: s(r, 13),
        generated_always: s(r, 14),
        hidden: flag(r, 15),
        comment: s(r, 16),
        primary_key: flag(r, 17),
    }
}

/// Primary keys and unique constraints, foreign keys, checks and defaults, in that order.
fn constraints(
    db: &str,
    oid: &str,
    rows: &mut impl FnMut(&str) -> Result<Vec<Row>>,
) -> Result<Vec<MsConstraint>> {
    let ep = |major: &str| {
        format!(
            "LEFT JOIN {db}.sys.extended_properties ep ON ep.class = 1 AND ep.major_id = {major} \
             AND ep.minor_id = 0 AND ep.name = N'MS_Description'"
        )
    };
    let keys = rows(&format!(
        "SELECT CAST(kc.name AS nvarchar(128)), CAST(kc.type AS nvarchar(2)), \
           CAST(i.type_desc AS nvarchar(60)), {}, CAST(ep.value AS nvarchar(4000)) \
         FROM {db}.sys.key_constraints kc \
         JOIN {db}.sys.indexes i ON i.object_id = kc.parent_object_id AND i.index_id = kc.unique_index_id \
         {} WHERE kc.parent_object_id = {oid} ORDER BY kc.type, kc.name",
        agg(
            "QUOTENAME(col.name) + CASE WHEN ic.is_descending_key = 1 THEN N' DESC' ELSE N' ASC' END",
            "ic.key_ordinal",
            &format!(
                "FROM {db}.sys.index_columns ic JOIN {db}.sys.columns col \
                 ON col.object_id = ic.object_id AND col.column_id = ic.column_id \
                 WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.key_ordinal > 0"
            )
        ),
        ep("kc.object_id")
    ))?;
    let fk_cols = |side: &str| {
        agg(
            "QUOTENAME(c.name)",
            "fkc.constraint_column_id",
            &format!(
                "FROM {db}.sys.foreign_key_columns fkc JOIN {db}.sys.columns c \
                 ON c.object_id = fkc.{side}_object_id AND c.column_id = fkc.{side}_column_id \
                 WHERE fkc.constraint_object_id = fk.object_id"
            ),
        )
    };
    let fks = rows(&format!(
        "SELECT CAST(fk.name AS nvarchar(128)), {}, \
           CAST(QUOTENAME(rs.name) + N'.' + QUOTENAME(rt.name) AS nvarchar(300)), {}, \
           CAST(fk.delete_referential_action_desc AS nvarchar(60)), \
           CAST(fk.update_referential_action_desc AS nvarchar(60)), \
           CAST(fk.is_not_trusted AS nvarchar(1)), CAST(fk.is_disabled AS nvarchar(1)), \
           CAST(ep.value AS nvarchar(4000)) \
         FROM {db}.sys.foreign_keys fk \
         JOIN {db}.sys.objects rt ON rt.object_id = fk.referenced_object_id \
         JOIN {db}.sys.schemas rs ON rs.schema_id = rt.schema_id \
         {} WHERE fk.parent_object_id = {oid} ORDER BY fk.name",
        fk_cols("parent"),
        fk_cols("referenced"),
        ep("fk.object_id")
    ))?;
    let checks = rows(&format!(
        "SELECT CAST(cc.name AS nvarchar(128)), CAST(cc.definition AS nvarchar(4000)), \
           CAST(cc.is_not_trusted AS nvarchar(1)), CAST(cc.is_disabled AS nvarchar(1)), \
           CAST(ep.value AS nvarchar(4000)) \
         FROM {db}.sys.check_constraints cc {} \
         WHERE cc.parent_object_id = {oid} ORDER BY cc.name",
        ep("cc.object_id")
    ))?;
    let defaults = rows(&format!(
        "SELECT CAST(dc.name AS nvarchar(128)), CAST(dc.definition AS nvarchar(4000)), \
           CAST(c.name AS nvarchar(128)), CAST(ep.value AS nvarchar(4000)) \
         FROM {db}.sys.default_constraints dc \
         JOIN {db}.sys.columns c ON c.object_id = dc.parent_object_id AND c.column_id = dc.parent_column_id \
         {} WHERE dc.parent_object_id = {oid} ORDER BY dc.name",
        ep("dc.object_id")
    ))?;
    Ok(shape_constraints(&keys, &fks, &checks, &defaults))
}

fn shape_constraints(
    keys: &[Row],
    fks: &[Row],
    checks: &[Row],
    defaults: &[Row],
) -> Vec<MsConstraint> {
    let mut out = Vec::new();
    for r in keys {
        let pk = st(r, 1).trim() == "PK";
        let kind = st(r, 2);
        let mut cols = list(r, 3);
        if kind.contains("HASH") {
            // a hash index has no sort order
            for c in &mut cols {
                for dir in [" ASC", " DESC"] {
                    if let Some(bare) = c.strip_suffix(dir) {
                        *c = bare.to_string();
                    }
                }
            }
        }
        out.push(MsConstraint {
            name: st(r, 0),
            kind: if pk {
                MsConstraintKind::PrimaryKey
            } else {
                MsConstraintKind::Unique
            },
            definition: format!(
                "{} {} ({})",
                if pk { "PRIMARY KEY" } else { "UNIQUE" },
                kind,
                cols.join(", ")
            ),
            trusted: true,
            enabled: true,
            comment: s(r, 4),
        });
    }
    for r in fks {
        let mut definition = format!(
            "FOREIGN KEY ({}) REFERENCES {} ({})",
            list(r, 1).join(", "),
            st(r, 2),
            list(r, 3).join(", ")
        );
        for (verb, i) in [("DELETE", 4), ("UPDATE", 5)] {
            let action = st(r, i);
            if !action.is_empty() && action != "NO_ACTION" {
                definition.push_str(&format!(" ON {verb} {}", action.replace('_', " ")));
            }
        }
        out.push(MsConstraint {
            name: st(r, 0),
            kind: MsConstraintKind::ForeignKey,
            definition,
            trusted: !flag(r, 6),
            enabled: !flag(r, 7),
            comment: s(r, 8),
        });
    }
    for r in checks {
        out.push(MsConstraint {
            name: st(r, 0),
            kind: MsConstraintKind::Check,
            definition: format!("CHECK {}", st(r, 1)),
            trusted: !flag(r, 2),
            enabled: !flag(r, 3),
            comment: s(r, 4),
        });
    }
    for r in defaults {
        out.push(MsConstraint {
            name: st(r, 0),
            kind: MsConstraintKind::Default,
            definition: format!("DEFAULT {} FOR {}", st(r, 1), quote_ident(&st(r, 2))),
            trusted: true,
            enabled: true,
            comment: s(r, 3),
        });
    }
    out
}

/// The index rows, with the usage counters joined by `index_id` and the `CREATE INDEX` scripted.
fn indexes(g: &MsTableGeneral, index_rows: &[Row], usage: &[Row]) -> Vec<MsIndex> {
    index_rows
        .iter()
        .map(|r| {
            let id = st(r, 14);
            let used = usage.iter().find(|u| st(u, 0) == id);
            let counter = |i: usize| used.and_then(|u| num(u, i));
            let mut idx = MsIndex {
                name: st(r, 0),
                index_type: st(r, 1),
                unique: flag(r, 2),
                primary: flag(r, 3),
                unique_constraint: flag(r, 4),
                key_columns: list(r, 5),
                included: list(r, 6),
                filter: s(r, 7),
                disabled: flag(r, 8),
                fill_factor: num(r, 9).and_then(|n| u8::try_from(n).ok()).unwrap_or(0),
                filegroup: s(r, 10),
                compression: s(r, 11),
                pages: num(r, 12),
                seeks: counter(1),
                scans: counter(2),
                lookups: counter(3),
                updates: counter(4),
                comment: s(r, 13),
                definition: String::new(),
                bucket_count: num(r, 15),
            };
            if !idx.constraint() {
                idx.definition = render_index(g, &idx);
            }
            idx
        })
        .collect()
}

/// One [`MsPermission`] per row, sorted by grantee, then column (the table's own first), then
/// [`permission_rank`]. A state the server does not store (`R`) is dropped.
fn permissions(rows: &[Row]) -> Vec<MsPermission> {
    let mut out: Vec<MsPermission> = rows
        .iter()
        .filter_map(|r| {
            Some(MsPermission {
                grantee: st(r, 0),
                grantor: st(r, 1),
                permission: st(r, 2),
                column: s(r, 3),
                state: MsGrantState::from_code(st(r, 4).trim())?,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (
            a.grantee.as_str(),
            a.column.as_deref(),
            permission_rank(&a.permission),
        )
            .cmp(&(
                b.grantee.as_str(),
                b.column.as_deref(),
                permission_rank(&b.permission),
            ))
    });
    out
}

/// The statistics objects, with the properties joined by `stats_id`.
fn statistics(stats: &[Row], props: &[Row]) -> Vec<MsStatistic> {
    stats
        .iter()
        .map(|r| {
            let id = st(r, 6);
            let p = props.iter().find(|p| st(p, 0) == id);
            MsStatistic {
                name: st(r, 0),
                columns: list(r, 1),
                auto_created: flag(r, 2),
                user_created: flag(r, 3),
                no_recompute: flag(r, 4),
                filter: s(r, 5),
                last_updated: p.and_then(|p| s(p, 1)),
                rows: p.and_then(|p| num(p, 2)),
                modifications: p.and_then(|p| num(p, 3)),
            }
        })
        .collect()
}

/// The space rows of the Statistics tab. A value the server did not report is left out.
fn space(rows: &[Row]) -> Vec<MsStat> {
    const LABELS: [(&str, &str); 6] = [
        ("Rows", ""),
        ("Reserved", " KB"),
        ("Used", " KB"),
        ("Data", " KB"),
        ("Indexes", " KB"),
        ("Partitions", ""),
    ];
    let Some(r) = rows.first() else {
        return Vec::new();
    };
    LABELS
        .iter()
        .enumerate()
        .filter_map(|(i, (label, unit))| {
            s(r, i).map(|v| MsStat {
                label: (*label).to_string(),
                value: format!("{v}{unit}"),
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
    fn a_missing_table_is_not_found() {
        let r = read("db", "s", "t", |_| Ok(Vec::new()));
        assert!(matches!(r, Err(DbError::NotFound(_))));
    }

    #[test]
    fn a_bad_object_id_is_refused() {
        let mut g: Vec<Option<&str>> = vec![None; 22];
        g[21] = Some("1 OR 1=1");
        let r = read("db", "s", "t", |_| Ok(vec![row(&g)]));
        assert!(matches!(r, Err(DbError::Query(_))));
    }

    #[test]
    fn every_catalog_view_is_three_part() {
        let mut seen = Vec::new();
        let _ = read("My]Db", "dbo", "t", |sql| {
            seen.push(sql.to_string());
            Ok(Vec::new())
        });
        assert!(seen[0].contains("FROM [My]]Db].sys.tables t"));
        assert!(!seen[0].contains(" sys.tables"));
        assert!(seen[0].contains("WHERE s.name = N'dbo' AND t.name = N't'"));
    }

    #[test]
    fn reads_and_renders() {
        let mut queries = Vec::new();
        let r = read("Shop", "dbo", "orders", |sql| {
            queries.push(sql.to_string());
            Ok(if sql.contains("sys.tables t") {
                let mut g: Vec<Option<&str>> = vec![None; 22];
                g[0] = Some("dbo");
                g[1] = Some("orders");
                g[3] = Some("dbo");
                g[4] = Some("PRIMARY");
                g[8] = Some("NONE");
                g[9] = Some("Orders");
                g[10] = Some("2");
                g[11] = Some("[dbo].[ordersHistory]");
                g[12] = Some("ValidFrom");
                g[13] = Some("ValidTo");
                g[14] = Some("0");
                g[16] = Some("TABLE");
                g[21] = Some("245575913");
                vec![row(&g)]
            } else if sql.contains("FROM [Shop].sys.columns c") {
                vec![
                    row(&[
                        Some("id"),
                        Some("int"),
                        Some("0"),
                        None,
                        None,
                        Some("1"),
                        Some("1"),
                        Some("0"),
                        None,
                        None,
                        None,
                        Some("0"),
                        Some("0"),
                        None,
                        None,
                        Some("0"),
                        None,
                        Some("1"),
                    ]),
                    row(&[
                        Some("total"),
                        Some("decimal(10,2)"),
                        Some("1"),
                        Some("((0))"),
                        Some("DF_t"),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some("0"),
                        Some("0"),
                        None,
                        None,
                        Some("0"),
                        Some("sum"),
                        Some("0"),
                    ]),
                ]
            } else if sql.contains("sys.key_constraints") {
                vec![row(&[
                    Some("PK_orders"),
                    Some("PK"),
                    Some("CLUSTERED"),
                    Some("[id] ASC"),
                    None,
                ])]
            } else if sql.contains("FROM [Shop].sys.indexes i") {
                vec![
                    row(&[
                        Some("PK_orders"),
                        Some("CLUSTERED"),
                        Some("1"),
                        Some("1"),
                        Some("0"),
                        Some("[id] ASC"),
                        None,
                        None,
                        Some("0"),
                        Some("0"),
                        Some("PRIMARY"),
                        Some("NONE"),
                        Some("8"),
                        None,
                        Some("1"),
                    ]),
                    row(&[
                        Some("IX_total"),
                        Some("NONCLUSTERED"),
                        Some("0"),
                        Some("0"),
                        Some("0"),
                        Some("[total] DESC"),
                        None,
                        None,
                        Some("0"),
                        Some("0"),
                        Some("PRIMARY"),
                        Some("NONE"),
                        Some("2"),
                        None,
                        Some("2"),
                    ]),
                ]
            } else if sql.contains("dm_db_index_usage_stats") {
                return Err(DbError::Query(
                    "VIEW SERVER STATE permission was denied".into(),
                ));
            } else if sql.contains("database_permissions") {
                vec![row(&[
                    Some("app"),
                    Some("dbo"),
                    Some("SELECT"),
                    None,
                    Some("G"),
                ])]
            } else {
                Vec::new()
            })
        })
        .expect("reads");
        assert_eq!(r.general.name, "orders");
        assert_eq!(r.general.temporal_type, 2);
        assert_eq!(
            r.general.period,
            Some(("ValidFrom".into(), "ValidTo".into()))
        );
        assert_eq!(r.general.owner, None);
        assert_eq!(r.columns.len(), 2);
        assert!(r.columns[0].not_null && r.columns[0].primary_key);
        assert_eq!(r.columns[0].identity.as_ref().unwrap().seed, "1");
        assert!(!r.columns[1].not_null);
        assert_eq!(r.columns[1].default_name.as_deref(), Some("DF_t"));
        assert_eq!(
            r.indexes[1].definition,
            "CREATE NONCLUSTERED INDEX [IX_total] ON [dbo].[orders] ([total] DESC) ON [PRIMARY]"
        );
        assert!(r.indexes[0].definition.is_empty());
        assert_eq!(r.indexes[1].seeks, None);
        assert_eq!(r.permissions.len(), 1);
        assert!(r.ddl.contains("    [id] int IDENTITY(1, 1) NOT NULL,\n"));
        assert!(
            r.ddl
                .contains("CONSTRAINT [PK_orders] PRIMARY KEY CLUSTERED ([id] ASC)")
        );
        assert!(
            r.ddl
                .contains("SYSTEM_VERSIONING = ON (HISTORY_TABLE = [dbo].[ordersHistory])")
        );
        assert!(
            r.ddl
                .contains("GRANT SELECT ON OBJECT::[dbo].[orders] TO [app];")
        );
        assert!(queries.iter().all(|q| !q.contains("USE ")));
        assert!(
            queries
                .iter()
                .any(|q| q.contains("WHERE c.object_id = 245575913"))
        );
        // a hypothetical index (left by the tuning advisor) is no index
        assert!(
            queries
                .iter()
                .any(|q| q.contains("FROM [Shop].sys.indexes i")
                    && q.contains("i.is_hypothetical = 0")
                    && q.contains("[Shop].sys.hash_indexes hi"))
        );
    }

    #[test]
    fn constraints_are_shaped() {
        let keys = vec![row(&[
            Some("UQ_a"),
            Some("UQ"),
            Some("NONCLUSTERED"),
            Some("[a] ASC\u{1f}[b] DESC"),
            Some("c"),
        ])];
        let fks = vec![row(&[
            Some("FK_c"),
            Some("[c]"),
            Some("[dbo].[cust]"),
            Some("[id]"),
            Some("CASCADE"),
            Some("SET_NULL"),
            Some("1"),
            Some("0"),
            None,
        ])];
        let checks = vec![row(&[
            Some("CK_q"),
            Some("([q]>(0))"),
            Some("0"),
            Some("1"),
            None,
        ])];
        let defaults = vec![row(&[Some("DF_q"), Some("((0))"), Some("q"), None])];
        let c = shape_constraints(&keys, &fks, &checks, &defaults);
        assert_eq!(c.len(), 4);
        assert_eq!(c[0].kind, MsConstraintKind::Unique);
        assert_eq!(c[0].definition, "UNIQUE NONCLUSTERED ([a] ASC, [b] DESC)");
        assert_eq!(c[0].comment.as_deref(), Some("c"));
        assert_eq!(
            c[1].definition,
            "FOREIGN KEY ([c]) REFERENCES [dbo].[cust] ([id]) ON DELETE CASCADE ON UPDATE SET NULL"
        );
        assert!(!c[1].trusted && c[1].enabled);
        assert_eq!(c[2].definition, "CHECK ([q]>(0))");
        assert!(c[2].trusted && !c[2].enabled);
        assert_eq!(c[3].definition, "DEFAULT ((0)) FOR [q]");
        // a hash key has no sort order
        let hash = vec![row(&[
            Some("PK_m"),
            Some("PK"),
            Some("NONCLUSTERED HASH"),
            Some("[id] ASC\u{1f}[b] ASC"),
            None,
        ])];
        let c = shape_constraints(&hash, &[], &[], &[]);
        assert_eq!(c[0].definition, "PRIMARY KEY NONCLUSTERED HASH ([id], [b])");
    }

    #[test]
    fn a_hash_index_reads_its_bucket_count() {
        let g = MsTableGeneral {
            schema: "dbo".into(),
            name: "m".into(),
            memory_optimized: true,
            ..Default::default()
        };
        let mut cells: Vec<Option<&str>> = vec![Some("ix"), Some("NONCLUSTERED HASH")];
        cells.extend([
            Some("0"),
            Some("0"),
            Some("0"),
            Some("[c]"),
            None,
            None,
            Some("0"),
        ]);
        cells.extend([Some("0"), None, None, None, None, Some("2"), Some("64")]);
        let out = indexes(&g, &[row(&cells)], &[]);
        assert_eq!(out[0].bucket_count, Some(64));
        assert_eq!(
            out[0].definition,
            "ALTER TABLE [dbo].[m] ADD INDEX [ix] NONCLUSTERED HASH ([c]) WITH (BUCKET_COUNT = 64)"
        );
    }

    #[test]
    fn indexes_join_their_usage() {
        let g = MsTableGeneral {
            schema: "dbo".into(),
            name: "t".into(),
            ..Default::default()
        };
        let idx = vec![row(&[
            Some("IX"),
            Some("NONCLUSTERED"),
            Some("1"),
            Some("0"),
            Some("0"),
            Some("[a] ASC"),
            Some("[b]\u{1f}[c]"),
            Some("([a]>(0))"),
            Some("1"),
            Some("80"),
            None,
            Some("PAGE"),
            Some("12"),
            Some("why"),
            Some("3"),
        ])];
        let usage = vec![
            row(&[Some("2"), Some("100"), Some("0"), Some("0"), Some("0")]),
            row(&[Some("3"), Some("5"), Some("6"), Some("7"), Some("8")]),
        ];
        let out = indexes(&g, &idx, &usage);
        let i = &out[0];
        assert_eq!(
            (i.seeks, i.scans, i.lookups, i.updates),
            (Some(5), Some(6), Some(7), Some(8))
        );
        assert_eq!(i.included, ["[b]", "[c]"]);
        assert!(i.disabled && i.unique);
        assert_eq!(i.pages, Some(12));
        assert_eq!(
            i.definition,
            "CREATE UNIQUE NONCLUSTERED INDEX [IX] ON [dbo].[t] ([a] ASC) INCLUDE ([b], [c]) WHERE ([a]>(0)) WITH (FILLFACTOR = 80, DATA_COMPRESSION = PAGE)"
        );
    }

    #[test]
    fn permissions_sort_and_keep_three_states() {
        let rows = vec![
            row(&[
                Some("bob"),
                Some("dbo"),
                Some("UPDATE"),
                Some("a"),
                Some("D"),
            ]),
            row(&[Some("bob"), Some("dbo"), Some("CONTROL"), None, Some("W")]),
            row(&[Some("bob"), Some("dbo"), Some("SELECT"), None, Some("G")]),
            row(&[Some("ann"), Some("dbo"), Some("SELECT"), None, Some("R")]),
        ];
        let p = permissions(&rows);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].permission, "SELECT");
        assert_eq!(p[1].state, MsGrantState::GrantWithGrant);
        assert_eq!(p[2].column.as_deref(), Some("a"));
        assert_eq!(p[2].state, MsGrantState::Deny);
    }

    #[test]
    fn statistics_join_their_properties() {
        let stats = vec![
            row(&[
                Some("PK_t"),
                Some("[id]"),
                Some("0"),
                Some("0"),
                Some("0"),
                None,
                Some("1"),
            ]),
            row(&[
                Some("_WA_Sys_a"),
                Some("[a]"),
                Some("1"),
                Some("0"),
                Some("1"),
                None,
                Some("2"),
            ]),
        ];
        let props = vec![row(&[
            Some("2"),
            Some("2026-01-02 03:04:05"),
            Some("100"),
            Some("7"),
        ])];
        let s = statistics(&stats, &props);
        assert_eq!(s[0].last_updated, None);
        assert!(s[1].auto_created && s[1].no_recompute);
        assert_eq!(s[1].rows, Some(100));
        assert_eq!(s[1].modifications, Some(7));
    }

    #[test]
    fn space_skips_missing_values() {
        let u = space(&[row(&[Some("10"), Some("72"), None, None, None, Some("1")])]);
        assert_eq!(u.len(), 3);
        assert_eq!(u[1].value, "72 KB");
        assert_eq!(u[2].label, "Partitions");
        assert!(space(&[]).is_empty());
    }
}
