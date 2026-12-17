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
    TABLE_PRIVILEGES_17, table_privileges,
};
use super::change::{
    PgChange, Render, TableTarget, comment_text, fragment, grantee_name, ident, nonempty,
    plain_name, tbl,
};
use super::ddl::{comment_safe, grant_lines};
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
// One value per open editor, so boxing the function would only touch every consumer.
#[allow(clippy::large_enum_variant)]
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
            PgObject::View(v) => table_privileges(v.general.maintain),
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
    /// The sequence belongs to the identity of the [`Self::owned_by`] column (`GENERATED …
    /// AS IDENTITY`), not to a plain `OWNED BY`.
    #[serde(default)]
    pub identity: bool,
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
    /// An aggregate's `pg_aggregate` row (PostgreSQL 9.6 and later). `None` for any other kind.
    #[serde(default)]
    pub aggregate: Option<PgAggregate>,
}

/// An aggregate's own facts (`pg_aggregate`), as [`function_ddl`] writes its `CREATE AGGREGATE`.
/// A function is named as `regproc` prints it: qualified when its schema is not on the search
/// path. A modify flag is `r` read-only, `s` shareable, `w` read-write (PostgreSQL 11).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgAggregate {
    /// `n` normal, `o` ordered-set, `h` hypothetical-set.
    pub kind: char,
    pub sfunc: String,
    pub stype: String,
    /// `0` is the server's estimate.
    pub sspace: i32,
    pub finalfunc: Option<String>,
    pub finalfunc_extra: bool,
    pub finalfunc_modify: Option<char>,
    pub combinefunc: Option<String>,
    pub serialfunc: Option<String>,
    pub deserialfunc: Option<String>,
    pub initcond: Option<String>,
    pub msfunc: Option<String>,
    pub minvfunc: Option<String>,
    pub mstype: Option<String>,
    pub msspace: i32,
    pub mfinalfunc: Option<String>,
    pub mfinalfunc_extra: bool,
    pub mfinalfunc_modify: Option<char>,
    pub minitcond: Option<String>,
    /// The sort operator of a `min`/`max`-like aggregate, as `regoper` prints it.
    pub sortop: Option<String>,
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
    /// `ICU_RULES` (PostgreSQL 16): tailoring rules of an `icu` provider.
    #[serde(default)]
    pub icu_rules: Option<String>,
    /// `STRATEGY` (PostgreSQL 15): `wal_log` or `file_copy`.
    #[serde(default)]
    pub strategy: Option<String>,
    /// `OID` (PostgreSQL 15): the new database's object identifier.
    #[serde(default)]
    pub oid: Option<u32>,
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

/// What a [`PgChange::ReplaceMaterializedView`] makes again after its drop, as the properties
/// read it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatviewKeep {
    /// What the view holds that the rebuild cannot keep (`TableGeneral::rebuild_loses`). The
    /// change is refused while it is not empty.
    #[serde(default)]
    pub lost: Vec<String>,
    /// `None` is the database default.
    pub tablespace: Option<String>,
    /// `reloptions`, as `key=value`.
    pub options: Vec<String>,
    /// `WITH DATA`: the view was populated.
    pub with_data: bool,
    /// Each index as `pg_get_indexdef` gives it: one `CREATE [UNIQUE] INDEX` statement.
    pub indexes: Vec<String>,
    pub owner: String,
    pub comment: Option<String>,
    pub grants: Vec<KeptGrant>,
    /// The server has `MAINTAIN` (`TableGeneral::maintain`). The owner's default grant holds it
    /// there.
    #[serde(default)]
    pub maintain: bool,
}

/// One grantee's privileges on a materialized view, as [`MatviewKeep`] keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptGrant {
    /// The role, or `PUBLIC`.
    pub grantee: String,
    pub privileges: Vec<String>,
    /// The subset of `privileges` held with the grant option.
    pub grantable: Vec<String>,
}

// ── The gates ───────────────────────────────────────────────────────

/// `DROP DATABASE … WITH (FORCE)`.
pub const DROP_DATABASE_FORCE: PgVersion = PgVersion::major(13);
/// `LOCALE_PROVIDER` of `CREATE DATABASE`.
pub const LOCALE_PROVIDER: PgVersion = PgVersion::major(15);
/// The `builtin` locale provider.
pub const BUILTIN_PROVIDER: PgVersion = PgVersion::major(17);
/// `STRATEGY` and `OID` of `CREATE DATABASE`.
pub const CREATE_DATABASE_STRATEGY: PgVersion = PgVersion::major(15);
/// `ICU_RULES` of `CREATE DATABASE`.
pub const ICU_RULES: PgVersion = PgVersion::major(16);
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
            let provider = options
                .locale_provider
                .as_deref()
                .map(|p| p.trim().to_ascii_lowercase());
            need(provider.is_some(), "LOCALE_PROVIDER", LOCALE_PROVIDER)?;
            need(
                provider.as_deref() == Some("builtin"),
                "The builtin locale provider",
                BUILTIN_PROVIDER,
            )?;
            need(
                options.strategy.is_some(),
                "STRATEGY",
                CREATE_DATABASE_STRATEGY,
            )?;
            need(options.oid.is_some(), "OID", CREATE_DATABASE_STRATEGY)?;
            need(options.icu_rules.is_some(), "ICU_RULES", ICU_RULES)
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
    if matches!(change, PgChange::ReplaceMaterializedView { .. }) && message.contains("depend on") {
        return Some(
            "Other objects depend on the materialized view, so it cannot be dropped and made \
             again. Change them first, or edit the query in a SQL tab.",
        );
    }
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
            "Other sessions are connected to the database, Kubiq's own included. End them with \
             Terminate the sessions or in the Activity panel, then apply again.",
        )
    } else if message.contains("current database") || message.contains("currently open database") {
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

/// The database a database-level batch can run in when `tried` is missing or refuses the
/// connection: `template1` in place of `postgres`. `None` when the batch acts on `template1`
/// itself, or creates a database from it (a session on the template blocks the copy).
pub fn fallback_database(changes: &[PgChange], tried: &str) -> Option<&'static str> {
    if tried != "postgres" {
        return None;
    }
    let blocked = changes.iter().any(|c| match c {
        PgChange::CreateDatabase { options, .. } => {
            options.template.as_deref().is_none_or(|t| t != "template0")
        }
        other => database_of(other) == Some("template1"),
    });
    (!blocked).then_some("template1")
}

