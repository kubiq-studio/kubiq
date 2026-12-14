//! The table scripter (proposal §3.10): SQL Server has no DDL generator for a table, so the script
//! is rendered here from [`super::TableProps`].
//!
//! The layout follows SMO's `Scripter` with the SSMS defaults: `CREATE TABLE` with the columns,
//! defaults and key constraints, then the check and foreign-key constraints as `ALTER TABLE … WITH
//! CHECK | NOCHECK ADD` (so an untrusted constraint stays untrusted), the owner, the lock
//! escalation, the indexes no constraint owns, the descriptions as extended properties, and the
//! permissions. Names are two-part: the script runs in the table's database, and no `USE` is
//! written.

use super::{
    MsColumn, MsConstraint, MsConstraintKind, MsGrantState, MsIndex, MsPermission, MsTableGeneral,
    TableProps, qualified, quote_ident, quote_literal,
};

/// The script of a table: `CREATE TABLE`, constraints, owner, indexes, descriptions and
/// permissions. Each statement ends with `;`.
pub fn render_table(props: &TableProps) -> String {
    let g = &props.general;
    let full = qualified(None, &g.schema, &g.name);
    let mut out = String::new();
    if g.database.is_empty() {
        out.push_str(&format!("-- Table: {full}\n\n"));
    } else {
        out.push_str(&format!(
            "-- Table: {full} in {}\n\n",
            quote_ident(&g.database)
        ));
    }
    out.push_str(&format!("-- DROP TABLE IF EXISTS {full};\n\n"));

    // CREATE TABLE
    let mut items: Vec<String> = props
        .columns
        .iter()
        .map(|c| format!("    {}", column_line(c)))
        .collect();
    items.extend(
        props
            .constraints
            .iter()
            .filter(|c| {
                matches!(
                    c.kind,
                    MsConstraintKind::PrimaryKey | MsConstraintKind::Unique
                )
            })
            .map(|c| format!("    CONSTRAINT {} {}", quote_ident(&c.name), c.definition)),
    );
    if let Some((start, end)) = &g.period {
        items.push(format!(
            "    PERIOD FOR SYSTEM_TIME ({}, {})",
            quote_ident(start),
            quote_ident(end)
        ));
    }
    out.push_str(&format!("CREATE TABLE {full}\n(\n"));
    out.push_str(&items.join(",\n"));
    out.push_str(if items.is_empty() { ")" } else { "\n)" });
    if g.is_node {
        out.push_str(" AS NODE");
    } else if g.is_edge {
        out.push_str(" AS EDGE");
    }
    if !g.memory_optimized {
        if let Some(ps) = &g.partition_scheme {
            out.push_str(&format!(" ON {}", quote_ident(ps)));
            if let Some(col) = &g.partition_column {
                out.push_str(&format!(" ({})", quote_ident(col)));
            }
        } else if let Some(fg) = &g.filegroup {
            out.push_str(&format!(" ON {}", quote_ident(fg)));
        }
        if let Some(lob) = &g.lob_filegroup {
            out.push_str(&format!(" TEXTIMAGE_ON {}", quote_ident(lob)));
        }
    }
    let options = table_options(g);
    if !options.is_empty() {
        out.push_str(&format!("\nWITH ({})", options.join(", ")));
    }
    out.push_str(";\n");

    // Check and foreign-key constraints
    let checks: Vec<&MsConstraint> = props
        .constraints
        .iter()
        .filter(|c| {
            matches!(
                c.kind,
                MsConstraintKind::Check | MsConstraintKind::ForeignKey
            )
        })
        .collect();
    if !checks.is_empty() {
        out.push('\n');
        for c in checks {
            out.push_str(&format!(
                "ALTER TABLE {full} WITH {} ADD CONSTRAINT {} {};\n",
                if c.trusted { "CHECK" } else { "NOCHECK" },
                quote_ident(&c.name),
                c.definition
            ));
            if !c.enabled {
                out.push_str(&format!(
                    "ALTER TABLE {full} NOCHECK CONSTRAINT {};\n",
                    quote_ident(&c.name)
                ));
            }
        }
    }

    // Owner and lock escalation
    if let Some(owner) = &g.owner {
        out.push_str(&format!(
            "\nALTER AUTHORIZATION ON OBJECT::{full} TO {};\n",
            quote_ident(owner)
        ));
    }
    if !g.memory_optimized && !g.lock_escalation.is_empty() && g.lock_escalation != "TABLE" {
        out.push_str(&format!(
            "\nALTER TABLE {full} SET (LOCK_ESCALATION = {});\n",
            g.lock_escalation
        ));
    }

    // Indexes no constraint owns
    for idx in props.indexes.iter().filter(|i| !i.constraint()) {
        let def = if idx.definition.is_empty() {
            render_index(g, idx)
        } else {
            idx.definition.clone()
        };
        out.push_str(&format!("\n{};\n", def.trim_end_matches(';')));
        if idx.disabled {
            out.push_str(&format!(
                "ALTER INDEX {} ON {full} DISABLE;\n",
                quote_ident(&idx.name)
            ));
        }
    }

    // Descriptions
    let mut comments = String::new();
    if let Some(c) = &g.comment {
        comments.push_str(&add_description(g, None, c));
    }
    for col in &props.columns {
        if let Some(c) = &col.comment {
            comments.push_str(&add_description(g, Some(("COLUMN", &col.name)), c));
        }
    }
    for con in &props.constraints {
        if let Some(c) = &con.comment {
            comments.push_str(&add_description(g, Some(("CONSTRAINT", &con.name)), c));
        }
    }
    for idx in &props.indexes {
        if let Some(c) = &idx.comment {
            comments.push_str(&add_description(g, Some(("INDEX", &idx.name)), c));
        }
    }
    if !comments.is_empty() {
        out.push('\n');
        out.push_str(&comments);
    }

    // Permissions
    if !props.permissions.is_empty() {
        out.push('\n');
        for p in &props.permissions {
            out.push_str(&permission_line(&full, p));
            out.push('\n');
        }
    }
    out
}

