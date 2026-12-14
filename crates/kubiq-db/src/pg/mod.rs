//! PostgreSQL advanced mode — the engine-specific model and the pure builders.
//!
//! This half has no driver dependency: the catalog reads that fill these types live on the
//! `Postgres` driver (`driver/postgres/props.rs`). The builders here are pure and are tested
//! without a server, like [`crate::edit::render_batch`].

pub mod acl;
pub mod activity;
pub mod change;
pub mod copy;
pub mod ddl;
pub mod dump;
pub mod maintenance;
pub mod objects;
pub mod plan;
pub mod scram;
pub mod version;

use serde::{Deserialize, Serialize};

/// Everything the table editor's property tabs show for one table, read in one round.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableProps {
    pub general: TableGeneral,
    pub columns: Vec<PgColumn>,
    pub constraints: Vec<PgConstraint>,
    pub indexes: Vec<PgIndex>,
    pub privileges: Vec<PgPrivilege>,
    pub statistics: Vec<PgStat>,
    /// The reverse-engineered DDL ([`ddl::render_table`]).
    pub ddl: String,
}

/// The General tab.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableGeneral {
    pub schema: String,
    pub name: String,
    pub owner: String,
    /// `None` is the database default (`pg_default`).
    pub tablespace: Option<String>,
    pub comment: Option<String>,
    /// `r` table, `p` partitioned table, `v` view, `m` materialized view, `f` foreign table.
    pub relkind: char,
    /// `p` permanent, `u` unlogged, `t` temporary.
    pub persistence: char,
    pub row_security: bool,
    pub force_row_security: bool,
    /// `reloptions`, as `key=value`.
    pub options: Vec<String>,
    /// The parents of an inheritance child or a partition, qualified.
    pub inherits: Vec<String>,
    /// `pg_get_partkeydef` of a partitioned table.
    pub partition_key: Option<String>,
    /// `pg_get_expr(relpartbound)` of a partition.
    pub partition_bound: Option<String>,
    /// Every role name, for the Owner choice.
    pub roles: Vec<String>,
    /// Every tablespace name, for the Tablespace choice.
    pub tablespaces: Vec<String>,
    /// `pg_get_viewdef` of a view or a materialized view.
    #[serde(default)]
    pub view_definition: Option<String>,
    /// The foreign server of a foreign table.
    #[serde(default)]
    pub foreign_server: Option<String>,
    /// `ftoptions` of a foreign table, as `key=value`.
    #[serde(default)]
    pub foreign_options: Vec<String>,
    /// `relispopulated` of a materialized view; `None` for the other kinds.
    #[serde(default)]
    pub populated: Option<bool>,
    /// What a materialized view holds that a drop and a new `CREATE` cannot keep: `column
    /// privileges`, `column comments`, `extended statistics`, `column statistics targets`. Empty
    /// for the other kinds.
    #[serde(default)]
    pub rebuild_loses: Vec<String>,
    /// The server has the `MAINTAIN` privilege (PostgreSQL 17 and later). It picks
    /// [`acl::table_privileges`].
    #[serde(default)]
    pub maintain: bool,
}

/// One column, in `attnum` order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgColumn {
    pub name: String,
    /// `format_type(atttypid, atttypmod)`.
    pub data_type: String,
    pub not_null: bool,
    /// `pg_get_expr(adbin)`; for a generated column, the generation expression.
    pub default: Option<String>,
    /// `a` always, `d` by default, `None` not an identity column.
    pub identity: Option<char>,
    /// A generated column, stored or virtual.
    pub generated: bool,
    /// A virtual generated column (`attgenerated = 'v'`, PostgreSQL 18). Implies `generated`.
    #[serde(default)]
    pub generated_virtual: bool,
    /// A collation that differs from the type's own, as quoted SQL (`pg_catalog."C"`).
    pub collation: Option<String>,
    pub comment: Option<String>,
    pub primary_key: bool,
    /// `attfdwoptions` of a foreign table's column, as `key=value`.
    #[serde(default)]
    pub fdw_options: Vec<String>,
    /// The sequence this column owns (`OWNED BY`). A `serial` column has one, and its default
    /// calls `nextval` on it.
    #[serde(default)]
    pub owned_sequence: Option<PgOwnedSequence>,
}

/// A sequence a column owns, with its parameters from `pg_sequence`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgOwnedSequence {
    /// Quoted qualified SQL (`app."Ticket Line_n_seq"`).
    pub name: String,
    /// `format_type(seqtypid)`: `smallint`, `integer` or `bigint`.
    pub data_type: String,
    pub start: i64,
    pub increment: i64,
    pub min: i64,
    pub max: i64,
    pub cache: i64,
    pub cycle: bool,
}

