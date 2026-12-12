//! Object properties beyond the table: databases, schemas, views and materialized views,
//! sequences, and functions and procedures.
//!
//! This module holds the model one properties read fills ([`PgObjectProps`]), the
//! reverse-engineered DDL of each kind, and the rendering of the [`PgChange`] variants that edit
//! them. A view or a materialized view reuses [`TableProps`]: its DDL is
//! [`super::ddl::render_table`]. The catalog reads are on the driver
//! (`driver/postgres/objects.rs`).
//!
//! **Version gates.** [`gate`] refuses a change that the server's version cannot run, with
//! [`version::too_old`]'s text. The host calls [`gate_batch`] before it runs a batch.

use serde::{Deserialize, Serialize};

use super::acl::{
    DATABASE_PRIVILEGES, FUNCTION_PRIVILEGES, SCHEMA_PRIVILEGES, SEQUENCE_PRIVILEGES,
    TABLE_PRIVILEGES,
};
use super::change::{
    PgChange, Render, TableTarget, comment_text, fragment, grantee_name, ident, nonempty,
    plain_name, tbl,
};
use super::ddl::grant_lines;
use super::version::{self, PgVersion};
use super::{PgPrivilege, PgStat, TableProps, qualified, quote_ident, quote_literal};

// ── What a properties read names ────────────────────────────────────

/// The object of one properties read. `database` `None` is the connection's own.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PgObjectRef {
    Database {
        name: String,
    },
    Schema {
        database: Option<String>,
        name: String,
    },
    /// A view or a materialized view.
    View {
        database: Option<String>,
        schema: String,
        name: String,
    },
    Sequence {
        database: Option<String>,
        schema: String,
        name: String,
    },
    /// A function or a procedure. `args` are its identity arguments
    /// (`pg_get_function_identity_arguments`, `integer, text`). `None` takes the only one of the
    /// name and refuses an overloaded name.
    Function {
        database: Option<String>,
        schema: String,
        name: String,
        args: Option<String>,
    },
}

impl PgObjectRef {
    /// The database the read runs in: `None` is the connection's own. A database's own read
    /// runs in the connection's own database too: `pg_database` is shared.
    pub fn database(&self) -> Option<&str> {
        match self {
            PgObjectRef::Database { .. } => None,
            PgObjectRef::Schema { database, .. }
            | PgObjectRef::View { database, .. }
            | PgObjectRef::Sequence { database, .. }
            | PgObjectRef::Function { database, .. } => database.as_deref(),
        }
    }

    /// The kind as a word: `database`, `schema`, `view`, `sequence`, `function`.
    pub fn kind_word(&self) -> &'static str {
        match self {
            PgObjectRef::Database { .. } => "database",
            PgObjectRef::Schema { .. } => "schema",
            PgObjectRef::View { .. } => "view",
            PgObjectRef::Sequence { .. } => "sequence",
            PgObjectRef::Function { .. } => "function",
        }
    }

    /// `schema.name`, or `name` for a database or a schema; a function adds `(args)`. Unquoted,
    /// for labels only.
    pub fn label(&self) -> String {
        match self {
            PgObjectRef::Database { name } | PgObjectRef::Schema { name, .. } => name.clone(),
            PgObjectRef::View { schema, name, .. } | PgObjectRef::Sequence { schema, name, .. } => {
                format!("{schema}.{name}")
            }
            PgObjectRef::Function {
                schema, name, args, ..
            } => format!("{schema}.{name}({})", args.as_deref().unwrap_or("")),
        }
    }
}

/// One properties read: the object, the names the forms choose from, and its DDL.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PgObjectProps {
    /// The server's version (`server_version_num`). The forms hide what it lacks.
    pub version: PgVersion,
    /// Every role name, for the Owner choice.
    pub roles: Vec<String>,
    /// Every tablespace name, for the Tablespace choice.
    pub tablespaces: Vec<String>,
    pub object: PgObject,
    /// The reverse-engineered DDL.
    pub ddl: String,
}

/// The object's own facts, by kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PgObject {
    Database(PgDatabase),
    Schema(PgSchema),
    /// A view or a materialized view, as the table editor reads it.
    View(Box<TableProps>),
    Sequence(PgSequence),
    Function(PgFunction),
}

impl PgObject {
    /// The grants on the object.
    pub fn privileges(&self) -> &[PgPrivilege] {
        match self {
            PgObject::Database(d) => &d.privileges,
            PgObject::Schema(s) => &s.privileges,
            PgObject::View(v) => &v.privileges,
            PgObject::Sequence(s) => &s.privileges,
            PgObject::Function(f) => &f.privileges,
        }
    }

    /// The privilege keywords of the kind, in `GRANT` order.
    pub fn privilege_set(&self) -> &'static [&'static str] {
        match self {
            PgObject::Database(_) => &DATABASE_PRIVILEGES,
            PgObject::Schema(_) => &SCHEMA_PRIVILEGES,
            PgObject::View(_) => &TABLE_PRIVILEGES,
            PgObject::Sequence(_) => &SEQUENCE_PRIVILEGES,
            PgObject::Function(_) => &FUNCTION_PRIVILEGES,
        }
    }

    pub fn owner(&self) -> &str {
        match self {
            PgObject::Database(d) => &d.owner,
            PgObject::Schema(s) => &s.owner,
            PgObject::View(v) => &v.general.owner,
            PgObject::Sequence(s) => &s.owner,
            PgObject::Function(f) => &f.owner,
        }
    }

    pub fn comment(&self) -> Option<&str> {
        match self {
            PgObject::Database(d) => d.comment.as_deref(),
            PgObject::Schema(s) => s.comment.as_deref(),
            PgObject::View(v) => v.general.comment.as_deref(),
            PgObject::Sequence(s) => s.comment.as_deref(),
            PgObject::Function(f) => f.comment.as_deref(),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            PgObject::Database(d) => &d.name,
            PgObject::Schema(s) => &s.name,
            PgObject::View(v) => &v.general.name,
            PgObject::Sequence(s) => &s.name,
            PgObject::Function(f) => &f.name,
        }
    }
}

/// A database (`pg_database`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgDatabase {
    pub name: String,
    pub owner: String,
    pub encoding: String,
    pub collate: String,
    pub ctype: String,
    /// `libc`, `icu` or `builtin` (PostgreSQL 15). `None` before 15.
    pub locale_provider: Option<String>,
    /// The ICU locale (15, 16) or the provider's locale (`datlocale`, 17).
    pub locale: Option<String>,
    /// `daticurules` (16).
    pub icu_rules: Option<String>,
    pub tablespace: String,
    /// `-1` is no limit.
    pub connection_limit: i32,
    pub is_template: bool,
    pub allow_connections: bool,
    /// `pg_database_size`. `None` when the user may not connect to it.
    pub size_bytes: Option<i64>,
    pub comment: Option<String>,
    pub privileges: Vec<PgPrivilege>,
}

/// A schema (`pg_namespace`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgSchema {
    pub name: String,
    pub owner: String,
    pub comment: Option<String>,
    pub privileges: Vec<PgPrivilege>,
    /// The objects it holds, by kind (`Tables`, `Views`, …), as label/value rows.
    pub counts: Vec<PgStat>,
}

