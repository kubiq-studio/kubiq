//! Reverse-engineered DDL, rendered from [`super::TableProps`].
//!
//! The layout follows pgAdmin's SQL tab: header comment, the `CREATE` of the relkind, owner, row security,
//! comments, the indexes no constraint owns, then the grants.

use super::acl::table_privileges;
use super::{PgColumn, PgPrivilege, TableProps, qualified, quote_ident, quote_literal};

/// `text` made safe for a `--` comment line. A control character, a line break among them,
/// becomes a visible escape (`\n`, `\u{1b}`), so a name cannot end the comment and put SQL after
/// it.
pub fn comment_safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// The `CREATE` script of a relation, with its comments, indexes and grants. It follows the
/// relkind: a table, a view (`CREATE OR REPLACE VIEW … AS`), a materialized view (`CREATE
/// MATERIALIZED VIEW … AS … WITH NO DATA`) or a foreign table (`CREATE FOREIGN TABLE … SERVER`).
/// The names in the `--` header lines pass [`comment_safe`].
pub fn render_table(props: &TableProps) -> String {
    let g = &props.general;
    let full = qualified(&g.schema, &g.name);
    let (kind, title) = match g.relkind {
        'v' => ("VIEW", "View"),
        'm' => ("MATERIALIZED VIEW", "Materialized View"),
        'f' => ("FOREIGN TABLE", "Foreign Table"),
        _ => ("TABLE", "Table"),
    };
    let mut out = format!(
        "-- {title}: {}\n\n-- DROP {kind} IF EXISTS {};\n\n",
        comment_safe(&format!("{}.{}", g.schema, g.name)),
        comment_safe(&full)
    );

    // The sequences a `serial` column owns, made before the table that calls them.
    // A plain `CREATE SEQUENCE` fails when the name is taken, so a sequence of the same name is
    // never silently owned by the new table.
    let owned: Vec<(&PgColumn, &str)> = if matches!(g.relkind, 'v' | 'm') {
        Vec::new()
    } else {
        props
            .columns
            .iter()
            .filter(|c| {
                c.default
                    .as_deref()
                    .is_some_and(|d| d.starts_with("nextval("))
            })
            .filter_map(|c| Some((c, c.owned_sequence.as_ref()?)))
            .map(|(c, seq)| {
                out.push_str(&format!(
                    "CREATE SEQUENCE {}\n    AS {}\n    INCREMENT BY {}\n    MINVALUE {}\n    \
                     MAXVALUE {}\n    START WITH {}\n    CACHE {}\n    {}CYCLE;\n\n",
                    seq.name,
                    seq.data_type,
                    seq.increment,
                    seq.min,
                    seq.max,
                    seq.start,
                    seq.cache,
                    if seq.cycle { "" } else { "NO " }
                ));
                (c, seq.name.as_str())
            })
            .collect()
    };

    // CREATE
    let unlogged = if g.persistence == 'u' {
        "UNLOGGED "
    } else {
        ""
    };
    let definition = g
        .view_definition
        .as_deref()
        .unwrap_or("")
        .trim()
        .trim_end_matches(';');
    let mut clauses: Vec<String> = Vec::new();
    if g.relkind == 'v' {
        out.push_str(&format!("CREATE OR REPLACE VIEW {full}"));
        if !g.options.is_empty() {
            clauses.push(format!("WITH ({})", g.options.join(", ")));
        }
        clauses.push(format!("AS\n{definition}"));
    } else if g.relkind == 'm' {
        out.push_str(&format!("CREATE MATERIALIZED VIEW IF NOT EXISTS {full}"));
        if !g.options.is_empty() {
            clauses.push(format!("WITH ({})", g.options.join(", ")));
        }
        if let Some(ts) = &g.tablespace {
            clauses.push(format!("TABLESPACE {}", quote_ident(ts)));
        }
        clauses.push(format!("AS\n{definition}"));
        clauses.push("WITH NO DATA".to_string());
    } else if let (Some(bound), Some(parent)) = (&g.partition_bound, g.inherits.first()) {
        out.push_str(&format!(
            "CREATE {unlogged}{kind} IF NOT EXISTS {full}\n    PARTITION OF {parent}"
        ));
        clauses.push(format!("    {bound}"));
    } else {
        out.push_str(&format!(
            "CREATE {unlogged}{kind} IF NOT EXISTS {full}\n(\n"
        ));
        let mut items: Vec<String> = props.columns.iter().map(column_line).collect();
        items.extend(
            props
                .constraints
                .iter()
                .filter(|c| c.kind != 'n')
                .map(|c| format!("    CONSTRAINT {} {}", quote_ident(&c.name), c.definition)),
        );
        out.push_str(&items.join(",\n"));
        out.push_str(if items.is_empty() { ")" } else { "\n)" });
        if !g.inherits.is_empty() {
            clauses.push(format!("INHERITS ({})", g.inherits.join(", ")));
        }
    }
    if !matches!(g.relkind, 'v' | 'm') {
        if let Some(key) = &g.partition_key {
            clauses.push(format!("PARTITION BY {key}"));
        }
        if g.relkind == 'f' {
            clauses.push(format!(
                "SERVER {}",
                quote_ident(g.foreign_server.as_deref().unwrap_or(""))
            ));
            if !g.foreign_options.is_empty() {
                clauses.push(options_clause(&g.foreign_options));
            }
        }
        if !g.options.is_empty() {
            clauses.push(format!("WITH ({})", g.options.join(", ")));
        }
        if let Some(ts) = &g.tablespace {
            clauses.push(format!("TABLESPACE {}", quote_ident(ts)));
        }
    }
    for c in &clauses {
        out.push('\n');
        out.push_str(c);
    }
    out.push_str(";\n");
    for (col, seq) in &owned {
        out.push_str(&format!(
            "\nALTER SEQUENCE {seq} OWNED BY {full}.{};\n",
            quote_ident(&col.name)
        ));
    }

    // Owner and row security
    out.push_str(&format!(
        "\nALTER {kind} IF EXISTS {full}\n    OWNER TO {};\n",
        quote_ident(&g.owner)
    ));
    if g.row_security {
        out.push_str(&format!(
            "\nALTER TABLE IF EXISTS {full} ENABLE ROW LEVEL SECURITY;\n"
        ));
    }
    if g.force_row_security {
        out.push_str(&format!(
            "\nALTER TABLE IF EXISTS {full} FORCE ROW LEVEL SECURITY;\n"
        ));
    }

    // Comments
    let mut comments = String::new();
    if let Some(c) = &g.comment {
        comments.push_str(&format!(
            "COMMENT ON {kind} {full} IS {};\n",
            quote_literal(c)
        ));
    }
    for col in &props.columns {
        if let Some(c) = &col.comment {
            comments.push_str(&format!(
                "COMMENT ON COLUMN {full}.{} IS {};\n",
                quote_ident(&col.name),
                quote_literal(c)
            ));
        }
    }
    for con in &props.constraints {
        if let Some(c) = &con.comment {
            comments.push_str(&format!(
                "COMMENT ON CONSTRAINT {} ON {full} IS {};\n",
                quote_ident(&con.name),
                quote_literal(c)
            ));
        }
    }
    if !comments.is_empty() {
        out.push('\n');
        out.push_str(&comments);
    }

    // Indexes no constraint owns. `IF NOT EXISTS` only on a partition's index made from its
    // parent's: creating the partition makes it again. Elsewhere it could skip an unrelated
    // index of the same name without a word.
    for idx in props.indexes.iter().filter(|i| !i.constraint) {
        let line = if idx.inherited {
            index_if_not_exists(&idx.definition)
        } else {
            idx.definition.trim_end_matches(';').to_string()
        };
        out.push_str(&format!("\n{line};\n"));
    }

    // Grants
    let grants: Vec<String> = props
        .privileges
        .iter()
        .flat_map(|p| {
            grant_lines(
                &format!("TABLE {full}"),
                table_privileges(g.maintain),
                &g.owner,
                p,
            )
        })
        .collect();
    if !grants.is_empty() {
        out.push('\n');
        for line in grants {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// `pg_get_indexdef`'s `CREATE [UNIQUE] INDEX name …` as `CREATE [UNIQUE] INDEX IF NOT EXISTS
/// name …`. Another text stays as it is.
fn index_if_not_exists(definition: &str) -> String {
    let definition = definition.trim_end_matches(';');
    for head in ["CREATE UNIQUE INDEX ", "CREATE INDEX "] {
        if let Some(rest) = definition.strip_prefix(head) {
            return format!("{head}IF NOT EXISTS {rest}");
        }
    }
    definition.to_string()
}

/// One column definition, indented for the `CREATE TABLE` body.
fn column_line(c: &PgColumn) -> String {
    let mut line = format!("    {} {}", quote_ident(&c.name), c.data_type);
    if !c.fdw_options.is_empty() {
        line.push(' ');
        line.push_str(&options_clause(&c.fdw_options));
    }
    if let Some(coll) = &c.collation {
        line.push_str(&format!(" COLLATE {coll}"));
    }
    match (c.identity, &c.default) {
        (Some('a'), _) => line.push_str(" GENERATED ALWAYS AS IDENTITY"),
        (Some(_), _) => line.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
        (None, Some(expr)) if c.generated => {
            let kind = if c.generated_virtual {
                "VIRTUAL"
            } else {
                "STORED"
            };
            line.push_str(&format!(" GENERATED ALWAYS AS ({expr}) {kind}"));
        }
        (None, Some(expr)) => line.push_str(&format!(" DEFAULT {expr}")),
        (None, None) => {}
    }
    if c.not_null {
        line.push_str(" NOT NULL");
    }
    line
}

/// `OPTIONS (key 'value', …)` of a foreign table or its column, from `key=value` items.
fn options_clause(options: &[String]) -> String {
    let items: Vec<String> = options
        .iter()
        .map(|o| {
            let (k, v) = o.split_once('=').unwrap_or((o, ""));
            format!("{} {}", quote_ident(k), quote_literal(v))
        })
        .collect();
    format!("OPTIONS ({})", items.join(", "))
}

/// The `GRANT` statements of one grantee on `on` (`TABLE s.t`, `SCHEMA s`): one plain, one
/// `WITH GRANT OPTION`. The owner's own full set (`all`) is the default and is skipped.
pub(super) fn grant_lines(on: &str, all: &[&str], owner: &str, p: &PgPrivilege) -> Vec<String> {
    if p.grantee == owner
        && p.grantable.is_empty()
        && all.iter().all(|k| p.privileges.iter().any(|x| x == k))
    {
        return Vec::new();
    }
    let to = if p.grantee == "PUBLIC" {
        "PUBLIC".to_string()
    } else {
        quote_ident(&p.grantee)
    };
    let plain: Vec<&str> = p
        .privileges
        .iter()
        .filter(|k| !p.grantable.contains(k))
        .map(String::as_str)
        .collect();
    let option: Vec<&str> = p.grantable.iter().map(String::as_str).collect();
    let mut lines = Vec::new();
    if !plain.is_empty() {
        lines.push(format!("GRANT {} ON {on} TO {to};", plain.join(", ")));
    }
    if !option.is_empty() {
        lines.push(format!(
            "GRANT {} ON {on} TO {to} WITH GRANT OPTION;",
            option.join(", ")
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::super::acl::TABLE_PRIVILEGES;
    use super::super::{PgConstraint, PgIndex, PgOwnedSequence, TableGeneral};
    use super::*;

    fn col(name: &str, ty: &str) -> PgColumn {
        PgColumn {
            name: name.into(),
            data_type: ty.into(),
            ..PgColumn::default()
        }
    }

    fn sample() -> TableProps {
        let mut id = col("id", "integer");
        id.not_null = true;
        id.identity = Some('d');
        let mut name = col("Name", "text");
        name.collation = Some("pg_catalog.\"C\"".into());
        name.comment = Some("who's".into());
        let mut total = col("total", "numeric(10,2)");
        total.default = Some("0".into());
        let mut dbl = col("dbl", "numeric");
        dbl.default = Some("(total * (2)::numeric)".into());
        dbl.generated = true;
        TableProps {
            general: TableGeneral {
                schema: "public".into(),
                name: "orders".into(),
                owner: "postgres".into(),
                tablespace: Some("fast".into()),
                comment: Some("Orders".into()),
                relkind: 'r',
                persistence: 'u',
                row_security: true,
                options: vec!["fillfactor=70".into()],
                ..TableGeneral::default()
            },
            columns: vec![id, name, total, dbl],
            constraints: vec![
                PgConstraint {
                    name: "orders_pkey".into(),
                    kind: 'p',
                    definition: "PRIMARY KEY (id)".into(),
                    validated: true,
                    comment: None,
                },
                PgConstraint {
                    name: "orders_name_nn".into(),
                    kind: 'n',
                    definition: "NOT NULL \"Name\"".into(),
                    validated: true,
                    comment: None,
                },
            ],
            indexes: vec![
                PgIndex {
                    name: "orders_pkey".into(),
                    definition: "CREATE UNIQUE INDEX orders_pkey ON public.orders USING btree (id)"
                        .into(),
                    constraint: true,
                    ..PgIndex::default()
                },
                PgIndex {
                    name: "orders_total_idx".into(),
                    definition:
                        "CREATE INDEX orders_total_idx ON public.orders USING btree (total)".into(),
                    ..PgIndex::default()
                },
            ],
            privileges: vec![
                PgPrivilege {
                    grantee: "postgres".into(),
                    grantor: "postgres".into(),
                    privileges: TABLE_PRIVILEGES.iter().map(|s| s.to_string()).collect(),
                    grantable: vec![],
                },
                PgPrivilege {
                    grantee: "Reader".into(),
                    grantor: "postgres".into(),
                    privileges: vec!["SELECT".into(), "INSERT".into()],
                    grantable: vec!["SELECT".into()],
                },
                PgPrivilege {
                    grantee: "PUBLIC".into(),
                    grantor: "postgres".into(),
                    privileges: vec!["SELECT".into()],
                    grantable: vec![],
                },
            ],
            ..TableProps::default()
        }
    }

    #[test]
    fn a_serial_column_creates_and_owns_its_sequence() {
        let mut props = sample();
        let mut id = col("Id", "integer");
        id.default = Some("nextval('\"My Seq\"'::regclass)".into());
        id.owned_sequence = Some(PgOwnedSequence {
            name: "public.\"My Seq\"".into(),
            data_type: "bigint".into(),
            start: 100,
            increment: -2,
            min: 1,
            max: 1000,
            cache: 4,
            cycle: true,
        });
        // a default that calls nextval on a sequence the column does not own
        let mut other = col("n", "integer");
        other.default = Some("nextval('shared'::regclass)".into());
        props.columns = vec![id, other];
        let ddl = render_table(&props);
        let create = ddl
            .find(
                "CREATE SEQUENCE public.\"My Seq\"\n    AS bigint\n    INCREMENT BY -2\n    \
                 MINVALUE 1\n    MAXVALUE 1000\n    START WITH 100\n    CACHE 4\n    CYCLE;",
            )
            .unwrap();
        let table = ddl.find("CREATE UNLOGGED TABLE").unwrap();
        let owned = ddl
            .find("ALTER SEQUENCE public.\"My Seq\" OWNED BY public.orders.\"Id\";")
            .unwrap();
        assert!(create < table && table < owned, "{ddl}");
        assert_eq!(ddl.matches("SEQUENCE").count(), 2, "{ddl}");
    }

    #[test]
    fn renders_a_full_script() {
        let ddl = render_table(&sample());
        let expected = "\
-- Table: public.orders

-- DROP TABLE IF EXISTS public.orders;

CREATE UNLOGGED TABLE IF NOT EXISTS public.orders
(
    id integer GENERATED BY DEFAULT AS IDENTITY NOT NULL,
    \"Name\" text COLLATE pg_catalog.\"C\",
    total numeric(10,2) DEFAULT 0,
    dbl numeric GENERATED ALWAYS AS ((total * (2)::numeric)) STORED,
    CONSTRAINT orders_pkey PRIMARY KEY (id)
)
WITH (fillfactor=70)
TABLESPACE fast;

ALTER TABLE IF EXISTS public.orders
    OWNER TO postgres;

ALTER TABLE IF EXISTS public.orders ENABLE ROW LEVEL SECURITY;

COMMENT ON TABLE public.orders IS 'Orders';
COMMENT ON COLUMN public.orders.\"Name\" IS 'who''s';

CREATE INDEX orders_total_idx ON public.orders USING btree (total);

GRANT INSERT ON TABLE public.orders TO \"Reader\";
GRANT SELECT ON TABLE public.orders TO \"Reader\" WITH GRANT OPTION;
GRANT SELECT ON TABLE public.orders TO PUBLIC;
";
        assert_eq!(ddl, expected);
    }

    #[test]
    fn inheritance_and_partitioning() {
        let mut p = TableProps::default();
        p.general.schema = "s".into();
        p.general.name = "t".into();
        p.general.owner = "o".into();
        p.general.inherits = vec!["s.parent".into()];
        p.general.partition_key = Some("RANGE (d)".into());
        p.columns = vec![col("d", "date")];
        let ddl = render_table(&p);
        assert!(ddl.contains(")\nINHERITS (s.parent)\nPARTITION BY RANGE (d);\n"));

        p.general.partition_bound = Some("FOR VALUES FROM (1) TO (2)".into());
        let ddl = render_table(&p);
        assert!(ddl.contains(
            "CREATE TABLE IF NOT EXISTS s.t\n    PARTITION OF s.parent\n    FOR VALUES FROM (1) TO (2)\nPARTITION BY RANGE (d);\n"
        ));

        // the partition's index made from the parent's is made again: IF NOT EXISTS
        p.indexes = vec![PgIndex {
            definition: "CREATE INDEX t_d_idx ON s.t USING btree (d)".into(),
            inherited: true,
            ..PgIndex::default()
        }];
        let ddl = render_table(&p);
        assert!(ddl.contains("\nCREATE INDEX IF NOT EXISTS t_d_idx ON s.t USING btree (d);\n"));
    }

    #[test]
    fn a_virtual_generated_column() {
        let mut v = col("v", "integer");
        v.default = Some("(a + 1)".into());
        v.generated = true;
        v.generated_virtual = true;
        assert_eq!(
            column_line(&v),
            "    v integer GENERATED ALWAYS AS ((a + 1)) VIRTUAL"
        );
    }

    fn relation(relkind: char) -> TableProps {
        let mut p = TableProps::default();
        p.general.schema = "s".into();
        p.general.name = "v".into();
        p.general.owner = "o".into();
        p.general.relkind = relkind;
        p.general.comment = Some("c".into());
        p.general.view_definition = Some(" SELECT 1 AS one;".into());
        p.columns = vec![col("one", "integer")];
        p
    }

    #[test]
    fn a_view_renders_its_definition() {
        let ddl = render_table(&relation('v'));
        assert!(ddl.starts_with("-- View: s.v\n\n-- DROP VIEW IF EXISTS s.v;\n\n"));
        assert!(ddl.contains("CREATE OR REPLACE VIEW s.v\nAS\nSELECT 1 AS one;\n"));
        assert!(ddl.contains("ALTER VIEW IF EXISTS s.v\n    OWNER TO o;"));
        assert!(ddl.contains("COMMENT ON VIEW s.v IS 'c';"));
        assert!(!ddl.contains("CREATE TABLE"));
    }

    #[test]
    fn a_name_cannot_end_the_header_comment() {
        let mut p = relation('v');
        p.general.schema = "s\nDROP TABLE t; --".into();
        let ddl = render_table(&p);
        assert!(ddl.starts_with(
            "-- View: s\\nDROP TABLE t; --.v\n\n-- DROP VIEW IF EXISTS \"s\\nDROP TABLE t; --\".v;\n\n"
        ));
    }

    #[test]
    fn a_materialized_view_renders_with_no_data() {
        let mut p = relation('m');
        p.general.tablespace = Some("fast".into());
        let ddl = render_table(&p);
        assert!(ddl.contains(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS s.v\nTABLESPACE fast\nAS\nSELECT 1 AS one\nWITH NO DATA;\n"
        ));
        assert!(ddl.contains("ALTER MATERIALIZED VIEW IF EXISTS s.v\n    OWNER TO o;"));
        assert!(ddl.contains("COMMENT ON MATERIALIZED VIEW s.v IS 'c';"));
    }

    #[test]
    fn a_foreign_table_names_its_server_and_options() {
        let mut p = relation('f');
        p.general.view_definition = None;
        p.general.foreign_server = Some("remote".into());
        p.general.foreign_options = vec!["schema_name=public".into(), "table_name=it's".into()];
        p.columns[0].fdw_options = vec!["column_name=One".into()];
        let ddl = render_table(&p);
        assert!(ddl.contains(
            "CREATE FOREIGN TABLE IF NOT EXISTS s.v\n(\n    one integer OPTIONS (column_name 'One')\n)\nSERVER remote\nOPTIONS (schema_name 'public', table_name 'it''s');\n"
        ));
        assert!(ddl.contains("ALTER FOREIGN TABLE IF EXISTS s.v\n    OWNER TO o;"));
        assert!(ddl.contains("COMMENT ON FOREIGN TABLE s.v IS 'c';"));
    }

    #[test]
    fn empty_table_closes_the_paren() {
        let mut p = TableProps::default();
        p.general.schema = "s".into();
        p.general.name = "t".into();
        p.general.owner = "o".into();
        let ddl = render_table(&p);
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS s.t\n(\n);\n"));
    }
}