/// One column definition, for the `CREATE TABLE` body.
fn column_line(c: &MsColumn) -> String {
    let name = quote_ident(&c.name);
    if let Some(expr) = &c.computed {
        let mut line = format!("{name} AS {expr}");
        if c.persisted {
            line.push_str(" PERSISTED");
            if c.not_null {
                line.push_str(" NOT NULL");
            }
        }
        return line;
    }
    let mut line = format!("{name} {}", c.data_type);
    if let Some(coll) = &c.collation {
        line.push_str(&format!(" COLLATE {coll}"));
    }
    if c.sparse {
        line.push_str(" SPARSE");
    }
    if let Some(mask) = &c.masking {
        line.push_str(&format!(
            " MASKED WITH (FUNCTION = {})",
            quote_literal(mask)
        ));
    }
    if let Some(id) = &c.identity {
        line.push_str(&format!(" IDENTITY({}, {})", id.seed, id.increment));
        if id.not_for_replication {
            line.push_str(" NOT FOR REPLICATION");
        }
    }
    if let Some(row) = &c.generated_always {
        line.push_str(&format!(" GENERATED ALWAYS AS {row}"));
        if c.hidden {
            line.push_str(" HIDDEN");
        }
    }
    if c.rowguid {
        line.push_str(" ROWGUIDCOL");
    }
    line.push_str(if c.not_null { " NOT NULL" } else { " NULL" });
    if let Some(def) = &c.default {
        match &c.default_name {
            Some(n) => line.push_str(&format!(" CONSTRAINT {} DEFAULT {def}", quote_ident(n))),
            None => line.push_str(&format!(" DEFAULT {def}")),
        }
    }
    line
}

/// The `WITH` options of `CREATE TABLE`.
fn table_options(g: &MsTableGeneral) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(c) = g
        .compression
        .as_deref()
        .filter(|c| *c != "NONE" && !c.contains("COLUMNSTORE"))
    {
        out.push(format!("DATA_COMPRESSION = {c}"));
    }
    if g.memory_optimized {
        out.push("MEMORY_OPTIMIZED = ON".to_string());
        if let Some(d) = &g.durability {
            out.push(format!("DURABILITY = {d}"));
        }
    }
    if g.temporal_type == 2 {
        match &g.history_table {
            Some(h) => out.push(format!("SYSTEM_VERSIONING = ON (HISTORY_TABLE = {h})")),
            None => out.push("SYSTEM_VERSIONING = ON".to_string()),
        }
    }
    out
}