/// The database a database-level change acts on: the one it creates, renames, drops, alters,
/// comments or grants on. `None` for any other change.
pub fn database_of(change: &PgChange) -> Option<&str> {
    match change {
        PgChange::CreateDatabase { name, .. }
        | PgChange::DropDatabase { name, .. }
        | PgChange::RenameDatabase { from: name, .. }
        | PgChange::SetDatabaseOwner { name, .. }
        | PgChange::SetDatabaseOptions { name, .. }
        | PgChange::SetDatabaseTablespace { name, .. }
        | PgChange::SetDatabaseComment { name, .. }
        | PgChange::GrantOn {
            object: GrantTarget::Database { name },
            ..
        }
        | PgChange::RevokeOn {
            object: GrantTarget::Database { name },
            ..
        } => Some(name),
        _ => None,
    }
}

/// The database a batch with no database named runs in: the [`maintenance_database`] of its
/// first database-level change, as the object panel runs it. `None`: the batch holds no
/// database-level change.
pub fn batch_database(changes: &[PgChange]) -> Option<&'static str> {
    changes
        .iter()
        .find_map(database_of)
        .map(maintenance_database)
}

/// The database a change can run only outside: the one it renames, moves or drops. Its pooled
/// session must close first, or the server refuses the change.
pub fn database_left(change: &PgChange) -> Option<&str> {
    match change {
        PgChange::DropDatabase { name, .. }
        | PgChange::RenameDatabase { from: name, .. }
        | PgChange::SetDatabaseTablespace { name, .. } => Some(name),
        _ => None,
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
        ReplaceMaterializedView {
            view,
            definition,
            keep,
        } => replace_matview(view, definition, keep),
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
            let text = one_routine_statement("function definition", definition)?;
            same_routine(function, &text)?;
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
    if let Some(rules) = &o.icu_rules {
        parts.push(format!(
            "ICU_RULES = {}",
            quote_literal(&nonempty("ICU rules", rules)?)
        ));
    }
    if let Some(strategy) = &o.strategy {
        let s = strategy.trim().to_ascii_lowercase();
        if !matches!(s.as_str(), "wal_log" | "file_copy") {
            return Err(format!(
                "strategy: {strategy:?} is not wal_log or file_copy"
            ));
        }
        parts.push(format!("STRATEGY = {s}"));
    }
    if let Some(oid) = o.oid {
        if oid < 16384 {
            return Err(format!(
                "OID: {oid} is below 16384, the first one a user object takes"
            ));
        }
        parts.push(format!("OID = {oid}"));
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
    let v = if key == "check_option" {
        matches!(v.as_str(), "local" | "cascaded").then_some(v)
    } else {
        pg_bool(&v).map(|on| on.to_string())
    };
    let Some(v) = v else {
        return Err(format!("view option {key}: bad value {value:?}"));
    };
    Ok(format!("{key}={v}"))
}

/// The statements of [`PgChange::ReplaceMaterializedView`]: drop, create, then the indexes, the
/// owner, the comment and the grants of `keep`.
fn replace_matview(
    view: &TableTarget,
    definition: &str,
    keep: &MatviewKeep,
) -> Result<Vec<String>, String> {
    let name = tbl(view)?;
    if !keep.lost.is_empty() {
        return Err(format!(
            "The materialized view has {}, and a drop and a new CREATE do not keep them. Edit \
             the query in a SQL tab, and make them again there.",
            keep.lost.join(", ")
        ));
    }
    let mut create = format!("CREATE MATERIALIZED VIEW {name}");
    if !keep.options.is_empty() {
        let simple = |s: &str, extra: &[char]| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(&c))
        };
        let items = keep
            .options
            .iter()
            .map(|o| match o.split_once('=') {
                Some((k, v)) if simple(k.trim(), &['.']) && simple(v.trim(), &['.', '-']) => {
                    Ok(format!("{}={}", k.trim(), v.trim()))
                }
                _ => Err(format!("materialized view option: {o:?} is not key=value")),
            })
            .collect::<Result<Vec<_>, String>>()?;
        create.push_str(&format!(" WITH ({})", items.join(", ")));
    }
    if let Some(ts) = &keep.tablespace {
        create.push_str(&format!(" TABLESPACE {}", ident("tablespace", ts)?));
    }
    let body = one_statement("materialized view definition", definition)?;
    create.push_str(&format!(
        " AS\n{body}\nWITH {}DATA",
        if keep.with_data { "" } else { "NO " }
    ));
    let mut out = vec![format!("DROP MATERIALIZED VIEW {name}"), create];
    for index in &keep.indexes {
        let text = one_statement("index definition", index)?;
        let head = text.trim_start().to_ascii_uppercase();
        if !(head.starts_with("CREATE INDEX ") || head.starts_with("CREATE UNIQUE INDEX ")) {
            return Err(format!(
                "index definition: not a CREATE INDEX statement: {text}"
            ));
        }
        out.push(text);
    }
    out.push(format!(
        "ALTER MATERIALIZED VIEW {name} OWNER TO {}",
        ident("owner", &keep.owner)?
    ));
    if keep.comment.is_some() {
        out.push(format!(
            "COMMENT ON MATERIALIZED VIEW {name} IS {}",
            comment_text(&keep.comment)
        ));
    }
    for g in &keep.grants {
        if let Some(p) = g
            .privileges
            .iter()
            .chain(&g.grantable)
            .find(|p| !TABLE_PRIVILEGES_17.contains(&p.as_str()))
        {
            return Err(format!(
                "privileges: {p:?} does not apply to a materialized view"
            ));
        }
        let held = PgPrivilege {
            // `grant_lines` quotes the name itself, and reads the listed `PUBLIC` as the keyword.
            grantee: nonempty("grantee", &g.grantee)?,
            grantor: String::new(),
            privileges: g.privileges.clone(),
            grantable: g.grantable.clone(),
        };
        out.extend(
            grant_lines(
                &format!("TABLE {name}"),
                table_privileges(keep.maintain),
                &keep.owner,
                &held,
            )
            .into_iter()
            .map(|line| line.trim_end_matches(';').to_string()),
        );
    }
    Ok(out)
}

/// A boolean as the server reads one: `true`, `false`, `on`, `off`, `1`, `0`, and any prefix of
/// `true`, `false`, `yes` or `no` (`t`, `f`, `y`, `n`), in any case. `None` is not a boolean.
pub fn pg_bool(text: &str) -> Option<bool> {
    let v = text.trim().to_ascii_lowercase();
    match v.as_str() {
        "" => None,
        "1" | "on" => Some(true),
        "0" | "of" | "off" => Some(false),
        _ if "true".starts_with(&v) || "yes".starts_with(&v) => Some(true),
        _ if "false".starts_with(&v) || "no".starts_with(&v) => Some(false),
        _ => None,
    }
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
        plain_arguments(&fragment("function arguments", &f.args)?)
    };
    Ok(format!(
        "{word} {}({args})",
        qualified(
            &nonempty("schema", &f.schema)?,
            &nonempty("function name", &f.name)?
        )
    ))
}