/// A sequence (`pg_sequence`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgSequence {
    pub schema: String,
    pub name: String,
    pub owner: String,
    /// `smallint`, `integer` or `bigint`.
    pub data_type: String,
    pub start: i64,
    pub increment: i64,
    pub min: i64,
    pub max: i64,
    pub cache: i64,
    pub cycle: bool,
    /// The column that owns it (`OWNED BY`): its table, in the sequence's schema, and column.
    pub owned_by: Option<OwnedBy>,
    /// The last value handed out. `None` before the first `nextval`, or when the user may not
    /// read it.
    pub last_value: Option<i64>,
    pub comment: Option<String>,
    pub privileges: Vec<PgPrivilege>,
}

/// The column a sequence belongs to. The table is in the sequence's schema.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedBy {
    pub table: String,
    pub column: String,
}

/// A function or a procedure (`pg_proc`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgFunction {
    pub schema: String,
    pub name: String,
    /// `f` function, `p` procedure, `a` aggregate, `w` window function.
    pub kind: char,
    /// `pg_get_function_arguments`: names, modes and defaults.
    pub arguments: String,
    /// `pg_get_function_identity_arguments`: what names the function among its overloads.
    pub identity_arguments: String,
    /// `pg_get_function_result`. `None` for a procedure.
    pub result: Option<String>,
    pub language: String,
    /// `i` immutable, `s` stable, `v` volatile.
    pub volatility: char,
    pub strict: bool,
    pub security_definer: bool,
    /// `s` safe, `r` restricted, `u` unsafe.
    pub parallel: char,
    pub cost: String,
    /// The estimated rows of a set-returning function. `0` for the others.
    pub rows: String,
    /// `proconfig`, as `name=value`.
    pub config: Vec<String>,
    /// `prosrc`.
    pub body: String,
    /// `pg_get_functiondef`: the whole `CREATE OR REPLACE` statement, without its `;`. Empty for
    /// an aggregate.
    pub definition: String,
    pub owner: String,
    pub comment: Option<String>,
    pub privileges: Vec<PgPrivilege>,
}

impl PgFunction {
    pub fn is_procedure(&self) -> bool {
        self.kind == 'p'
    }

    /// The target of the changes that edit it.
    pub fn target(&self) -> FunctionTarget {
        FunctionTarget {
            schema: self.schema.clone(),
            name: self.name.clone(),
            args: self.identity_arguments.clone(),
            procedure: self.is_procedure(),
        }
    }
}

// ── The change targets and options ──────────────────────────────────

/// A function or a procedure, as a change names it: `FUNCTION s.f(integer, text)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionTarget {
    pub schema: String,
    pub name: String,
    /// The identity arguments; empty for none.
    pub args: String,
    /// A procedure (PostgreSQL 11).
    #[serde(default)]
    pub procedure: bool,
}

/// The object of a [`PgChange::GrantOn`] or [`PgChange::RevokeOn`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GrantTarget {
    Database { name: String },
    Schema { name: String },
    Sequence(TableTarget),
    Function(FunctionTarget),
}

impl GrantTarget {
    /// The privilege keywords this kind accepts, in `GRANT` order.
    pub fn privileges(&self) -> &'static [&'static str] {
        match self {
            GrantTarget::Database { .. } => &DATABASE_PRIVILEGES,
            GrantTarget::Schema { .. } => &SCHEMA_PRIVILEGES,
            GrantTarget::Sequence(_) => &SEQUENCE_PRIVILEGES,
            GrantTarget::Function(_) => &FUNCTION_PRIVILEGES,
        }
    }
}

/// The options of `CREATE DATABASE`. `None` is the server's default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateDatabaseOptions {
    pub owner: Option<String>,
    pub template: Option<String>,
    /// `UTF8`, `LATIN1`, …
    pub encoding: Option<String>,
    /// `libc`, `icu` (PostgreSQL 15) or `builtin` (17).
    pub locale_provider: Option<String>,
    /// `LOCALE`: the collation and the character classes in one.
    pub locale: Option<String>,
    pub tablespace: Option<String>,
    pub connection_limit: Option<i32>,
    pub is_template: Option<bool>,
}

/// The options of `ALTER DATABASE … WITH`. `None` leaves an option as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseOptions {
    pub connection_limit: Option<i32>,
    pub is_template: Option<bool>,
    pub allow_connections: Option<bool>,
}

/// The options of `ALTER SEQUENCE`. `None` leaves an option as it is; `Some(None)` of a bound
/// is `NO MINVALUE` / `NO MAXVALUE`, of `restart` a restart at the start value, and of
/// `owned_by` `OWNED BY NONE`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceOptions {
    /// `smallint`, `integer` or `bigint` (PostgreSQL 10).
    pub data_type: Option<String>,
    pub increment: Option<i64>,
    pub min: Option<Option<i64>>,
    pub max: Option<Option<i64>>,
    pub start: Option<i64>,
    pub restart: Option<Option<i64>>,
    pub cache: Option<i64>,
    pub cycle: Option<bool>,
    pub owned_by: Option<Option<OwnedBy>>,
}

// ── The gates ───────────────────────────────────────────────────────

/// `DROP DATABASE … WITH (FORCE)`.
pub const DROP_DATABASE_FORCE: PgVersion = PgVersion::major(13);
/// `LOCALE_PROVIDER` of `CREATE DATABASE`.
pub const LOCALE_PROVIDER: PgVersion = PgVersion::major(15);
/// The `builtin` locale provider.
pub const BUILTIN_PROVIDER: PgVersion = PgVersion::major(17);
/// `ALLOW_CONNECTIONS` and `IS_TEMPLATE` of `ALTER DATABASE`.
pub const DATABASE_FLAGS: PgVersion = PgVersion(90500);
/// The `security_invoker` view option.
pub const SECURITY_INVOKER: PgVersion = PgVersion::major(15);
/// `ALTER SEQUENCE … AS type`, and the `pg_sequence` catalog.
pub const SEQUENCE_AS: PgVersion = PgVersion::major(10);
/// Procedures (`CREATE PROCEDURE`, `prokind`).
pub const PROCEDURES: PgVersion = PgVersion::major(11);