/// One constraint (`pg_constraint`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgConstraint {
    pub name: String,
    /// `p` primary key, `u` unique, `f` foreign key, `c` check, `x` exclusion, `n` not null.
    pub kind: char,
    /// `pg_get_constraintdef`.
    pub definition: String,
    pub validated: bool,
    pub comment: Option<String>,
}

/// One index (`pg_index`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgIndex {
    pub name: String,
    /// `pg_get_indexdef`.
    pub definition: String,
    /// The access method (`btree`, `gin`, …).
    pub method: String,
    pub unique: bool,
    pub primary: bool,
    pub valid: bool,
    /// The index's relation size in bytes.
    pub size_bytes: i64,
    /// `pg_stat_user_indexes.idx_scan`.
    pub scans: Option<i64>,
    /// Whether a constraint owns it (a primary key or unique constraint). Its DDL is the constraint's.
    pub constraint: bool,
    /// Whether it is a partition's index made from its partitioned parent's index
    /// (`pg_inherits`). The parent's index makes it again when the partition is created.
    #[serde(default)]
    pub inherited: bool,
}

/// One grantee's privileges on the table, from `aclexplode(relacl)`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgPrivilege {
    /// The role, or `PUBLIC`.
    pub grantee: String,
    pub grantor: String,
    /// The granted privilege keywords (`SELECT`, `INSERT`, …), in [`acl::TABLE_PRIVILEGES_17`] order.
    pub privileges: Vec<String>,
    /// The subset of `privileges` granted `WITH GRANT OPTION`.
    pub grantable: Vec<String>,
}

/// One label/value row of the Statistics tab (`pg_stat_user_tables`, sizes).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgStat {
    pub label: String,
    pub value: String,
}

/// Quote an identifier the way `quote_ident` does: bare when it is a lower-case word that is not a
/// key word (unreserved key words excepted), double-quoted otherwise.
pub fn quote_ident(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&name)
        && !COL_NAME.contains(&name)
        && !TYPE_FUNC_NAME.contains(&name);
    if bare {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// Quote a string literal. A text with a backslash becomes an escape string (`E'…'`, backslashes
/// doubled), so it reads the same whatever `standard_conforming_strings` says.
pub fn quote_literal(text: &str) -> String {
    if text.contains('\\') {
        format!("E'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
    } else {
        format!("'{}'", text.replace('\'', "''"))
    }
}

/// `schema.name`, each part quoted.
pub fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(name))
}

/// The reserved key words that force quoting (PostgreSQL's `RESERVED_KEYWORD` list).
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "both",
    "case",
    "cast",
    "check",
    "collate",
    "column",
    "constraint",
    "create",
    "current_catalog",
    "current_date",
    "current_role",
    "current_time",
    "current_timestamp",
    "current_user",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "false",
    "fetch",
    "for",
    "foreign",
    "from",
    "grant",
    "group",
    "having",
    "in",
    "initially",
    "intersect",
    "into",
    "lateral",
    "leading",
    "limit",
    "localtime",
    "localtimestamp",
    "not",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "placing",
    "primary",
    "references",
    "returning",
    "select",
    "session_user",
    "some",
    "symmetric",
    "system_user",
    "table",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "variadic",
    "when",
    "where",
    "window",
    "with",
];

/// The key words that cannot be a function or type name (`COL_NAME_KEYWORD`).
const COL_NAME: &[&str] = &[
    "between",
    "bigint",
    "bit",
    "boolean",
    "char",
    "character",
    "coalesce",
    "dec",
    "decimal",
    "exists",
    "extract",
    "float",
    "greatest",
    "grouping",
    "inout",
    "int",
    "integer",
    "interval",
    "json",
    "json_array",
    "json_arrayagg",
    "json_exists",
    "json_object",
    "json_objectagg",
    "json_query",
    "json_scalar",
    "json_serialize",
    "json_table",
    "json_value",
    "least",
    "merge_action",
    "national",
    "nchar",
    "none",
    "normalize",
    "nullif",
    "numeric",
    "out",
    "overlay",
    "position",
    "precision",
    "real",
    "row",
    "setof",
    "smallint",
    "substring",
    "time",
    "timestamp",
    "treat",
    "trim",
    "values",
    "varchar",
    "xmlattributes",
    "xmlconcat",
    "xmlelement",
    "xmlexists",
    "xmlforest",
    "xmlnamespaces",
    "xmlparse",
    "xmlpi",
    "xmlroot",
    "xmlserialize",
    "xmltable",
];