/// The `CREATE INDEX` statement of an index, without its `;`. An XML or spatial index is not
/// scripted: its statement needs facts the snapshot does not keep, and the line says so.
pub fn render_index(g: &MsTableGeneral, idx: &MsIndex) -> String {
    let full = qualified(None, &g.schema, &g.name);
    let name = quote_ident(&idx.name);
    if idx.index_type == "XML" || idx.index_type == "SPATIAL" {
        return format!("-- {} index {name} is not scripted", idx.index_type);
    }
    let mut sql = String::from("CREATE ");
    if idx.unique {
        sql.push_str("UNIQUE ");
    }
    sql.push_str(&format!("{} INDEX {name} ON {full}", idx.index_type));
    let clustered_columnstore = idx.index_type == "CLUSTERED COLUMNSTORE";
    if !clustered_columnstore {
        sql.push_str(&format!(" ({})", idx.key_columns.join(", ")));
    }
    if !idx.included.is_empty() {
        sql.push_str(&format!(" INCLUDE ({})", idx.included.join(", ")));
    }
    if let Some(f) = &idx.filter {
        sql.push_str(&format!(" WHERE {f}"));
    }
    let mut with = Vec::new();
    if idx.fill_factor > 0 {
        with.push(format!("FILLFACTOR = {}", idx.fill_factor));
    }
    if let Some(c) = idx
        .compression
        .as_deref()
        .filter(|c| *c != "NONE" && !c.contains("COLUMNSTORE"))
    {
        with.push(format!("DATA_COMPRESSION = {c}"));
    }
    if !with.is_empty() {
        sql.push_str(&format!(" WITH ({})", with.join(", ")));
    }
    if let Some(fg) = &idx.filegroup {
        sql.push_str(&format!(" ON {}", quote_ident(fg)));
    }
    sql
}

/// `EXEC sys.sp_addextendedproperty` of the table's `MS_Description`, or of one of its columns,
/// constraints or indexes.
fn add_description(g: &MsTableGeneral, level2: Option<(&str, &str)>, text: &str) -> String {
    let mut sql = format!(
        "EXEC sys.sp_addextendedproperty @name = N'MS_Description', @value = {}, \
         @level0type = N'SCHEMA', @level0name = {}, @level1type = N'TABLE', @level1name = {}",
        quote_literal(text),
        quote_literal(&g.schema),
        quote_literal(&g.name)
    );
    if let Some((kind, name)) = level2 {
        sql.push_str(&format!(
            ", @level2type = N'{kind}', @level2name = {}",
            quote_literal(name)
        ));
    }
    sql.push_str(";\n");
    sql
}

/// One `GRANT` or `DENY` line.
fn permission_line(full: &str, p: &MsPermission) -> String {
    let cols = p
        .column
        .as_deref()
        .map(|c| format!(" ({})", quote_ident(c)))
        .unwrap_or_default();
    let (verb, tail) = match p.state {
        MsGrantState::Grant => ("GRANT", ""),
        MsGrantState::GrantWithGrant => ("GRANT", " WITH GRANT OPTION"),
        MsGrantState::Deny => ("DENY", ""),
    };
    format!(
        "{verb} {}{cols} ON OBJECT::{full} TO {}{tail};",
        p.permission,
        quote_ident(&p.grantee)
    )
}

#[cfg(test)]
mod tests {
    use super::super::MsIdentity;
    use super::*;

    fn col(name: &str, ty: &str) -> MsColumn {
        MsColumn {
            name: name.into(),
            data_type: ty.into(),
            ..MsColumn::default()
        }
    }