/// Refuse a change the server's version cannot run.
pub fn gate(change: &PgChange, v: PgVersion) -> Result<(), String> {
    let need = |on: bool, option: &str, at: PgVersion| {
        if on && !v.has(at) {
            Err(version::too_old(option, at, v))
        } else {
            Ok(())
        }
    };
    let option_named = |options: &[String], key: &str| {
        options.iter().any(|o| {
            o.split('=')
                .next()
                .is_some_and(|k| k.trim().eq_ignore_ascii_case(key))
        })
    };
    match change {
        PgChange::DropDatabase { force, .. } => {
            need(*force, "DROP DATABASE … FORCE", DROP_DATABASE_FORCE)
        }
        PgChange::CreateDatabase { options, .. } => {
            let provider = options.locale_provider.as_deref();
            need(provider.is_some(), "LOCALE_PROVIDER", LOCALE_PROVIDER)?;
            need(
                provider == Some("builtin"),
                "The builtin locale provider",
                BUILTIN_PROVIDER,
            )
        }
        PgChange::SetDatabaseOptions { options, .. } => need(
            options.is_template.is_some() || options.allow_connections.is_some(),
            "IS_TEMPLATE and ALLOW_CONNECTIONS",
            DATABASE_FLAGS,
        ),
        PgChange::ReplaceView { options, .. } => need(
            option_named(options, "security_invoker"),
            "security_invoker",
            SECURITY_INVOKER,
        ),
        PgChange::SetViewOption { name, .. } => need(
            name.trim().eq_ignore_ascii_case("security_invoker"),
            "security_invoker",
            SECURITY_INVOKER,
        ),
        PgChange::AlterSequence { options, .. } => need(
            options.data_type.is_some(),
            "ALTER SEQUENCE … AS",
            SEQUENCE_AS,
        ),
        PgChange::RenameFunction { function, .. }
        | PgChange::SetFunctionOwner { function, .. }
        | PgChange::SetFunctionComment { function, .. }
        | PgChange::ReplaceFunction { function, .. }
        | PgChange::GrantOn {
            object: GrantTarget::Function(function),
            ..
        }
        | PgChange::RevokeOn {
            object: GrantTarget::Function(function),
            ..
        } => need(function.procedure, "A procedure", PROCEDURES),
        _ => Ok(()),
    }
}

/// [`gate`] over a batch. The error carries the index of the first refused change.
pub fn gate_batch(changes: &[PgChange], v: PgVersion) -> Result<(), (usize, String)> {
    changes
        .iter()
        .enumerate()
        .try_for_each(|(at, c)| gate(c, v).map_err(|e| (at, e)))
}

/// What to add to a failure of `change`, when the server refused it for a reason the user can
/// act on: a session connected to the database it renames, moves or drops.
pub fn failure_hint(change: &PgChange, message: &str) -> Option<&'static str> {
    let database = matches!(
        change,
        PgChange::RenameDatabase { .. }
            | PgChange::SetDatabaseTablespace { .. }
            | PgChange::DropDatabase { .. }
    );
    if !database {
        return None;
    }
    if message.contains("being accessed by other users") {
        Some(
            "Other sessions are connected to the database, Kubiq's own included. Open the \
             Activity panel, end those sessions, then apply again.",
        )
    } else if message.contains("current database") {
        Some("The change ran in the database it changes. Run it from another database.")
    } else {
        None
    }
}

/// The database a database-level change runs in: `postgres`, or `template1` when the change
/// acts on `postgres` itself. A rename or a drop cannot run in the database it acts on.
pub fn maintenance_database(target: &str) -> &'static str {
    if target == "postgres" {
        "template1"
    } else {
        "postgres"
    }
}

// ── Rendering ───────────────────────────────────────────────────────