/// An argument list as `ALTER FUNCTION` and `GRANT … ON FUNCTION` take it. An ordered-set
/// aggregate's identity arguments carry `ORDER BY` (`double precision ORDER BY integer`), which
/// only the `AGGREGATE` forms read: here the direct and the aggregated arguments join with a
/// comma. A hypothetical-set aggregate's `VARIADIC "any" ORDER BY VARIADIC "any"` is one argument.
fn plain_arguments(args: &str) -> String {
    let chars: Vec<char> = args.chars().collect();
    let mut quoted = false;
    let mut at = None;
    for (i, c) in chars.iter().enumerate() {
        if *c == '"' {
            quoted = !quoted;
        }
        let word_edge = i == 0 || chars[i - 1].is_whitespace() || chars[i - 1] == ',';
        if !quoted && word_edge {
            let rest: String = chars[i..].iter().take(9).collect();
            if rest.eq_ignore_ascii_case("order by ") {
                at = Some(i);
                break;
            }
        }
    }
    let Some(at) = at else {
        return args.to_string();
    };
    let direct: String = chars[..at].iter().collect();
    let aggregated: String = chars[at + 9..].iter().collect();
    let (direct, aggregated) = (direct.trim(), aggregated.trim());
    let variadic = |s: &str| {
        s.get(..9)
            .is_some_and(|w| w.eq_ignore_ascii_case("variadic "))
    };
    if direct.is_empty() || (variadic(direct) && direct.eq_ignore_ascii_case(aggregated)) {
        aggregated.to_string()
    } else {
        format!("{direct}, {aggregated}")
    }
}

/// Refuse a `CREATE OR REPLACE` text that does not replace `f`. A text with another schema, name
/// or identity arguments creates another routine or another overload, and leaves `f` as it is.
/// The schema must be written out. The comparison ignores the case of unquoted words, the white
/// space, an `IN` mode, the argument defaults, for a function the `OUT` arguments, and the
/// spelling of a built-in type ([`canonical_types`]: `int` is `integer`). A type the check does
/// not know is compared as it is written.
fn same_routine(f: &FunctionTarget, text: &str) -> Result<(), String> {
    let word = if f.procedure { "PROCEDURE" } else { "FUNCTION" };
    let c: Vec<char> = text.chars().collect();
    let mut i = 0;
    let head: Vec<String> = (0..4)
        .map(|_| match token(&c, &mut i) {
            Some(Token::Word(w)) => w.to_ascii_uppercase(),
            _ => String::new(),
        })
        .collect();
    if head != ["CREATE", "OR", "REPLACE", word] {
        return Err(format!(
            "function definition: not a CREATE OR REPLACE {word} statement"
        ));
    }
    let other = || {
        Err(format!(
            "function definition: the statement must keep the schema, the name and the \
             arguments of {}.{}({}). To create another {}, use a SQL tab.",
            f.schema,
            f.name,
            f.args,
            word.to_ascii_lowercase()
        ))
    };
    let name = |t: Option<Token>| match t {
        Some(Token::Word(w)) => Some(w),
        Some(Token::Quoted(q)) => Some(q),
        _ => None,
    };
    let schema = name(token(&c, &mut i));
    let dot = token(&c, &mut i);
    let routine = name(token(&c, &mut i));
    let open = token(&c, &mut i);
    if schema.as_deref() != Some(f.schema.as_str())
        || dot != Some(Token::Punct('.'))
        || routine.as_deref() != Some(f.name.as_str())
        || open != Some(Token::Punct('('))
    {
        return other();
    }
    // the argument list, up to its `)`
    let mut args = Vec::new();
    let mut depth = 0;
    loop {
        match token(&c, &mut i) {
            None => return other(),
            Some(Token::Punct(')')) if depth == 0 => break,
            Some(t) => {
                match t {
                    Token::Punct('(' | '[') => depth += 1,
                    Token::Punct(')' | ']') => depth -= 1,
                    _ => {}
                }
                args.push(t);
            }
        }
    }
    let mut j = 0;
    let target: Vec<char> = f.args.chars().collect();
    let target = std::iter::from_fn(|| token(&target, &mut j)).collect::<Vec<_>>();
    if identity(&args, f.procedure) != identity(&target, f.procedure) {
        return other();
    }
    Ok(())
}

/// One token of a routine's head, for [`same_routine`]. A word is in lower case, a quoted
/// identifier as it is written inside its quotes, a literal with its quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Quoted(String),
    Literal(String),
    Punct(char),
}

/// The token at `i`, past white space. `None` at the end or at an unbalanced quote.
fn token(c: &[char], i: &mut usize) -> Option<Token> {
    while c.get(*i).is_some_and(|c| c.is_whitespace()) {
        *i += 1;
    }
    let first = *c.get(*i)?;
    let word_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || !c.is_ascii();
    if first == '"' || first == '\'' {
        let mut out = String::new();
        *i += 1;
        loop {
            match c.get(*i) {
                None => return None,
                Some(&q) if q == first && c.get(*i + 1) == Some(&first) => {
                    out.push(q);
                    *i += 2;
                }
                Some(&q) if q == first => {
                    *i += 1;
                    return Some(if first == '"' {
                        Token::Quoted(out)
                    } else {
                        Token::Literal(out)
                    });
                }
                Some(&ch) => {
                    out.push(ch);
                    *i += 1;
                }
            }
        }
    }
    if word_char(first) {
        let start = *i;
        while c.get(*i).is_some_and(|c| word_char(*c)) {
            *i += 1;
        }
        let w: String = c[start..*i].iter().collect();
        return Some(Token::Word(w.to_ascii_lowercase()));
    }
    *i += 1;
    Some(Token::Punct(first))
}

/// The identity arguments of an argument list's tokens: one token list for each argument,
/// without its `IN` mode and its default. A function's `OUT` arguments are left out, as
/// `pg_get_function_identity_arguments` leaves them out.
fn identity(tokens: &[Token], procedure: bool) -> Vec<Vec<Token>> {
    let mut out: Vec<Vec<Token>> = vec![Vec::new()];
    let mut depth = 0;
    for t in tokens {
        match t {
            Token::Punct('(' | '[') => depth += 1,
            Token::Punct(')' | ']') => depth -= 1,
            Token::Punct(',') if depth == 0 => {
                out.push(Vec::new());
                continue;
            }
            _ => {}
        }
        out.last_mut().expect("never empty").push(t.clone());
    }
    let is = |t: Option<&Token>, w: &str| matches!(t, Some(Token::Word(x)) if x == w);
    out.into_iter()
        .map(|mut arg| {
            let cut = arg
                .iter()
                .position(|t| *t == Token::Punct('=') || is(Some(t), "default"))
                .unwrap_or(arg.len());
            arg.truncate(cut);
            if is(arg.first(), "in") && arg.len() > 1 {
                arg.remove(0);
            }
            canonical_types(arg)
        })
        .filter(|arg| !arg.is_empty() && (procedure || !is(arg.first(), "out")))
        .collect()
}