    fn sample() -> TableProps {
        let mut id = col("id", "int");
        id.not_null = true;
        id.primary_key = true;
        id.identity = Some(MsIdentity {
            seed: "1".into(),
            increment: "1".into(),
            not_for_replication: false,
        });
        let mut name = col("Name", "nvarchar(40)");
        name.not_null = true;
        name.collation = Some("Latin1_General_CI_AS".into());
        name.comment = Some("who's".into());
        let mut qty = col("qty", "decimal(10,2)");
        qty.default = Some("((0))".into());
        qty.default_name = Some("DF_orders_qty".into());
        let mut twice = col("twice", "");
        twice.computed = Some("([id]*(2))".into());
        twice.persisted = true;
        TableProps {
            general: MsTableGeneral {
                database: "Shop".into(),
                schema: "dbo".into(),
                name: "orders".into(),
                owner: Some("app".into()),
                schema_owner: "dbo".into(),
                filegroup: Some("PRIMARY".into()),
                compression: Some("PAGE".into()),
                comment: Some("Orders".into()),
                lock_escalation: "AUTO".into(),
                ..MsTableGeneral::default()
            },
            columns: vec![id, name, qty, twice],
            constraints: vec![
                MsConstraint {
                    name: "PK_orders".into(),
                    kind: MsConstraintKind::PrimaryKey,
                    definition: "PRIMARY KEY CLUSTERED ([id] ASC)".into(),
                    trusted: true,
                    enabled: true,
                    comment: None,
                },
                MsConstraint {
                    name: "CK_qty".into(),
                    kind: MsConstraintKind::Check,
                    definition: "CHECK ([qty]>=(0))".into(),
                    trusted: false,
                    enabled: true,
                    comment: Some("never negative".into()),
                },
                MsConstraint {
                    name: "FK_cust".into(),
                    kind: MsConstraintKind::ForeignKey,
                    definition: "FOREIGN KEY ([id]) REFERENCES [dbo].[c] ([id])".into(),
                    trusted: true,
                    enabled: false,
                    comment: None,
                },
                MsConstraint {
                    name: "DF_orders_qty".into(),
                    kind: MsConstraintKind::Default,
                    definition: "DEFAULT ((0)) FOR [qty]".into(),
                    trusted: true,
                    enabled: true,
                    comment: None,
                },
            ],
            indexes: vec![
                MsIndex {
                    name: "PK_orders".into(),
                    index_type: "CLUSTERED".into(),
                    unique: true,
                    primary: true,
                    key_columns: vec!["[id] ASC".into()],
                    ..MsIndex::default()
                },
                MsIndex {
                    name: "IX_name".into(),
                    index_type: "NONCLUSTERED".into(),
                    key_columns: vec!["[Name] ASC".into()],
                    included: vec!["[qty]".into()],
                    filter: Some("([qty]>(0))".into()),
                    fill_factor: 90,
                    filegroup: Some("PRIMARY".into()),
                    disabled: true,
                    ..MsIndex::default()
                },
            ],
            permissions: vec![
                MsPermission {
                    grantee: "Reader".into(),
                    grantor: "dbo".into(),
                    permission: "SELECT".into(),
                    column: None,
                    state: MsGrantState::GrantWithGrant,
                },
                MsPermission {
                    grantee: "Reader".into(),
                    grantor: "dbo".into(),
                    permission: "UPDATE".into(),
                    column: Some("qty".into()),
                    state: MsGrantState::Deny,
                },
            ],
            ..TableProps::default()
        }
    }

    #[test]
    fn renders_a_full_script() {
        let ddl = render_table(&sample());
        let expected = "\
-- Table: [dbo].[orders] in [Shop]

-- DROP TABLE IF EXISTS [dbo].[orders];

CREATE TABLE [dbo].[orders]
(
    [id] int IDENTITY(1, 1) NOT NULL,
    [Name] nvarchar(40) COLLATE Latin1_General_CI_AS NOT NULL,
    [qty] decimal(10,2) NULL CONSTRAINT [DF_orders_qty] DEFAULT ((0)),
    [twice] AS ([id]*(2)) PERSISTED,
    CONSTRAINT [PK_orders] PRIMARY KEY CLUSTERED ([id] ASC)
) ON [PRIMARY]
WITH (DATA_COMPRESSION = PAGE);

ALTER TABLE [dbo].[orders] WITH NOCHECK ADD CONSTRAINT [CK_qty] CHECK ([qty]>=(0));
ALTER TABLE [dbo].[orders] WITH CHECK ADD CONSTRAINT [FK_cust] FOREIGN KEY ([id]) REFERENCES [dbo].[c] ([id]);
ALTER TABLE [dbo].[orders] NOCHECK CONSTRAINT [FK_cust];

ALTER AUTHORIZATION ON OBJECT::[dbo].[orders] TO [app];

ALTER TABLE [dbo].[orders] SET (LOCK_ESCALATION = AUTO);

CREATE NONCLUSTERED INDEX [IX_name] ON [dbo].[orders] ([Name] ASC) INCLUDE ([qty]) WHERE ([qty]>(0)) WITH (FILLFACTOR = 90) ON [PRIMARY];
ALTER INDEX [IX_name] ON [dbo].[orders] DISABLE;

EXEC sys.sp_addextendedproperty @name = N'MS_Description', @value = N'Orders', @level0type = N'SCHEMA', @level0name = N'dbo', @level1type = N'TABLE', @level1name = N'orders';
EXEC sys.sp_addextendedproperty @name = N'MS_Description', @value = N'who''s', @level0type = N'SCHEMA', @level0name = N'dbo', @level1type = N'TABLE', @level1name = N'orders', @level2type = N'COLUMN', @level2name = N'Name';
EXEC sys.sp_addextendedproperty @name = N'MS_Description', @value = N'never negative', @level0type = N'SCHEMA', @level0name = N'dbo', @level1type = N'TABLE', @level1name = N'orders', @level2type = N'CONSTRAINT', @level2name = N'CK_qty';

GRANT SELECT ON OBJECT::[dbo].[orders] TO [Reader] WITH GRANT OPTION;
DENY UPDATE ([qty]) ON OBJECT::[dbo].[orders] TO [Reader];
";
        assert_eq!(ddl, expected);
    }