/// The statements of an object change ([`super::change::render`] hands them here).
pub(super) fn render(change: &PgChange, _mode: Render) -> Result<Vec<String>, String> {
    use PgChange::*;
    let one = |s: String| Ok(vec![s]);
    match change {
        CreateDatabase { name, options } => one(create_database(name, options)?),
        DropDatabase { name, force } => one(format!(
            "DROP DATABASE {}{}",
            ident("database name", name)?,
            if *force { " WITH (FORCE)" } else { "" }
        )),
        RenameDatabase { from, to } => one(format!(
            "ALTER DATABASE {} RENAME TO {}",
            ident("database name", from)?,
            ident("new database name", to)?
        )),
        SetDatabaseOwner { name, owner } => one(format!(
            "ALTER DATABASE {} OWNER TO {}",
            ident("database name", name)?,
            ident("owner", owner)?
        )),
        SetDatabaseOptions { name, options } => {
            let mut parts = Vec::new();
            if let Some(on) = options.allow_connections {
                parts.push(format!("ALLOW_CONNECTIONS {on}"));
            }
            if let Some(limit) = options.connection_limit {
                parts.push(format!("CONNECTION LIMIT {}", connection_limit(limit)?));
            }
            if let Some(on) = options.is_template {
                parts.push(format!("IS_TEMPLATE {on}"));
            }
            if parts.is_empty() {
                return Err("database options: nothing to change".into());
            }
            one(format!(
                "ALTER DATABASE {} WITH {}",
                ident("database name", name)?,
                parts.join(" ")
            ))
        }
        SetDatabaseTablespace { name, tablespace } => one(format!(
            "ALTER DATABASE {} SET TABLESPACE {}",
            ident("database name", name)?,
            ident("tablespace", tablespace)?
        )),
        SetDatabaseComment { name, comment } => one(format!(
            "COMMENT ON DATABASE {} IS {}",
            ident("database name", name)?,
            comment_text(comment)
        )),
        CreateSchema { name, owner } => {
            let mut sql = format!("CREATE SCHEMA {}", ident("schema name", name)?);
            if let Some(owner) = owner {
                sql.push_str(&format!(" AUTHORIZATION {}", ident("owner", owner)?));
            }
            one(sql)
        }
        RenameSchema { from, to } => one(format!(
            "ALTER SCHEMA {} RENAME TO {}",
            ident("schema name", from)?,
            ident("new schema name", to)?
        )),
        SetSchemaOwner { name, owner } => one(format!(
            "ALTER SCHEMA {} OWNER TO {}",
            ident("schema name", name)?,
            ident("owner", owner)?
        )),
        SetSchemaComment { name, comment } => one(format!(
            "COMMENT ON SCHEMA {} IS {}",
            ident("schema name", name)?,
            comment_text(comment)
        )),
        DropSchema { name, cascade } => one(format!(
            "DROP SCHEMA {}{}",
            ident("schema name", name)?,
            if *cascade { " CASCADE" } else { "" }
        )),
        ReplaceView {
            view,
            definition,
            options,
        } => {
            let mut sql = format!("CREATE OR REPLACE VIEW {}", tbl(view)?);
            if !options.is_empty() {
                let items = options
                    .iter()
                    .map(|o| {
                        let (k, v) = o.split_once('=').ok_or("view option: not key=value")?;
                        view_option(k, Some(v))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                sql.push_str(&format!(" WITH ({})", items.join(", ")));
            }
            let body = one_statement("view definition", definition)?;
            sql.push_str(&format!(" AS\n{body}"));
            one(sql)
        }
        SetViewOption { view, name, value } => one(match value {
            Some(v) => format!(
                "ALTER VIEW {} SET ({})",
                tbl(view)?,
                view_option(name, Some(v))?
            ),
            None => format!(
                "ALTER VIEW {} RESET ({})",
                tbl(view)?,
                view_option(name, None)?
            ),
        }),
        RenameView {
            view,
            materialized,
            to,
        } => one(format!(
            "ALTER {} {} RENAME TO {}",
            view_word(*materialized),
            tbl(view)?,
            ident("new view name", to)?
        )),
        SetViewOwner {
            view,
            materialized,
            owner,
        } => one(format!(
            "ALTER {} {} OWNER TO {}",
            view_word(*materialized),
            tbl(view)?,
            ident("owner", owner)?
        )),
        SetViewComment {
            view,
            materialized,
            comment,
        } => one(format!(
            "COMMENT ON {} {} IS {}",
            view_word(*materialized),
            tbl(view)?,
            comment_text(comment)
        )),
        RefreshMaterializedView {
            view,
            concurrently,
            with_data,
        } => {
            if *concurrently && !*with_data {
                return Err("refresh: CONCURRENTLY cannot be used with WITH NO DATA".into());
            }
            one(format!(
                "REFRESH MATERIALIZED VIEW {}{}{}",
                if *concurrently { "CONCURRENTLY " } else { "" },
                tbl(view)?,
                if *with_data { "" } else { " WITH NO DATA" }
            ))
        }
        AlterSequence { sequence, options } => one(alter_sequence(sequence, options)?),
        SetSequenceValue {
            sequence,
            value,
            is_called,
        } => one(format!(
            "SELECT setval({}, {value}, {is_called})",
            quote_literal(&tbl(sequence)?)
        )),
        RenameSequence { sequence, to } => one(format!(
            "ALTER SEQUENCE {} RENAME TO {}",
            tbl(sequence)?,
            ident("new sequence name", to)?
        )),
        SetSequenceOwner { sequence, owner } => one(format!(
            "ALTER SEQUENCE {} OWNER TO {}",
            tbl(sequence)?,
            ident("owner", owner)?
        )),
        SetSequenceComment { sequence, comment } => one(format!(
            "COMMENT ON SEQUENCE {} IS {}",
            tbl(sequence)?,
            comment_text(comment)
        )),
        RenameFunction { function, to } => one(format!(
            "ALTER {} RENAME TO {}",
            routine(function)?,
            ident("new function name", to)?
        )),
        SetFunctionOwner { function, owner } => one(format!(
            "ALTER {} OWNER TO {}",
            routine(function)?,
            ident("owner", owner)?
        )),
        SetFunctionComment { function, comment } => one(format!(
            "COMMENT ON {} IS {}",
            routine(function)?,
            comment_text(comment)
        )),
        ReplaceFunction {
            function,
            definition,
        } => {
            let text = one_statement("function definition", definition)?;
            let words: Vec<String> = text
                .split_whitespace()
                .take(4)
                .map(str::to_ascii_uppercase)
                .collect();
            let word = if function.procedure {
                "PROCEDURE"
            } else {
                "FUNCTION"
            };
            if words != ["CREATE", "OR", "REPLACE", word] {
                return Err(format!(
                    "function definition: not a CREATE OR REPLACE {word} statement"
                ));
            }
            one(text)
        }
        GrantOn {
            object,
            grantee,
            privileges,
            with_grant,
        } => one(format!(
            "GRANT {} ON {} TO {}{}",
            privilege_list(object, privileges)?,
            grant_object(object)?,
            grantee_name(grantee)?,
            if *with_grant {
                " WITH GRANT OPTION"
            } else {
                ""
            }
        )),
        RevokeOn {
            object,
            grantee,
            privileges,
        } => one(format!(
            "REVOKE {} ON {} FROM {}",
            privilege_list(object, privileges)?,
            grant_object(object)?,
            grantee_name(grantee)?
        )),
        _ => Err("not an object change".into()),
    }
}

fn connection_limit(limit: i32) -> Result<i32, String> {
    if limit < -1 {
        Err("connection limit: below -1".into())
    } else {
        Ok(limit)
    }
}

fn create_database(name: &str, o: &CreateDatabaseOptions) -> Result<String, String> {
    let mut parts = Vec::new();
    if let Some(owner) = &o.owner {
        parts.push(format!("OWNER = {}", ident("owner", owner)?));
    }
    if let Some(template) = &o.template {
        parts.push(format!("TEMPLATE = {}", ident("template", template)?));
    }
    if let Some(encoding) = &o.encoding {
        parts.push(format!(
            "ENCODING = {}",
            quote_literal(&plain_name("encoding", encoding)?)
        ));
    }
    if let Some(provider) = &o.locale_provider {
        let p = provider.trim().to_ascii_lowercase();
        if !matches!(p.as_str(), "libc" | "icu" | "builtin") {
            return Err(format!("locale provider: unknown provider {provider:?}"));
        }
        parts.push(format!("LOCALE_PROVIDER = {p}"));
    }
    if let Some(locale) = &o.locale {
        parts.push(format!(
            "LOCALE = {}",
            quote_literal(&nonempty("locale", locale)?)
        ));
    }
    if let Some(ts) = &o.tablespace {
        parts.push(format!("TABLESPACE = {}", ident("tablespace", ts)?));
    }
    if let Some(limit) = o.connection_limit {
        parts.push(format!("CONNECTION LIMIT = {}", connection_limit(limit)?));
    }
    if let Some(on) = o.is_template {
        parts.push(format!("IS_TEMPLATE = {on}"));
    }
    let mut sql = format!("CREATE DATABASE {}", ident("database name", name)?);
    if !parts.is_empty() {
        sql.push_str(" WITH ");
        sql.push_str(&parts.join(" "));
    }
    Ok(sql)
}

fn view_word(materialized: bool) -> &'static str {
    if materialized {
        "MATERIALIZED VIEW"
    } else {
        "VIEW"
    }
}

/// One view option as `WITH (…)` and `SET (…)` take it. `value` `None` is the bare name, for
/// `RESET`.
fn view_option(name: &str, value: Option<&str>) -> Result<String, String> {
    let key = name.trim().to_ascii_lowercase();
    if !matches!(
        key.as_str(),
        "check_option" | "security_barrier" | "security_invoker"
    ) {
        return Err(format!("view option: unknown option {name:?}"));
    }
    let Some(value) = value else {
        return Ok(key);
    };
    let v = value.trim().to_ascii_lowercase();
    let ok = if key == "check_option" {
        matches!(v.as_str(), "local" | "cascaded")
    } else {
        matches!(v.as_str(), "true" | "false" | "on" | "off")
    };
    if !ok {
        return Err(format!("view option {key}: bad value {value:?}"));
    }
    Ok(format!("{key}={v}"))
}

fn alter_sequence(sequence: &TableTarget, o: &SequenceOptions) -> Result<String, String> {
    let mut parts = Vec::new();
    if let Some(ty) = &o.data_type {
        let t = ty.trim().to_ascii_lowercase();
        let t = match t.as_str() {
            "smallint" | "int2" => "smallint",
            "integer" | "int" | "int4" => "integer",
            "bigint" | "int8" => "bigint",
            _ => {
                return Err(format!(
                    "sequence type: {ty:?} is not smallint, integer or bigint"
                ));
            }
        };
        parts.push(format!("AS {t}"));
    }
    if let Some(inc) = o.increment {
        if inc == 0 {
            return Err("increment: zero".into());
        }
        parts.push(format!("INCREMENT BY {inc}"));
    }
    match o.min {
        Some(Some(v)) => parts.push(format!("MINVALUE {v}")),
        Some(None) => parts.push("NO MINVALUE".into()),
        None => {}
    }
    match o.max {
        Some(Some(v)) => parts.push(format!("MAXVALUE {v}")),
        Some(None) => parts.push("NO MAXVALUE".into()),
        None => {}
    }
    if let Some(v) = o.start {
        parts.push(format!("START WITH {v}"));
    }
    match o.restart {
        Some(Some(v)) => parts.push(format!("RESTART WITH {v}")),
        Some(None) => parts.push("RESTART".into()),
        None => {}
    }
    if let Some(cache) = o.cache {
        if cache < 1 {
            return Err("cache: below 1".into());
        }
        parts.push(format!("CACHE {cache}"));
    }
    if let Some(cycle) = o.cycle {
        parts.push(if cycle { "CYCLE" } else { "NO CYCLE" }.into());
    }
    match &o.owned_by {
        Some(Some(by)) => parts.push(format!(
            "OWNED BY {}.{}",
            qualified(
                &nonempty("schema", &sequence.schema)?,
                &nonempty("owning table", &by.table)?
            ),
            ident("owning column", &by.column)?
        )),
        Some(None) => parts.push("OWNED BY NONE".into()),
        None => {}
    }
    if parts.is_empty() {
        return Err("sequence options: nothing to change".into());
    }
    Ok(format!(
        "ALTER SEQUENCE {} {}",
        tbl(sequence)?,
        parts.join(" ")
    ))
}

/// `FUNCTION s.f(args)` or `PROCEDURE s.p(args)`.
fn routine(f: &FunctionTarget) -> Result<String, String> {
    let word = if f.procedure { "PROCEDURE" } else { "FUNCTION" };
    let args = if f.args.trim().is_empty() {
        String::new()
    } else {
        fragment("function arguments", &f.args)?
    };
    Ok(format!(
        "{word} {}({args})",
        qualified(
            &nonempty("schema", &f.schema)?,
            &nonempty("function name", &f.name)?
        )
    ))
}

fn grant_object(object: &GrantTarget) -> Result<String, String> {
    Ok(match object {
        GrantTarget::Database { name } => format!("DATABASE {}", ident("database name", name)?),
        GrantTarget::Schema { name } => format!("SCHEMA {}", ident("schema name", name)?),
        GrantTarget::Sequence(s) => format!("SEQUENCE {}", tbl(s)?),
        GrantTarget::Function(f) => routine(f)?,
    })
}

fn privilege_list(object: &GrantTarget, privileges: &[String]) -> Result<String, String> {
    if privileges.is_empty() {
        return Err("privileges: empty".into());
    }
    let allowed = object.privileges();
    let mut out = Vec::new();
    for p in privileges {
        let mut up = p.trim().to_ascii_uppercase();
        if up == "TEMP" {
            up = "TEMPORARY".into();
        }
        if up == "ALL" {
            if privileges.len() > 1 {
                return Err("privileges: ALL cannot be combined with others".into());
            }
            return Ok("ALL PRIVILEGES".into());
        }
        if !allowed.contains(&up.as_str()) {
            return Err(format!("privileges: {p:?} does not apply here"));
        }
        out.push(up);
    }
    Ok(out.join(", "))
}

/// One whole statement the user wrote (a view's query, a `CREATE OR REPLACE FUNCTION`): its
/// text without the trailing `;`.
///
/// The scan knows `'…'` literals, `"…"` identifiers and dollar quoting (`$$…$$`, `$tag$…$tag$`),
/// so a body may hold any text. It refuses every form whose end it cannot find the way the server
/// does: a `;` or a comment outside quotes, an `E'…'` escape string, a backslash inside a plain
/// literal, and a `$` that starts no dollar quote. A `BEGIN ATOMIC` body has a `;` outside quotes
/// and is refused: edit it in a SQL tab.
pub fn one_statement(field: &str, text: &str) -> Result<String, String> {
    let mut text = text.trim();
    while let Some(t) = text.strip_suffix(';') {
        text = t.trim_end();
    }
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    let chars: Vec<char> = text.chars().collect();
    let ident_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || !c.is_ascii();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = i.checked_sub(1).map(|p| chars[p]);
        match c {
            '\'' => {
                if prev.is_some_and(|p| p.eq_ignore_ascii_case(&'e'))
                    && !i.checked_sub(2).map(|p| chars[p]).is_some_and(ident_char)
                {
                    return Err(format!("{field}: an E'…' escape string is not allowed"));
                }
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(format!("{field}: unbalanced quote")),
                        Some('\\') => {
                            return Err(format!(
                                "{field}: a backslash inside a string literal is not allowed"
                            ));
                        }
                        Some('\'') if chars.get(i + 1) == Some(&'\'') => i += 2,
                        Some('\'') => break,
                        Some(_) => i += 1,
                    }
                }
            }
            '"' => {
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(format!("{field}: unbalanced quote")),
                        Some('"') if chars.get(i + 1) == Some(&'"') => i += 2,
                        Some('"') => break,
                        Some(_) => i += 1,
                    }
                }
            }
            '$' if prev.is_some_and(ident_char) => {}
            '$' => {
                // a dollar quote: `$` [tag] `$`, the tag an identifier that starts no digit
                let mut j = i + 1;
                while chars
                    .get(j)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_' || !c.is_ascii())
                {
                    j += 1;
                }
                let tag_ok = chars.get(j) == Some(&'$')
                    && !chars.get(i + 1).is_some_and(|c| c.is_ascii_digit());
                if !tag_ok {
                    return Err(format!(
                        "{field}: a `$` outside quotes that starts no dollar quote is not allowed"
                    ));
                }
                let tag: String = chars[i..=j].iter().collect();
                let rest: String = chars[j + 1..].iter().collect();
                let Some(end) = rest.find(&tag) else {
                    return Err(format!("{field}: unbalanced dollar quote {tag}"));
                };
                i = j + 1 + rest[..end].chars().count() + tag.chars().count() - 1;
            }
            ';' => return Err(format!("{field}: a `;` outside quotes is not allowed")),
            '-' if chars.get(i + 1) == Some(&'-') => {
                return Err(format!("{field}: a comment outside quotes is not allowed"));
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                return Err(format!("{field}: a comment outside quotes is not allowed"));
            }
            _ => {}
        }
        i += 1;
    }
    Ok(text.to_string())
}