/// An argument's tokens with every type in the server's own spelling, as
/// `pg_get_function_identity_arguments` writes it: `int` and `int4` are `integer`, `varchar` is
/// `character varying`, a bare `timestamp` is `timestamp without time zone`, and so on. A
/// `pg_catalog.` prefix and a type modifier (`(10)`) go: the server keeps neither. Only `float(p)`
/// reads its modifier first: it is `real` up to 24 and `double precision` above. Both sides of
/// the comparison pass here, so an argument named like a type compares the same way.
fn canonical_types(arg: Vec<Token>) -> Vec<Token> {
    let word = |t: Option<&Token>, w: &str| matches!(t, Some(Token::Word(x)) if x == w);
    let mut out: Vec<Token> = Vec::new();
    let mut k = 0;
    while k < arg.len() {
        // `pg_catalog.`
        if word(arg.get(k), "pg_catalog") && arg.get(k + 1) == Some(&Token::Punct('.')) {
            k += 2;
            continue;
        }
        // a type modifier: `(` numbers and commas `)`
        if arg[k] == Token::Punct('(') {
            let close = arg[k + 1..]
                .iter()
                .position(|t| *t == Token::Punct(')'))
                .map(|p| k + 1 + p);
            let numeric = |t: &Token| match t {
                Token::Word(w) => w.chars().all(|c| c.is_ascii_digit()),
                Token::Punct(',') => true,
                _ => false,
            };
            if let Some(close) = close
                && close > k + 1
                && arg[k + 1..close].iter().all(numeric)
            {
                k = close + 1;
                continue;
            }
        }
        // `with time zone` / `without time zone`, as it is
        if (word(arg.get(k), "with") || word(arg.get(k), "without"))
            && word(arg.get(k + 1), "time")
            && word(arg.get(k + 2), "zone")
        {
            out.extend_from_slice(&arg[k..k + 3]);
            k += 3;
            continue;
        }
        // a modifier after the type: `float(p)` decides the type, and `timestamp(3)` still reads
        // its `with time zone` after it
        let modifier: Option<u32> = match (arg.get(k + 1), arg.get(k + 2), arg.get(k + 3)) {
            (Some(Token::Punct('(')), Some(Token::Word(p)), Some(Token::Punct(')'))) => {
                p.parse().ok()
            }
            _ => None,
        };
        let after = if modifier.is_some() { k + 4 } else { k + 1 };
        let zone = word(arg.get(after), "with") || word(arg.get(after), "without");
        let spelled: Option<&[&str]> = match &arg[k] {
            Token::Word(w) => match w.as_str() {
                "int" | "int4" => Some(&["integer"]),
                "int2" => Some(&["smallint"]),
                "int8" => Some(&["bigint"]),
                "bool" => Some(&["boolean"]),
                "float4" => Some(&["real"]),
                // `float(1)` to `float(24)` is `real`, `float(25)` to `float(53)` and a bare
                // `float` are `double precision`
                "float" if modifier.is_some_and(|p| p <= 24) => Some(&["real"]),
                "float8" | "float" => Some(&["double", "precision"]),
                "varchar" => Some(&["character", "varying"]),
                "char" | "bpchar" => Some(&["character"]),
                "decimal" => Some(&["numeric"]),
                "timestamptz" => Some(&["timestamp", "with", "time", "zone"]),
                "timetz" => Some(&["time", "with", "time", "zone"]),
                "timestamp" if !zone => Some(&["timestamp", "without", "time", "zone"]),
                "time" if !zone => Some(&["time", "without", "time", "zone"]),
                _ => None,
            },
            _ => None,
        };
        match spelled {
            Some(words) => out.extend(words.iter().map(|w| Token::Word((*w).to_string()))),
            None => out.push(arg[k].clone()),
        }
        k += 1;
    }
    out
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
/// literal, and a `$` that starts no dollar quote. A `BEGIN ATOMIC … END` body (a SQL-standard
/// function body) is refused here: [`one_routine_statement`] takes it.
pub fn one_statement(field: &str, text: &str) -> Result<String, String> {
    scan_statement(field, text, false)
}

/// [`one_statement`] for a whole `CREATE OR REPLACE FUNCTION|PROCEDURE`: a `BEGIN ATOMIC … END`
/// body may hold a `;` after each of its statements. The scan finds its `END` as psql does, by
/// counting each `CASE … END` inside it.
pub fn one_routine_statement(field: &str, text: &str) -> Result<String, String> {
    scan_statement(field, text, true)
}

fn scan_statement(field: &str, text: &str, atomic_body: bool) -> Result<String, String> {
    let mut text = text.trim();
    while let Some(t) = text.strip_suffix(';') {
        text = t.trim_end();
    }
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    let chars: Vec<char> = text.chars().collect();
    let ident_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || !c.is_ascii();
    let word_char = |c: char| c.is_alphanumeric() || c == '_' || !c.is_ascii();
    let mut i = 0;
    // the index just past the last dollar quote
    let mut quoted_until = 0;
    // the open `BEGIN ATOMIC` and `CASE` blocks; 0 outside a `BEGIN ATOMIC` body
    let mut atomic = 0usize;
    // the word just before, with only white space after it
    let mut last_word: Option<String> = None;
    // the `END` that closes the `BEGIN ATOMIC` body was read: only white space may follow
    let mut atomic_closed = false;
    while i < chars.len() {
        let c = chars[i];
        let prev = i.checked_sub(1).map(|p| chars[p]);
        if atomic_closed && !c.is_whitespace() {
            return Err(format!(
                "{field}: nothing may follow the END of a BEGIN ATOMIC body"
            ));
        }
        let word_start = word_char(c)
            && !c.is_ascii_digit()
            && (i == quoted_until || !prev.is_some_and(ident_char));
        if word_start {
            let start = i;
            while chars.get(i + 1).is_some_and(|c| word_char(*c)) {
                i += 1;
            }
            let word = chars[start..=i]
                .iter()
                .collect::<String>()
                .to_ascii_lowercase();
            // `AS case` and `t.case` are a label and a column name, not a block keyword
            let label = last_word.as_deref() == Some("as") || prev == Some('.');
            if atomic > 0 && !label {
                match word.as_str() {
                    "case" => atomic += 1,
                    "end" => {
                        atomic -= 1;
                        atomic_closed = atomic == 0;
                    }
                    _ => {}
                }
            } else if atomic == 0
                && atomic_body
                && word == "atomic"
                && last_word.as_deref() == Some("begin")
            {
                atomic = 1;
            }
            last_word = Some(word);
            i += 1;
            continue;
        }
        if !c.is_whitespace() {
            last_word = None;
        }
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
            // inside an identifier; a `$` after a number or right after a dollar quote starts
            // a dollar quote, as the server reads it
            '$' if {
                let mut start = i;
                while start > quoted_until && ident_char(chars[start - 1]) {
                    start -= 1;
                }
                start < i && !chars[start].is_ascii_digit()
            } => {}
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
                quoted_until = i + 1;
            }
            ';' if atomic > 0 => {}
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
    if atomic > 0 {
        return Err(format!("{field}: a BEGIN ATOMIC body has no END"));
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

/// The `CREATE DATABASE` script, with its flags, comment and grants. It names `template0`, as
/// `pg_dump` does: the script states the encoding, the locale and the provider, and only
/// `template0` accepts values that differ from `template1`'s.
pub fn database_ddl(d: &PgDatabase) -> String {
    let name = quote_ident(&d.name);
    let mut out = format!(
        "-- Database: {}\n\n-- DROP DATABASE IF EXISTS {};\n\nCREATE DATABASE {name}\n    WITH\n    OWNER = {}\n    TEMPLATE = template0\n    ENCODING = {}\n",
        comment_safe(&d.name),
        comment_safe(&name),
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
        "-- SCHEMA: {}\n\n-- DROP SCHEMA IF EXISTS {};\n\nCREATE SCHEMA IF NOT EXISTS {name}\n    AUTHORIZATION {};\n",
        comment_safe(&s.name),
        comment_safe(&name),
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

/// The `CREATE SEQUENCE` script, with its owning column, owner, comment and grants. An identity
/// sequence gets no `OWNED BY`: a comment names the column whose identity it belongs to, since a
/// separate sequence `OWNED BY` that column is not an identity.
pub fn sequence_ddl(s: &PgSequence) -> String {
    let full = qualified(&s.schema, &s.name);
    let mut out = format!(
        "-- SEQUENCE: {}\n\n-- DROP SEQUENCE IF EXISTS {};\n\n",
        comment_safe(&format!("{}.{}", s.schema, s.name)),
        comment_safe(&full)
    );
    if let (true, Some(by)) = (s.identity, &s.owned_by) {
        out.push_str(&format!(
            "-- This sequence belongs to the identity of column {}.{}: the column's \
             GENERATED … AS IDENTITY creates it.\n\n",
            comment_safe(&qualified(&s.schema, &by.table)),
            comment_safe(&quote_ident(&by.column))
        ));
    }
    out.push_str(&format!(
        "CREATE SEQUENCE IF NOT EXISTS {full}\n    AS {}\n    INCREMENT {}\n    START {}\n    MINVALUE {}\n    MAXVALUE {}\n    CACHE {}{};\n",
        s.data_type,
        s.increment,
        s.start,
        s.min,
        s.max,
        s.cache,
        if s.cycle { "\n    CYCLE" } else { "" }
    ));
    if let (false, Some(by)) = (s.identity, &s.owned_by) {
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

/// The `CREATE AGGREGATE` statement of an aggregate, with its `;` and a line end. The identity
/// arguments carry an ordered-set aggregate's `ORDER BY`.
fn aggregate_ddl(f: &PgFunction, a: &PgAggregate) -> String {
    let modify = |m: Option<char>| match m {
        Some('r') => Some("READ_ONLY"),
        Some('s') => Some("SHAREABLE"),
        Some('w') => Some("READ_WRITE"),
        _ => None,
    };
    let mut items = vec![
        format!("SFUNC = {}", a.sfunc),
        format!("STYPE = {}", a.stype),
    ];
    if a.sspace != 0 {
        items.push(format!("SSPACE = {}", a.sspace));
    }
    if let Some(ff) = &a.finalfunc {
        items.push(format!("FINALFUNC = {ff}"));
        if a.finalfunc_extra {
            items.push("FINALFUNC_EXTRA".into());
        }
        if let Some(m) = modify(a.finalfunc_modify) {
            items.push(format!("FINALFUNC_MODIFY = {m}"));
        }
    }
    for (word, value) in [
        ("COMBINEFUNC", &a.combinefunc),
        ("SERIALFUNC", &a.serialfunc),
        ("DESERIALFUNC", &a.deserialfunc),
    ] {
        if let Some(v) = value {
            items.push(format!("{word} = {v}"));
        }
    }
    if let Some(init) = &a.initcond {
        items.push(format!("INITCOND = {}", quote_literal(init)));
    }
    if let Some(msfunc) = &a.msfunc {
        items.push(format!("MSFUNC = {msfunc}"));
        if let Some(inv) = &a.minvfunc {
            items.push(format!("MINVFUNC = {inv}"));
        }
        if let Some(mstype) = &a.mstype {
            items.push(format!("MSTYPE = {mstype}"));
        }
        if a.msspace != 0 {
            items.push(format!("MSSPACE = {}", a.msspace));
        }
        if let Some(mff) = &a.mfinalfunc {
            items.push(format!("MFINALFUNC = {mff}"));
            if a.mfinalfunc_extra {
                items.push("MFINALFUNC_EXTRA".into());
            }
            if let Some(m) = modify(a.mfinalfunc_modify) {
                items.push(format!("MFINALFUNC_MODIFY = {m}"));
            }
        }
        if let Some(init) = &a.minitcond {
            items.push(format!("MINITCOND = {}", quote_literal(init)));
        }
    }
    if let Some(op) = &a.sortop {
        items.push(format!("SORTOP = OPERATOR({op})"));
    }
    match f.parallel {
        's' => items.push("PARALLEL = SAFE".into()),
        'r' => items.push("PARALLEL = RESTRICTED".into()),
        _ => {}
    }
    if a.kind == 'h' {
        items.push("HYPOTHETICAL".into());
    }
    format!(
        "CREATE AGGREGATE {}({}) (\n    {}\n);\n",
        qualified(&f.schema, &f.name),
        f.identity_arguments,
        items.join(",\n    ")
    )
}

/// The `CREATE OR REPLACE FUNCTION|PROCEDURE` script (`pg_get_functiondef`), with its owner,
/// comment and grants. An aggregate gets its `CREATE AGGREGATE` ([`aggregate_ddl`]), or a
/// comment that says it has none when the server is older than 9.6.
pub fn function_ddl(f: &PgFunction) -> String {
    let word = match f.kind {
        'p' => "PROCEDURE",
        'a' => "AGGREGATE",
        _ => "FUNCTION",
    };
    let target = format!(
        "{word} {}({})",
        qualified(&f.schema, &f.name),
        f.identity_arguments
    );
    // GRANT has no AGGREGATE form: an aggregate's grant names it a function, with a plain
    // argument list
    let grant_target = format!(
        "{} {}({})",
        if f.kind == 'p' {
            "PROCEDURE"
        } else {
            "FUNCTION"
        },
        qualified(&f.schema, &f.name),
        plain_arguments(&f.identity_arguments)
    );
    let mut out = format!(
        "-- {word}: {}\n\n-- DROP {};\n\n",
        comment_safe(&format!(
            "{}.{}({})",
            f.schema, f.name, f.identity_arguments
        )),
        comment_safe(&target)
    );
    if let (true, Some(a)) = (f.definition.trim().is_empty(), &f.aggregate) {
        out.push_str(&aggregate_ddl(f, a));
    } else if f.definition.trim().is_empty() {
        out.push_str("-- An aggregate has no CREATE text here.\n");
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
        &grant_target,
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
    use crate::pg::acl::TABLE_PRIVILEGES;
    use crate::pg::change::Grantee;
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
        let later = CreateDatabase {
            name: "s".into(),
            options: CreateDatabaseOptions {
                icu_rules: Some("&a < b".into()),
                strategy: Some("FILE_COPY".into()),
                oid: Some(20000),
                ..Default::default()
            },
        };
        assert_eq!(
            sql(&later),
            "CREATE DATABASE s WITH ICU_RULES = '&a < b' STRATEGY = file_copy OID = 20000"
        );
        assert!(
            gate(&later, PgVersion(150000))
                .unwrap_err()
                .contains("ICU_RULES needs PostgreSQL 16")
        );
        assert!(
            gate(&later, PgVersion(140000))
                .unwrap_err()
                .contains("STRATEGY needs PostgreSQL 15")
        );
        assert!(gate(&later, PgVersion(160000)).is_ok());
        let bad = |options| {
            render(
                &CreateDatabase {
                    name: "s".into(),
                    options,
                },
                Render::Run,
            )
        };
        assert!(
            bad(CreateDatabaseOptions {
                strategy: Some("copy".into()),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            bad(CreateDatabaseOptions {
                oid: Some(100),
                ..Default::default()
            })
            .is_err()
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
    fn an_aggregate_ddl_names_its_functions() {
        let f = PgFunction {
            schema: "app".into(),
            name: "pct".into(),
            kind: 'a',
            identity_arguments: "double precision ORDER BY integer".into(),
            parallel: 's',
            owner: "app".into(),
            aggregate: Some(PgAggregate {
                kind: 'o',
                sfunc: "ordered_set_transition".into(),
                stype: "internal".into(),
                finalfunc: Some("app.pct_final".into()),
                finalfunc_extra: true,
                finalfunc_modify: Some('w'),
                initcond: Some("{}".into()),
                sortop: Some(">".into()),
                ..PgAggregate::default()
            }),
            ..PgFunction::default()
        };
        let ddl = function_ddl(&f);
        assert!(ddl.contains(
            "CREATE AGGREGATE app.pct(double precision ORDER BY integer) (\n    \
             SFUNC = ordered_set_transition,\n    STYPE = internal,\n    \
             FINALFUNC = app.pct_final,\n    FINALFUNC_EXTRA,\n    FINALFUNC_MODIFY = READ_WRITE,\n    \
             INITCOND = '{}',\n    SORTOP = OPERATOR(>),\n    PARALLEL = SAFE\n);\n"
        ), "{ddl}");
        assert!(ddl.contains("ALTER AGGREGATE app.pct("));
        // GRANT … ON FUNCTION reads no ORDER BY
        assert!(
            ddl.contains("REVOKE ALL ON FUNCTION app.pct(double precision, integer) FROM PUBLIC"),
            "{ddl}"
        );
        assert_eq!(
            plain_arguments(r#"VARIADIC "any" ORDER BY VARIADIC "any""#),
            r#"VARIADIC "any""#
        );
        assert_eq!(plain_arguments("ORDER BY anyelement"), "anyelement");
        assert_eq!(plain_arguments("a integer, b text"), "a integer, b text");
        let none = PgFunction {
            aggregate: None,
            ..f
        };
        assert!(function_ddl(&none).contains("has no CREATE text"));
    }

    #[test]
    fn a_materialized_view_query_edit_drops_and_makes_it_again() {
        let keep = MatviewKeep {
            lost: Vec::new(),
            tablespace: Some("fast".into()),
            options: vec!["fillfactor=70".into()],
            with_data: true,
            indexes: vec!["CREATE UNIQUE INDEX mv_id ON public.mv USING btree (id)".into()],
            owner: "app".into(),
            comment: Some("monthly".into()),
            grants: vec![
                KeptGrant {
                    grantee: "app".into(),
                    privileges: TABLE_PRIVILEGES.iter().map(|p| p.to_string()).collect(),
                    grantable: Vec::new(),
                },
                KeptGrant {
                    grantee: "Reader".into(),
                    privileges: vec!["SELECT".into()],
                    grantable: vec!["SELECT".into()],
                },
            ],
            maintain: false,
        };
        let change = |definition: &str, keep: MatviewKeep| ReplaceMaterializedView {
            view: t("mv"),
            definition: definition.into(),
            keep,
        };
        assert_eq!(
            render(&change("SELECT 2 AS id;", keep.clone()), Render::Run).unwrap(),
            [
                "DROP MATERIALIZED VIEW public.mv",
                "CREATE MATERIALIZED VIEW public.mv WITH (fillfactor=70) TABLESPACE fast AS\nSELECT 2 AS id\nWITH DATA",
                "CREATE UNIQUE INDEX mv_id ON public.mv USING btree (id)",
                "ALTER MATERIALIZED VIEW public.mv OWNER TO app",
                "COMMENT ON MATERIALIZED VIEW public.mv IS 'monthly'",
                "GRANT SELECT ON TABLE public.mv TO \"Reader\" WITH GRANT OPTION",
            ]
        );
        let bad = |keep: MatviewKeep| err(&change("SELECT 1", keep));
        assert!(
            bad(MatviewKeep {
                indexes: vec!["DROP TABLE t".into()],
                ..keep.clone()
            })
            .contains("CREATE INDEX")
        );
        assert!(
            bad(MatviewKeep {
                options: vec!["a=1); DROP".into()],
                ..keep.clone()
            })
            .contains("key=value")
        );
        assert!(err(&change("SELECT 1; DROP TABLE t", keep.clone())).contains(";"));
        // what the rebuild cannot keep refuses it
        let lost = bad(MatviewKeep {
            lost: vec!["column comments".into(), "extended statistics".into()],
            ..keep.clone()
        });
        assert!(
            lost.contains("has column comments, extended statistics"),
            "{lost}"
        );
        // PostgreSQL 17: the owner's default grant holds MAINTAIN, and a grantee can too
        let mut grants = keep.grants.clone();
        grants[0].privileges.push("MAINTAIN".into());
        grants[1].privileges.push("MAINTAIN".into());
        let on_17 = render(
            &change(
                "SELECT 2 AS id",
                MatviewKeep {
                    grants,
                    maintain: true,
                    ..keep.clone()
                },
            ),
            Render::Run,
        )
        .unwrap();
        assert!(
            on_17.contains(&"GRANT MAINTAIN ON TABLE public.mv TO \"Reader\"".to_string()),
            "{on_17:?}"
        );
        assert!(
            !on_17
                .iter()
                .any(|l| l.starts_with("GRANT") && l.ends_with("TO app")),
            "{on_17:?}"
        );
        let mut grants = keep.grants.clone();
        grants[1].privileges = vec!["USAGE".into()];
        assert!(bad(MatviewKeep { grants, ..keep }).contains("USAGE"));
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
            "ALTER VIEW public.v SET (security_invoker=true)"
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
    fn a_function_definition_must_replace_the_same_function() {
        let ok = |target: FunctionTarget, head: &str| {
            render(
                &ReplaceFunction {
                    function: target,
                    definition: format!("{head}\n RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$"),
                },
                Render::Run,
            )
            .is_ok()
        };
        // the same function: case, white space, an IN mode and a default do not matter
        assert!(ok(
            f(),
            "CREATE OR REPLACE FUNCTION public.add(a integer, b integer)"
        ));
        assert!(ok(
            f(),
            "create or replace function PUBLIC . \"add\" ( IN a INTEGER, b integer DEFAULT 2 )"
        ));
        assert!(ok(
            f(),
            "CREATE OR REPLACE FUNCTION public.add(a integer, b integer = 2, OUT c integer)"
        ));
        // another overload, another name, another schema, or no schema
        assert!(!ok(f(), "CREATE OR REPLACE FUNCTION public.add(a integer)"));
        assert!(!ok(
            f(),
            "CREATE OR REPLACE FUNCTION public.add(a bigint, b integer)"
        ));
        assert!(!ok(
            f(),
            "CREATE OR REPLACE FUNCTION public.plus(a integer, b integer)"
        ));
        assert!(!ok(
            f(),
            "CREATE OR REPLACE FUNCTION other.add(a integer, b integer)"
        ));
        assert!(!ok(
            f(),
            "CREATE OR REPLACE FUNCTION add(a integer, b integer)"
        ));
        assert!(!ok(
            f(),
            "CREATE OR REPLACE FUNCTION \"Public\".add(a integer, b integer)"
        ));
        // a quoted name keeps its case
        let quoted = FunctionTarget {
            schema: "S".into(),
            name: "My Fn".into(),
            args: "x numeric(10,2)".into(),
            procedure: false,
        };
        assert!(ok(
            quoted.clone(),
            "CREATE OR REPLACE FUNCTION \"S\".\"My Fn\"(x numeric(10, 2))"
        ));
        assert!(!ok(
            quoted,
            "CREATE OR REPLACE FUNCTION s.\"My Fn\"(x numeric(10, 2))"
        ));
        // a procedure keeps its OUT arguments
        let p = FunctionTarget {
            args: "a integer, OUT b integer".into(),
            procedure: true,
            ..f()
        };
        let proc_ok = |head: &str| {
            render(
                &ReplaceFunction {
                    function: p.clone(),
                    definition: format!("{head} LANGUAGE sql AS $$ SELECT 1 $$"),
                },
                Render::Run,
            )
            .is_ok()
        };
        assert!(proc_ok(
            "CREATE OR REPLACE PROCEDURE public.add(a integer, OUT b integer)"
        ));
        assert!(!proc_ok(
            "CREATE OR REPLACE PROCEDURE public.add(a integer)"
        ));
        // a type spelled another way is the same type
        assert!(ok(
            f(),
            "CREATE OR REPLACE FUNCTION public.add(a int, b pg_catalog.int4)"
        ));
        let many = FunctionTarget {
            args: "a character varying, b timestamp without time zone, c time with time zone, \
                   d double precision, e boolean[], f numeric"
                .into(),
            ..f()
        };
        assert!(ok(
            many.clone(),
            "CREATE OR REPLACE FUNCTION public.add(a varchar(20), b timestamp, c timetz, \
             d float8, e bool[], f decimal(10, 2))"
        ));
        assert!(!ok(
            many,
            "CREATE OR REPLACE FUNCTION public.add(a text, b timestamptz, c timetz, \
             d float8, e bool[], f decimal)"
        ));
        // `float(p)` is `real` up to 24; a modifier keeps the `with time zone` after it
        let typed = FunctionTarget {
            args: "a real, b double precision, c timestamp with time zone".into(),
            ..f()
        };
        assert!(ok(
            typed.clone(),
            "CREATE OR REPLACE FUNCTION public.add(a float(10), b float(53), \
             c timestamp(3) with time zone)"
        ));
        assert!(!ok(
            typed,
            "CREATE OR REPLACE FUNCTION public.add(a float(25), b float, c timestamp(3))"
        ));
    }

    #[test]
    fn view_options_take_every_boolean_spelling() {
        for (spelled, on) in [
            ("1", true),
            ("yes", true),
            ("t", true),
            ("ON", true),
            ("0", false),
            ("no", false),
            ("f", false),
            ("off", false),
        ] {
            assert_eq!(pg_bool(spelled), Some(on), "{spelled}");
            assert_eq!(
                view_option("security_barrier", Some(spelled)),
                Ok(format!("security_barrier={on}"))
            );
        }
        assert_eq!(pg_bool("o"), None);
        assert_eq!(pg_bool("maybe"), None);
        assert_eq!(
            sql(&ReplaceView {
                view: t("v"),
                definition: "SELECT 1".into(),
                options: vec!["security_barrier=1".into(), "check_option=local".into()],
            }),
            "CREATE OR REPLACE VIEW public.v WITH (security_barrier=true, check_option=local) AS\nSELECT 1"
        );
    }

    #[test]
    fn a_name_cannot_end_a_ddl_comment() {
        let evil = "x\nDROP TABLE t; --";
        let schema = schema_ddl(&PgSchema {
            name: evil.into(),
            owner: "o".into(),
            ..PgSchema::default()
        });
        let database = database_ddl(&PgDatabase {
            name: evil.into(),
            owner: "o".into(),
            ..PgDatabase::default()
        });
        let sequence = sequence_ddl(&PgSequence {
            schema: evil.into(),
            name: "s\r\u{1b}".into(),
            ..PgSequence::default()
        });
        let function = function_ddl(&PgFunction {
            schema: "public".into(),
            name: evil.into(),
            ..PgFunction::default()
        });
        for ddl in [schema, database, sequence, function] {
            // the header is two comment lines, each one line long
            let head: Vec<&str> = ddl.split('\n').take(4).collect();
            assert!(
                head[0].starts_with("-- ")
                    && head[1].is_empty()
                    && head[2].starts_with("-- DROP ")
                    && head[3].is_empty(),
                "a name broke out of a comment:\n{ddl}"
            );
            for line in ddl.split('\n').filter(|l| l.starts_with("--")) {
                assert!(!line.contains('\r') && !line.contains('\u{1b}'), "{line:?}");
            }
        }
        assert!(super::super::ddl::comment_safe("a\nb\r\u{1b}").contains("a\\nb\\r\\u{1b}"));
    }

    #[test]
    fn an_identity_sequence_names_its_column_instead_of_owned_by() {
        let mut s = PgSequence {
            schema: "public".into(),
            name: "t_id_seq".into(),
            owner: "o".into(),
            data_type: "integer".into(),
            owned_by: Some(OwnedBy {
                table: "t".into(),
                column: "id".into(),
            }),
            identity: true,
            ..PgSequence::default()
        };
        let ddl = sequence_ddl(&s);
        assert!(ddl.contains("-- This sequence belongs to the identity of column public.t.id"));
        assert!(!ddl.contains("OWNED BY"));
        s.identity = false;
        assert!(sequence_ddl(&s).contains("OWNED BY public.t.id"));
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
        // a routine's BEGIN ATOMIC body holds `;`, and a CASE … END inside it
        let routine = |t: &str| one_routine_statement("x", t);
        let body = "CREATE OR REPLACE FUNCTION s.f(a integer)\n RETURNS integer\n LANGUAGE sql\n\
                    BEGIN ATOMIC\n SELECT CASE WHEN a > 0 THEN 1 ELSE 0 END;\n SELECT 'end;';\nEND";
        assert_eq!(routine(&format!("{body};")).unwrap(), body);
        assert!(
            routine("CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1;").is_err()
        );
        assert!(routine(&format!("{body}; DROP TABLE t")).is_err());
        assert!(routine("SELECT 1; SELECT 2").is_err());
        assert!(routine("SELECT begin_atomic; SELECT 2").is_err());
        // `AS case` and `t.case` are a label and a column: they open no block, so the body ends
        // at its first `END`, and the smuggled statement after it is refused
        let head = "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC";
        let smuggled = format!("{head} SELECT 1 AS case; END; DROP TABLE zz; END");
        assert!(
            routine(&smuggled)
                .unwrap_err()
                .contains("nothing may follow")
        );
        let column = format!("{head} SELECT t.case FROM t; END; DROP TABLE zz; END");
        assert!(routine(&column).is_err());
        assert!(routine(&format!("{head} SELECT 1 AS case; END")).is_ok());
        assert!(routine(&format!("{head} SELECT 1; END BEGIN ATOMIC SELECT 2; END")).is_err());
        // a `$` right after a dollar quote or a number starts a dollar quote, as the server reads it
        assert!(ok("SELECT $$a$$$$b$$"));
        assert!(!ok("SELECT $$x$$$$'$$; DROP TABLE t; --'"));
        assert!(!ok("SELECT 1$$'$$; DROP TABLE t; --'"));
    }

    #[test]
    fn grants_follow_the_kind() {
        assert_eq!(
            sql(&GrantOn {
                object: GrantTarget::Database {
                    name: "shop".into()
                },
                grantee: Grantee::Public,
                privileges: vec!["connect".into(), "temp".into()],
                with_grant: false
            }),
            "GRANT CONNECT, TEMPORARY ON DATABASE shop TO PUBLIC"
        );
        assert_eq!(
            sql(&RevokeOn {
                object: GrantTarget::Function(f()),
                grantee: Grantee::Role("app".into()),
                privileges: vec!["EXECUTE".into()],
            }),
            "REVOKE EXECUTE ON FUNCTION public.add(a integer, b integer) FROM app"
        );
        assert_eq!(
            sql(&GrantOn {
                object: GrantTarget::Sequence(t("s")),
                grantee: Grantee::Role("app".into()),
                privileges: vec!["ALL".into()],
                with_grant: true
            }),
            "GRANT ALL PRIVILEGES ON SEQUENCE public.s TO app WITH GRANT OPTION"
        );
        assert!(
            err(&GrantOn {
                object: GrantTarget::Schema { name: "s".into() },
                grantee: Grantee::Role("app".into()),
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
        // the provider is read as the renderer reads it
        let spelled = CreateDatabase {
            name: "a".into(),
            options: CreateDatabaseOptions {
                locale_provider: Some(" Builtin ".into()),
                ..Default::default()
            },
        };
        assert!(
            gate(&spelled, PgVersion(160000))
                .unwrap_err()
                .contains("17")
        );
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
        assert!(validate_batch(std::slice::from_ref(&create)).is_ok());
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
        let matview = ReplaceMaterializedView {
            view: t("mv"),
            definition: "SELECT 1".into(),
            keep: MatviewKeep::default(),
        };
        let refused = "cannot drop materialized view mv because other objects depend on it";
        assert!(
            failure_hint(&matview, refused)
                .unwrap()
                .contains("depend on")
        );
        assert_eq!(maintenance_database("postgres"), "template1");
        assert_eq!(maintenance_database("shop"), "postgres");
        // a batch that cannot reach postgres falls back to template1, unless it needs it free
        assert_eq!(
            fallback_database(std::slice::from_ref(&rename), "postgres"),
            Some("template1")
        );
        assert_eq!(
            fallback_database(std::slice::from_ref(&rename), "template1"),
            None
        );
        let create = |template: Option<&str>| CreateDatabase {
            name: "n".into(),
            options: CreateDatabaseOptions {
                template: template.map(String::from),
                ..Default::default()
            },
        };
        assert_eq!(fallback_database(&[create(None)], "postgres"), None);
        assert_eq!(
            fallback_database(&[create(Some("template0"))], "postgres"),
            Some("template1")
        );
        let on_template1 = SetDatabaseComment {
            name: "template1".into(),
            comment: None,
        };
        assert_eq!(fallback_database(&[on_template1], "postgres"), None);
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