    #[test]
    fn temporal_memory_optimized_and_graph_tables() {
        let mut p = TableProps::default();
        p.general.schema = "dbo".into();
        p.general.name = "t".into();
        p.general.temporal_type = 2;
        p.general.history_table = Some("[dbo].[tHistory]".into());
        p.general.period = Some(("ValidFrom".into(), "ValidTo".into()));
        p.general.filegroup = Some("PRIMARY".into());
        p.general.lob_filegroup = Some("LOB".into());
        let mut from = col("ValidFrom", "datetime2(7)");
        from.not_null = true;
        from.generated_always = Some("ROW START".into());
        from.hidden = true;
        p.columns = vec![from];
        let ddl = render_table(&p);
        assert!(ddl.starts_with("-- Table: [dbo].[t]\n"));
        assert!(
            ddl.contains(
                "[ValidFrom] datetime2(7) GENERATED ALWAYS AS ROW START HIDDEN NOT NULL,\n"
            )
        );
        assert!(ddl.contains("    PERIOD FOR SYSTEM_TIME ([ValidFrom], [ValidTo])\n) ON [PRIMARY] TEXTIMAGE_ON [LOB]\n"));
        assert!(ddl.contains("WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = [dbo].[tHistory]));"));

        p.general.memory_optimized = true;
        p.general.durability = Some("SCHEMA_ONLY".into());
        p.general.temporal_type = 0;
        p.general.period = None;
        p.general.lock_escalation = "AUTO".into();
        let ddl = render_table(&p);
        assert!(ddl.contains(")\nWITH (MEMORY_OPTIMIZED = ON, DURABILITY = SCHEMA_ONLY);"));
        assert!(!ddl.contains("LOCK_ESCALATION"));

        let mut n = TableProps::default();
        n.general.schema = "g".into();
        n.general.name = "person".into();
        n.general.is_node = true;
        n.general.partition_scheme = Some("ps".into());
        n.general.partition_column = Some("d".into());
        n.columns = vec![col("d", "date")];
        let ddl = render_table(&n);
        assert!(ddl.contains("    [d] date NULL\n) AS NODE ON [ps] ([d]);\n"));
    }

    #[test]
    fn index_kinds() {
        let g = MsTableGeneral {
            schema: "dbo".into(),
            name: "t".into(),
            ..MsTableGeneral::default()
        };
        let cci = MsIndex {
            name: "cci".into(),
            index_type: "CLUSTERED COLUMNSTORE".into(),
            compression: Some("COLUMNSTORE".into()),
            ..MsIndex::default()
        };
        assert_eq!(
            render_index(&g, &cci),
            "CREATE CLUSTERED COLUMNSTORE INDEX [cci] ON [dbo].[t]"
        );
        let ncci = MsIndex {
            name: "n".into(),
            index_type: "NONCLUSTERED COLUMNSTORE".into(),
            key_columns: vec!["[a]".into(), "[b]".into()],
            ..MsIndex::default()
        };
        assert_eq!(
            render_index(&g, &ncci),
            "CREATE NONCLUSTERED COLUMNSTORE INDEX [n] ON [dbo].[t] ([a], [b])"
        );
        let uq = MsIndex {
            name: "u".into(),
            index_type: "NONCLUSTERED".into(),
            unique: true,
            key_columns: vec!["[a] DESC".into()],
            compression: Some("ROW".into()),
            ..MsIndex::default()
        };
        assert_eq!(
            render_index(&g, &uq),
            "CREATE UNIQUE NONCLUSTERED INDEX [u] ON [dbo].[t] ([a] DESC) WITH (DATA_COMPRESSION = ROW)"
        );
        let xml = MsIndex {
            name: "x".into(),
            index_type: "XML".into(),
            ..MsIndex::default()
        };
        assert_eq!(render_index(&g, &xml), "-- XML index [x] is not scripted");
    }

    #[test]
    fn empty_table_closes_the_paren() {
        let mut p = TableProps::default();
        p.general.schema = "s".into();
        p.general.name = "t".into();
        assert!(render_table(&p).contains("CREATE TABLE [s].[t]\n(\n);\n"));
    }

    #[test]
    fn a_masked_rowguid_column() {
        let mut c = col("g", "uniqueidentifier");
        c.rowguid = true;
        c.not_null = true;
        c.masking = Some("default()".into());
        c.default = Some("(newsequentialid())".into());
        assert_eq!(
            column_line(&c),
            "[g] uniqueidentifier MASKED WITH (FUNCTION = N'default()') ROWGUIDCOL NOT NULL DEFAULT (newsequentialid())"
        );
    }
}