// ── DDL ─────────────────────────────────────────────────────────────

/// The grant lines of an object. `public` is what `PUBLIC` holds by default (`EXECUTE` on a
/// function, `CONNECT` and `TEMPORARY` on a database): when it holds less now, a
/// `REVOKE ALL … FROM PUBLIC` comes first.
fn grants(
    on: &str,
    all: &[&str],
    public: &[&str],
    owner: &str,
    privileges: &[PgPrivilege],
) -> String {
    let held: Vec<&str> = privileges
        .iter()
        .filter(|p| p.grantee == "PUBLIC")
        .flat_map(|p| p.privileges.iter().map(String::as_str))
        .collect();
    let mut lines: Vec<String> = Vec::new();
    if !public.iter().all(|k| held.contains(k)) {
        lines.push(format!("REVOKE ALL ON {on} FROM PUBLIC;"));
    }
    lines.extend(
        privileges
            .iter()
            .flat_map(|p| grant_lines(on, all, owner, p)),
    );
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n{}\n", lines.join("\n"))
    }
}

fn comment_line(on: &str, comment: &Option<String>) -> String {
    match comment {
        Some(c) => format!("\nCOMMENT ON {on}\n    IS {};\n", quote_literal(c)),
        None => String::new(),
    }
}

/// The `CREATE DATABASE` script, with its flags, comment and grants.
pub fn database_ddl(d: &PgDatabase) -> String {
    let name = quote_ident(&d.name);
    let mut out = format!(
        "-- Database: {}\n\n-- DROP DATABASE IF EXISTS {name};\n\nCREATE DATABASE {name}\n    WITH\n    OWNER = {}\n    ENCODING = {}\n",
        d.name,
        quote_ident(&d.owner),
        quote_literal(&d.encoding)
    );
    let provider = d.locale_provider.as_deref().unwrap_or("libc");
    if provider != "libc" {
        out.push_str(&format!("    LOCALE_PROVIDER = {provider}\n"));
        if let Some(locale) = &d.locale {
            let word = if provider == "icu" {
                "ICU_LOCALE"
            } else {
                "BUILTIN_LOCALE"
            };
            out.push_str(&format!("    {word} = {}\n", quote_literal(locale)));
        }
        if let Some(rules) = &d.icu_rules {
            out.push_str(&format!("    ICU_RULES = {}\n", quote_literal(rules)));
        }
    }
    out.push_str(&format!(
        "    LC_COLLATE = {}\n    LC_CTYPE = {}\n    TABLESPACE = {}\n    CONNECTION LIMIT = {}\n    IS_TEMPLATE = {};\n",
        quote_literal(&d.collate),
        quote_literal(&d.ctype),
        quote_ident(&d.tablespace),
        d.connection_limit,
        d.is_template
    ));
    if !d.allow_connections {
        out.push_str(&format!(
            "\nALTER DATABASE {name} WITH ALLOW_CONNECTIONS false;\n"
        ));
    }
    out.push_str(&comment_line(&format!("DATABASE {name}"), &d.comment));
    out.push_str(&grants(
        &format!("DATABASE {name}"),
        &DATABASE_PRIVILEGES,
        &["CONNECT", "TEMPORARY"],
        &d.owner,
        &d.privileges,
    ));
    out
}