/// The key words that can be a function or type name but not a column name
/// (`TYPE_FUNC_NAME_KEYWORD`).
const TYPE_FUNC_NAME: &[&str] = &[
    "authorization",
    "binary",
    "collation",
    "concurrently",
    "cross",
    "current_schema",
    "freeze",
    "full",
    "ilike",
    "inner",
    "is",
    "isnull",
    "join",
    "left",
    "like",
    "natural",
    "notnull",
    "outer",
    "overlaps",
    "right",
    "similar",
    "tablesample",
    "verbose",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(quote_ident("orders"), "orders");
        assert_eq!(quote_ident("Orders"), "\"Orders\"");
        assert_eq!(quote_ident("user"), "\"user\"");
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_literal("it's"), "'it''s'");
        for word in [
            "left", "join", "is", "verbose", "int", "values", "xmltable", "user",
        ] {
            assert_eq!(quote_ident(word), format!("\"{word}\""));
        }
        assert_eq!(quote_ident("name"), "name"); // unreserved
        assert_eq!(quote_ident("a$b"), "\"a$b\"");
    }

    #[test]
    fn a_backslash_makes_an_escape_string() {
        assert_eq!(quote_literal("a\\b"), "E'a\\\\b'");
        assert_eq!(quote_literal("it's\\"), "E'it''s\\\\'");
        assert_eq!(quote_literal("plain"), "'plain'");
    }
}

/// The Roles panel: every role, as `pg_roles` and `pg_auth_members` give it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgRole {
    pub name: String,
    pub login: bool,
    pub superuser: bool,
    pub createdb: bool,
    pub createrole: bool,
    pub inherit: bool,
    pub replication: bool,
    pub bypassrls: bool,
    /// `-1` is no limit.
    pub connection_limit: i32,
    /// `rolvaliduntil` as text; `None` never expires.
    pub valid_until: Option<String>,
    /// Whether `valid_until` is in the past.
    pub expired: bool,
    /// The roles this role is a member of.
    pub member_of: Vec<RoleMembership>,
    /// The roles that are members of this role.
    pub members: Vec<String>,
    /// The role's own `ALTER ROLE … SET` values (`pg_db_role_setting`, in no database), as
    /// `name=value`.
    pub parameters: Vec<String>,
    /// The role's `ALTER ROLE … IN DATABASE … SET` values, in every database.
    #[serde(default)]
    pub db_parameters: Vec<RoleDbParameter>,
    pub comment: Option<String>,
    /// Sessions open now (`pg_stat_activity`).
    pub sessions: i64,
    /// Whether the role is a built-in `pg_*` role.
    pub builtin: bool,
}

/// One membership edge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleMembership {
    pub role: String,
    /// Whether any grant of the membership has the admin option.
    pub admin: bool,
    /// From PostgreSQL 16: every grantor of a grant of the membership (`pg_auth_members.grantor`).
    /// Empty before 16, where a revoke removes the one grant whoever made it.
    #[serde(default)]
    pub grantors: Vec<String>,
    /// From PostgreSQL 16: the grantors whose grant has the admin option.
    #[serde(default)]
    pub admin_grantors: Vec<String>,
}

/// One per-database role setting (`pg_db_role_setting` with a database).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleDbParameter {
    pub database: String,
    /// `name=value`.
    pub setting: String,
}

/// The Tablespaces panel: every tablespace, and every role name for the Owner choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgTablespaces {
    pub tablespaces: Vec<PgTablespace>,
    pub roles: Vec<String>,
}

/// One tablespace (`pg_tablespace`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgTablespace {
    pub name: String,
    pub owner: String,
    /// `pg_tablespace_location`. Empty for the built-in `pg_default` and `pg_global`.
    pub location: String,
    /// `pg_tablespace_size` in bytes. `None` when the user may not read it.
    pub size_bytes: Option<i64>,
    /// `spcoptions`, as `key=value`.
    pub options: Vec<String>,
    pub comment: Option<String>,
    /// Whether the tablespace is a built-in `pg_*` one.
    pub builtin: bool,
}

/// One server setting, as `pg_settings` gives it. Read-only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgSetting {
    pub name: String,
    pub setting: String,
    pub unit: Option<String>,
    pub category: String,
    pub short_desc: String,
    /// When a change takes effect: `internal`, `postmaster`, `sighup`, `superuser`, `user`, …
    pub context: String,
    /// Where the value comes from: `default`, `configuration file`, `database`, `user`, …
    pub source: String,
    pub pending_restart: bool,
}