/// The `CREATE SCHEMA` script, with its comment and grants.
pub fn schema_ddl(s: &PgSchema) -> String {
    let name = quote_ident(&s.name);
    let mut out = format!(
        "-- SCHEMA: {}\n\n-- DROP SCHEMA IF EXISTS {name};\n\nCREATE SCHEMA IF NOT EXISTS {name}\n    AUTHORIZATION {};\n",
        s.name,
        quote_ident(&s.owner)
    );
    out.push_str(&comment_line(&format!("SCHEMA {name}"), &s.comment));
    out.push_str(&grants(
        &format!("SCHEMA {name}"),
        &SCHEMA_PRIVILEGES,
        &[],
        &s.owner,
        &s.privileges,
    ));
    out
}

/// The `CREATE SEQUENCE` script, with its owning column, owner, comment and grants.
pub fn sequence_ddl(s: &PgSequence) -> String {
    let full = qualified(&s.schema, &s.name);
    let mut out = format!(
        "-- SEQUENCE: {}.{}\n\n-- DROP SEQUENCE IF EXISTS {full};\n\nCREATE SEQUENCE IF NOT EXISTS {full}\n    AS {}\n    INCREMENT {}\n    START {}\n    MINVALUE {}\n    MAXVALUE {}\n    CACHE {}{};\n",
        s.schema,
        s.name,
        s.data_type,
        s.increment,
        s.start,
        s.min,
        s.max,
        s.cache,
        if s.cycle { "\n    CYCLE" } else { "" }
    );
    if let Some(by) = &s.owned_by {
        out.push_str(&format!(
            "\nALTER SEQUENCE {full}\n    OWNED BY {}.{};\n",
            qualified(&s.schema, &by.table),
            quote_ident(&by.column)
        ));
    }
    out.push_str(&format!(
        "\nALTER SEQUENCE {full}\n    OWNER TO {};\n",
        quote_ident(&s.owner)
    ));
    out.push_str(&comment_line(&format!("SEQUENCE {full}"), &s.comment));
    out.push_str(&grants(
        &format!("SEQUENCE {full}"),
        &SEQUENCE_PRIVILEGES,
        &[],
        &s.owner,
        &s.privileges,
    ));
    out
}

/// The `CREATE OR REPLACE FUNCTION|PROCEDURE` script (`pg_get_functiondef`), with its owner,
/// comment and grants. An aggregate has no definition and gets a comment that says so.
pub fn function_ddl(f: &PgFunction) -> String {
    let word = if f.is_procedure() {
        "PROCEDURE"
    } else {
        "FUNCTION"
    };
    let target = format!(
        "{word} {}({})",
        qualified(&f.schema, &f.name),
        f.identity_arguments
    );
    let mut out = format!(
        "-- {}: {}.{}({})\n\n-- DROP {target};\n\n",
        if f.is_procedure() {
            "PROCEDURE"
        } else {
            "FUNCTION"
        },
        f.schema,
        f.name,
        f.identity_arguments
    );
    if f.definition.trim().is_empty() {
        out.push_str("-- An aggregate or a window function has no CREATE text here.\n");
    } else {
        out.push_str(f.definition.trim_end().trim_end_matches(';'));
        out.push_str(";\n");
    }
    out.push_str(&format!(
        "\nALTER {target}\n    OWNER TO {};\n",
        quote_ident(&f.owner)
    ));
    out.push_str(&comment_line(&target, &f.comment));
    out.push_str(&grants(
        &target,
        &FUNCTION_PRIVILEGES,
        &FUNCTION_PRIVILEGES,
        &f.owner,
        &f.privileges,
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::super::change::{render, render_batch, validate_batch};
    use super::*;
    use PgChange::*;

    fn sql(c: &PgChange) -> String {
        let out = render(c, Render::Run).unwrap();
        assert_eq!(out.len(), 1);
        out.into_iter().next().unwrap()
    }

    fn err(c: &PgChange) -> String {
        render(c, Render::Run).unwrap_err()
    }

    fn t(name: &str) -> TableTarget {
        TableTarget {
            schema: "public".into(),
            name: name.into(),
        }
    }

    fn f() -> FunctionTarget {
        FunctionTarget {
            schema: "public".into(),
            name: "add".into(),
            args: "a integer, b integer".into(),
            procedure: false,
        }
    }

    #[test]
    fn database_changes() {
        assert_eq!(
            sql(&CreateDatabase {
                name: "Shop".into(),
                options: CreateDatabaseOptions {
                    owner: Some("app".into()),
                    template: Some("template0".into()),
                    encoding: Some("UTF8".into()),
                    locale_provider: Some("ICU".into()),
                    locale: Some("en-US".into()),
                    connection_limit: Some(5),
                    ..Default::default()
                }
            }),
            "CREATE DATABASE \"Shop\" WITH OWNER = app TEMPLATE = template0 ENCODING = 'UTF8' \
             LOCALE_PROVIDER = icu LOCALE = 'en-US' CONNECTION LIMIT = 5"
        );
        assert_eq!(
            sql(&DropDatabase {
                name: "old".into(),
                force: true
            }),
            "DROP DATABASE old WITH (FORCE)"
        );
        assert_eq!(
            sql(&RenameDatabase {
                from: "a".into(),
                to: "b".into()
            }),
            "ALTER DATABASE a RENAME TO b"
        );
        assert_eq!(
            sql(&SetDatabaseOptions {
                name: "a".into(),
                options: DatabaseOptions {
                    connection_limit: Some(-1),
                    is_template: Some(false),
                    allow_connections: Some(true),
                }
            }),
            "ALTER DATABASE a WITH ALLOW_CONNECTIONS true CONNECTION LIMIT -1 IS_TEMPLATE false"
        );
        assert!(
            err(&SetDatabaseOptions {
                name: "a".into(),
                options: DatabaseOptions::default()
            })
            .contains("nothing")
        );
        assert_eq!(
            sql(&SetDatabaseTablespace {
                name: "a".into(),
                tablespace: "fast".into()
            }),
            "ALTER DATABASE a SET TABLESPACE fast"
        );
        assert_eq!(
            sql(&SetDatabaseComment {
                name: "a".into(),
                comment: Some("it's".into())
            }),
            "COMMENT ON DATABASE a IS 'it''s'"
        );
        assert!(
            err(&CreateDatabase {
                name: "a".into(),
                options: CreateDatabaseOptions {
                    encoding: Some("UTF8'; DROP".into()),
                    ..Default::default()
                }
            })
            .contains("encoding")
        );
    }

    #[test]
    fn schema_changes() {
        assert_eq!(
            sql(&CreateSchema {
                name: "Sales".into(),
                owner: Some("app".into())
            }),
            "CREATE SCHEMA \"Sales\" AUTHORIZATION app"
        );
        assert_eq!(
            sql(&RenameSchema {
                from: "a".into(),
                to: "b".into()
            }),
            "ALTER SCHEMA a RENAME TO b"
        );
        assert_eq!(
            sql(&DropSchema {
                name: "a".into(),
                cascade: true
            }),
            "DROP SCHEMA a CASCADE"
        );
        assert_eq!(
            sql(&SetSchemaComment {
                name: "a".into(),
                comment: None
            }),
            "COMMENT ON SCHEMA a IS NULL"
        );
    }

    #[test]
    fn view_changes() {
        assert_eq!(
            sql(&ReplaceView {
                view: t("v"),
                definition: " SELECT 1 AS one;\n".into(),
                options: vec!["check_option=LOCAL".into(), "security_barrier=true".into()],
            }),
            "CREATE OR REPLACE VIEW public.v WITH (check_option=local, security_barrier=true) AS\nSELECT 1 AS one"
        );
        assert!(
            err(&ReplaceView {
                view: t("v"),
                definition: "SELECT 1; DROP TABLE x".into(),
                options: vec![],
            })
            .contains(";")
        );
        assert!(
            err(&ReplaceView {
                view: t("v"),
                definition: "SELECT 1".into(),
                options: vec!["fillfactor=10".into()],
            })
            .contains("unknown option")
        );
        assert_eq!(
            sql(&SetViewOption {
                view: t("v"),
                name: "security_invoker".into(),
                value: Some("on".into())
            }),
            "ALTER VIEW public.v SET (security_invoker=on)"
        );
        assert_eq!(
            sql(&SetViewOption {
                view: t("v"),
                name: "check_option".into(),
                value: None
            }),
            "ALTER VIEW public.v RESET (check_option)"
        );
        assert_eq!(
            sql(&RenameView {
                view: t("mv"),
                materialized: true,
                to: "mv2".into()
            }),
            "ALTER MATERIALIZED VIEW public.mv RENAME TO mv2"
        );
        assert_eq!(
            sql(&SetViewComment {
                view: t("v"),
                materialized: false,
                comment: Some("x".into())
            }),
            "COMMENT ON VIEW public.v IS 'x'"
        );
        assert_eq!(
            sql(&RefreshMaterializedView {
                view: t("mv"),
                concurrently: true,
                with_data: true
            }),
            "REFRESH MATERIALIZED VIEW CONCURRENTLY public.mv"
        );
        assert!(
            err(&RefreshMaterializedView {
                view: t("mv"),
                concurrently: true,
                with_data: false
            })
            .contains("CONCURRENTLY")
        );
    }

    #[test]
    fn sequence_changes() {
        assert_eq!(
            sql(&AlterSequence {
                sequence: t("s"),
                options: SequenceOptions {
                    data_type: Some("int8".into()),
                    increment: Some(2),
                    min: Some(None),
                    max: Some(Some(100)),
                    restart: Some(Some(5)),
                    cache: Some(10),
                    cycle: Some(true),
                    owned_by: Some(Some(OwnedBy {
                        table: "orders".into(),
                        column: "id".into()
                    })),
                    ..Default::default()
                }
            }),
            "ALTER SEQUENCE public.s AS bigint INCREMENT BY 2 NO MINVALUE MAXVALUE 100 \
             RESTART WITH 5 CACHE 10 CYCLE OWNED BY public.orders.id"
        );
        assert!(
            err(&AlterSequence {
                sequence: t("s"),
                options: SequenceOptions {
                    data_type: Some("text".into()),
                    ..Default::default()
                }
            })
            .contains("smallint")
        );
        assert!(
            err(&AlterSequence {
                sequence: t("s"),
                options: SequenceOptions {
                    increment: Some(0),
                    ..Default::default()
                }
            })
            .contains("zero")
        );
        assert_eq!(
            sql(&SetSequenceValue {
                sequence: t("S"),
                value: 42,
                is_called: false
            }),
            "SELECT setval('public.\"S\"', 42, false)"
        );
        assert_eq!(
            sql(&SetSequenceOwner {
                sequence: t("s"),
                owner: "app".into()
            }),
            "ALTER SEQUENCE public.s OWNER TO app"
        );
    }

    #[test]
    fn function_changes() {
        assert_eq!(
            sql(&RenameFunction {
                function: f(),
                to: "plus".into()
            }),
            "ALTER FUNCTION public.add(a integer, b integer) RENAME TO plus"
        );
        let mut p = f();
        p.procedure = true;
        p.args = String::new();
        assert_eq!(
            sql(&SetFunctionComment {
                function: p.clone(),
                comment: Some("c".into())
            }),
            "COMMENT ON PROCEDURE public.add() IS 'c'"
        );
        let body = "CREATE OR REPLACE FUNCTION public.add(a integer, b integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$SELECT a + b; -- two; statements$function$\n;";
        assert_eq!(
            sql(&ReplaceFunction {
                function: f(),
                definition: body.into()
            }),
            body.trim_end_matches(";").trim_end()
        );
        assert!(
            err(&ReplaceFunction {
                function: f(),
                definition: "CREATE OR REPLACE PROCEDURE public.add() LANGUAGE sql AS $$ $$".into()
            })
            .contains("not a CREATE OR REPLACE FUNCTION")
        );
        assert!(
            err(&ReplaceFunction {
                function: f(),
                definition: "CREATE OR REPLACE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql; DROP TABLE t".into()
            })
            .contains(";")
        );
        assert!(
            err(&SetFunctionOwner {
                function: FunctionTarget {
                    args: "int); DROP TABLE t; --".into(),
                    ..f()
                },
                owner: "x".into()
            })
            .contains("function arguments")
        );
    }

    #[test]
    fn one_statement_refuses_what_it_cannot_end() {
        let ok = |t: &str| one_statement("x", t).is_ok();
        assert!(ok("SELECT 'a;b', \"c;d\", $$e;f$$, $t$ $$ ; $t$"));
        assert!(ok("SELECT a$b FROM t"));
        assert!(!ok("SELECT E'a\\'; DROP TABLE t; --'"));
        assert!(!ok("SELECT 'a\\'; DROP TABLE t; --'"));
        assert!(!ok("SELECT $1"));
        assert!(!ok("SELECT $$ unclosed"));
        assert!(!ok("SELECT 1 /* c */"));
        assert!(!ok("BEGIN ATOMIC SELECT 1; END"));
        assert!(!ok(";"));
    }

    #[test]
    fn grants_follow_the_kind() {
        assert_eq!(
            sql(&GrantOn {
                object: GrantTarget::Database {
                    name: "shop".into()
                },
                grantee: "public".into(),
                privileges: vec!["connect".into(), "temp".into()],
                with_grant: false
            }),
            "GRANT CONNECT, TEMPORARY ON DATABASE shop TO PUBLIC"
        );
        assert_eq!(
            sql(&RevokeOn {
                object: GrantTarget::Function(f()),
                grantee: "app".into(),
                privileges: vec!["EXECUTE".into()],
            }),
            "REVOKE EXECUTE ON FUNCTION public.add(a integer, b integer) FROM app"
        );
        assert_eq!(
            sql(&GrantOn {
                object: GrantTarget::Sequence(t("s")),
                grantee: "app".into(),
                privileges: vec!["ALL".into()],
                with_grant: true
            }),
            "GRANT ALL PRIVILEGES ON SEQUENCE public.s TO app WITH GRANT OPTION"
        );
        assert!(
            err(&GrantOn {
                object: GrantTarget::Schema { name: "s".into() },
                grantee: "app".into(),
                privileges: vec!["SELECT".into()],
                with_grant: false
            })
            .contains("does not apply")
        );
    }

    #[test]
    fn gates_name_the_release() {
        let v12 = PgVersion(120010);
        assert!(
            gate(
                &DropDatabase {
                    name: "a".into(),
                    force: true
                },
                v12
            )
            .unwrap_err()
            .contains("13")
        );
        assert!(
            gate(
                &SetViewOption {
                    view: t("v"),
                    name: "security_invoker".into(),
                    value: Some("on".into())
                },
                PgVersion(140000)
            )
            .is_err()
        );
        assert!(
            gate(
                &SetViewOption {
                    view: t("v"),
                    name: "security_barrier".into(),
                    value: Some("on".into())
                },
                PgVersion(140000)
            )
            .is_ok()
        );
        let proc = SetFunctionOwner {
            function: FunctionTarget {
                procedure: true,
                ..f()
            },
            owner: "x".into(),
        };
        assert!(gate(&proc, PgVersion(100000)).is_err());
        assert!(gate(&proc, PgVersion(110000)).is_ok());
        let create = CreateDatabase {
            name: "a".into(),
            options: CreateDatabaseOptions {
                locale_provider: Some("builtin".into()),
                ..Default::default()
            },
        };
        assert!(gate(&create, PgVersion(160000)).unwrap_err().contains("17"));
        assert_eq!(
            gate_batch(&[proc.clone(), proc], PgVersion(100000))
                .unwrap_err()
                .0,
            0
        );
    }

    #[test]
    fn database_create_and_drop_run_alone() {
        let create = CreateDatabase {
            name: "a".into(),
            options: CreateDatabaseOptions::default(),
        };
        let comment = SetDatabaseComment {
            name: "a".into(),
            comment: None,
        };
        assert!(validate_batch(&[create.clone()]).is_ok());
        assert!(render_batch(&[create, comment.clone()], Render::Run).is_err());
        let moved = SetDatabaseTablespace {
            name: "a".into(),
            tablespace: "t".into(),
        };
        assert!(validate_batch(&[moved, comment]).is_err());
    }

    #[test]
    fn a_busy_database_points_to_the_activity_panel() {
        let rename = RenameDatabase {
            from: "a".into(),
            to: "b".into(),
        };
        let hint = failure_hint(&rename, "database \"a\" is being accessed by other users");
        assert!(hint.unwrap().contains("Activity panel"));
        assert!(failure_hint(&rename, "permission denied").is_none());
        assert_eq!(maintenance_database("postgres"), "template1");
        assert_eq!(maintenance_database("shop"), "postgres");
    }

    #[test]
    fn ddl_scripts() {
        let p = |grantee: &str, privs: &[&str]| PgPrivilege {
            grantee: grantee.into(),
            grantor: "pg".into(),
            privileges: privs.iter().map(|s| s.to_string()).collect(),
            grantable: Vec::new(),
        };
        let d = PgDatabase {
            name: "shop".into(),
            owner: "app".into(),
            encoding: "UTF8".into(),
            collate: "C".into(),
            ctype: "C".into(),
            locale_provider: Some("libc".into()),
            tablespace: "pg_default".into(),
            connection_limit: -1,
            allow_connections: true,
            comment: Some("Shop".into()),
            privileges: vec![
                p("app", &DATABASE_PRIVILEGES),
                p("PUBLIC", &["CONNECT", "TEMPORARY"]),
            ],
            ..Default::default()
        };
        let ddl = database_ddl(&d);
        assert!(ddl.contains("CREATE DATABASE shop\n    WITH\n    OWNER = app"));
        assert!(ddl.contains("IS_TEMPLATE = false;"));
        assert!(ddl.contains("COMMENT ON DATABASE shop\n    IS 'Shop';"));
        assert!(ddl.contains("GRANT CONNECT, TEMPORARY ON DATABASE shop TO PUBLIC;"));
        assert!(!ddl.contains("TO app;"));

        let s = PgSchema {
            name: "sales".into(),
            owner: "app".into(),
            ..Default::default()
        };
        assert!(
            schema_ddl(&s).contains("CREATE SCHEMA IF NOT EXISTS sales\n    AUTHORIZATION app;")
        );

        let q = PgSequence {
            schema: "public".into(),
            name: "s".into(),
            owner: "app".into(),
            data_type: "bigint".into(),
            start: 1,
            increment: 1,
            min: 1,
            max: i64::MAX,
            cache: 1,
            cycle: true,
            owned_by: Some(OwnedBy {
                table: "t".into(),
                column: "id".into(),
            }),
            ..Default::default()
        };
        let ddl = sequence_ddl(&q);
        assert!(ddl.contains("AS bigint\n    INCREMENT 1"));
        assert!(ddl.contains("CYCLE;"));
        assert!(ddl.contains("OWNED BY public.t.id;"));

        let func = PgFunction {
            schema: "public".into(),
            name: "add".into(),
            kind: 'f',
            identity_arguments: "integer, integer".into(),
            definition: "CREATE OR REPLACE FUNCTION public.add(integer, integer)\n RETURNS integer\nAS $$select 1$$\n".into(),
            owner: "app".into(),
            privileges: vec![p("PUBLIC", &["EXECUTE"])],
            ..Default::default()
        };
        let ddl = function_ddl(&func);
        assert!(ddl.contains("select 1$$;\n"));
        assert!(ddl.contains("ALTER FUNCTION public.add(integer, integer)\n    OWNER TO app;"));
        assert!(ddl.contains("GRANT EXECUTE ON FUNCTION public.add(integer, integer) TO PUBLIC;"));
    }
}
