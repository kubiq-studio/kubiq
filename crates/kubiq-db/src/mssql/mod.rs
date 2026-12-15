//! SQL Server advanced mode — the engine-specific model and the pure builders.
//!
//! This half has no driver dependency: the catalog reads that fill these types live on the SQL
//! Server driver (`driver/mssql/props.rs`, `driver/mssql/principals.rs`). The builders here are
//! pure and are tested without a server, like [`crate::pg`]. The fields follow SQL Server's own
//! catalog, not the PostgreSQL shape.
//!
//! Every statement names its database: a three-part name where the statement takes one, else
//! `EXEC [db].sys.sp_executesql N'…'`. Nothing here emits `USE`.

pub mod change;
pub mod ddl;
pub mod plan;
pub mod version;

pub use version::MsServer;

use serde::{Deserialize, Serialize};

/// Everything the table editor's property tabs show for one SQL Server table, read in one round.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableProps {
    pub general: MsTableGeneral,
    pub columns: Vec<MsColumn>,
    pub constraints: Vec<MsConstraint>,
    pub indexes: Vec<MsIndex>,
    pub permissions: Vec<MsPermission>,
    /// The statistics objects of the table (`sys.stats`).
    pub statistics: Vec<MsStatistic>,
    /// Label/value rows of the Statistics tab: rows and space (`sys.partitions`,
    /// `sys.allocation_units`).
    pub usage: Vec<MsStat>,
    /// The scripted DDL ([`ddl::render_table`]).
    pub ddl: String,
}

/// The General tab.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MsTableGeneral {
    pub database: String,
    pub schema: String,
    pub name: String,
    /// The explicit owner (`sys.objects.principal_id`). `None` is the schema's owner.
    pub owner: Option<String>,
    /// The owner of the table's schema, which owns the table when `owner` is `None`.
    pub schema_owner: String,
    /// The filegroup of the heap or clustered index. `None` when it is a partition scheme.
    pub filegroup: Option<String>,
    /// The partition scheme of the heap or clustered index.
    pub partition_scheme: Option<String>,
    /// The partitioning column, with a partition scheme.
    pub partition_column: Option<String>,
    /// The filegroup of the LOB data (`TEXTIMAGE_ON`), when it differs from `filegroup`.
    pub lob_filegroup: Option<String>,
    /// The data compression of the first partition (`NONE`, `ROW`, `PAGE`, `COLUMNSTORE`, …).
    pub compression: Option<String>,
    /// `MS_Description`.
    pub comment: Option<String>,
    /// `sys.tables.temporal_type`: 0 not temporal, 1 history table, 2 system-versioned.
    pub temporal_type: u8,
    /// The history table of a system-versioned table, qualified and quoted.
    pub history_table: Option<String>,
    /// The `PERIOD FOR SYSTEM_TIME` columns of a temporal table.
    pub period: Option<(String, String)>,
    pub memory_optimized: bool,
    /// `SCHEMA_AND_DATA` or `SCHEMA_ONLY`, for a memory-optimized table.
    pub durability: Option<String>,
    /// `TABLE`, `AUTO` or `DISABLE`.
    pub lock_escalation: String,
    /// A graph node table (`AS NODE`).
    pub is_node: bool,
    /// A graph edge table (`AS EDGE`).
    pub is_edge: bool,
    pub created: String,
    pub modified: String,
    /// Every database principal that can own a table, for the Owner choice.
    pub principals: Vec<String>,
    /// Every filegroup of the database, for the Filegroup choice.
    pub filegroups: Vec<String>,
}

/// An identity column's seed and increment, as the server's text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsIdentity {
    pub seed: String,
    pub increment: String,
    pub not_for_replication: bool,
}

/// One column, in `column_id` order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MsColumn {
    pub name: String,
    /// The type with its arguments (`nvarchar(40)`, `decimal(10,2)`), or the alias type's name,
    /// schema-qualified when it is a user type.
    pub data_type: String,
    pub not_null: bool,
    /// The default constraint's definition (`((0))`).
    pub default: Option<String>,
    /// The default constraint's name.
    pub default_name: Option<String>,
    pub identity: Option<MsIdentity>,
    /// A computed column's definition.
    pub computed: Option<String>,
    pub persisted: bool,
    /// The column's collation, for a character column.
    pub collation: Option<String>,
    pub sparse: bool,
    pub rowguid: bool,
    /// The masking function of a masked column (`default()`, `email()`).
    pub masking: Option<String>,
    /// `ROW START` or `ROW END` for a period column of a temporal table.
    pub generated_always: Option<String>,
    pub hidden: bool,
    pub comment: Option<String>,
    pub primary_key: bool,
}

/// The kind of a constraint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MsConstraintKind {
    #[default]
    PrimaryKey,
    Unique,
    ForeignKey,
    Check,
    Default,
}

/// One constraint.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MsConstraint {
    pub name: String,
    pub kind: MsConstraintKind,
    /// The body as T-SQL: `PRIMARY KEY CLUSTERED ([id] ASC)`, `CHECK ([qty]>(0))`,
    /// `FOREIGN KEY ([c]) REFERENCES [dbo].[t] ([id]) ON DELETE CASCADE`, `DEFAULT ((0)) FOR [c]`.
    pub definition: String,
    /// `is_not_trusted = 0`. A constraint added `WITH NOCHECK` is untrusted, and the optimizer
    /// ignores it. Always true for a key or a default.
    pub trusted: bool,
    /// `is_disabled = 0` (a check or a foreign key).
    pub enabled: bool,
    pub comment: Option<String>,
}

/// One index (`sys.indexes`), heaps left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MsIndex {
    pub name: String,
    /// `type_desc`: `CLUSTERED`, `NONCLUSTERED`, `CLUSTERED COLUMNSTORE`, `NONCLUSTERED COLUMNSTORE`,
    /// `XML`, `SPATIAL`.
    pub index_type: String,
    pub unique: bool,
    pub primary: bool,
    /// A unique constraint owns it.
    pub unique_constraint: bool,
    /// The key columns, quoted, each with ` ASC` or ` DESC` (a columnstore's columns bare).
    pub key_columns: Vec<String>,
    /// The `INCLUDE` columns, quoted.
    pub included: Vec<String>,
    pub filter: Option<String>,
    pub disabled: bool,
    /// 0 is the server default.
    pub fill_factor: u8,
    pub filegroup: Option<String>,
    pub compression: Option<String>,
    /// Used pages of the index.
    pub pages: Option<i64>,
    /// `sys.dm_db_index_usage_stats`, when the login may read it.
    pub seeks: Option<i64>,
    pub scans: Option<i64>,
    pub lookups: Option<i64>,
    pub updates: Option<i64>,
    pub comment: Option<String>,
    /// The `CREATE INDEX` statement ([`ddl::render_index`]). Empty for an index a constraint
    /// owns: its DDL is the constraint's.
    pub definition: String,
    /// The `BUCKET_COUNT` of a hash index of a memory-optimized table (`sys.hash_indexes`).
    #[serde(default)]
    pub bucket_count: Option<i64>,
}

impl MsIndex {
    /// A primary key or unique constraint owns the index.
    pub fn constraint(&self) -> bool {
        self.primary || self.unique_constraint
    }
}

/// The three states of a permission. No row is no permission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MsGrantState {
    #[default]
    Grant,
    GrantWithGrant,
    Deny,
}

impl MsGrantState {
    /// `sys.database_permissions.state`: `G`, `W` or `D` (`R`, revoke, is never stored).
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "G" => Some(Self::Grant),
            "W" => Some(Self::GrantWithGrant),
            "D" => Some(Self::Deny),
            _ => None,
        }
    }
}

/// One permission on the table or one of its columns (`sys.database_permissions`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsPermission {
    pub grantee: String,
    pub grantor: String,
    /// The permission keyword (`SELECT`, `VIEW DEFINITION`, …).
    pub permission: String,
    /// The column of a column permission (`minor_id <> 0`).
    pub column: Option<String>,
    pub state: MsGrantState,
}

/// The permissions of a table that the Permissions grid offers, in the order it draws them.
pub const TABLE_PERMISSIONS: [&str; 10] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "REFERENCES",
    "ALTER",
    "CONTROL",
    "TAKE OWNERSHIP",
    "VIEW DEFINITION",
    "VIEW CHANGE TRACKING",
];

/// The table permissions that can name columns.
pub const COLUMN_PERMISSIONS: [&str; 3] = ["SELECT", "UPDATE", "REFERENCES"];

/// The position of a permission in [`TABLE_PERMISSIONS`]. Unknown keywords sort last.
pub fn permission_rank(keyword: &str) -> usize {
    TABLE_PERMISSIONS
        .iter()
        .position(|k| *k == keyword)
        .unwrap_or(TABLE_PERMISSIONS.len())
}

/// One statistics object (`sys.stats`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsStatistic {
    pub name: String,
    /// The columns, in key order.
    pub columns: Vec<String>,
    pub auto_created: bool,
    pub user_created: bool,
    pub no_recompute: bool,
    pub filter: Option<String>,
    /// `STATS_DATE`.
    pub last_updated: Option<String>,
    /// `sys.dm_db_stats_properties`, when the login may read it.
    pub rows: Option<i64>,
    pub modifications: Option<i64>,
}

/// One label/value row of the Statistics tab.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsStat {
    pub label: String,
    pub value: String,
}

// ── Principals ──────────────────────────────────────────────────────────

/// The Logins and Users panels: the server's logins and roles, and one database's users and
/// roles.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MsPrincipals {
    pub logins: Vec<MsLogin>,
    pub server_roles: Vec<MsServerRole>,
    /// The database the users and roles belong to.
    pub database: String,
    pub users: Vec<MsUser>,
    pub database_roles: Vec<MsDatabaseRole>,
    /// The server's logins and server roles were not read: Azure SQL Database shows a user
    /// database only the session's own login, and manages logins in `master`
    /// ([`MsServer::has_server_principals`]). `logins` and `server_roles` are then empty, and the
    /// interface says why.
    #[serde(default)]
    pub logins_hidden: bool,
}

/// The kind of a login (`sys.server_principals.type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MsLoginType {
    /// `S`.
    #[default]
    Sql,
    /// `U`.
    WindowsUser,
    /// `G`.
    WindowsGroup,
    /// `E`, a Microsoft Entra user.
    ExternalUser,
    /// `X`, a Microsoft Entra group.
    ExternalGroup,
    /// `C`.
    Certificate,
    /// `K`.
    AsymmetricKey,
}

impl MsLoginType {
    pub fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "S" => Self::Sql,
            "U" => Self::WindowsUser,
            "G" => Self::WindowsGroup,
            "E" => Self::ExternalUser,
            "X" => Self::ExternalGroup,
            "C" => Self::Certificate,
            "K" => Self::AsymmetricKey,
            _ => return None,
        })
    }
}

/// One login.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsLogin {
    pub name: String,
    pub login_type: MsLoginType,
    /// The SID as hex (`0x…`).
    pub sid: String,
    pub disabled: bool,
    pub default_database: Option<String>,
    pub default_language: Option<String>,
    /// `CHECK_POLICY`, for a SQL login.
    pub policy_checked: Option<bool>,
    /// `CHECK_EXPIRATION`, for a SQL login.
    pub expiration_checked: Option<bool>,
    pub created: String,
    pub modified: String,
    /// The server roles the login is a member of.
    pub server_roles: Vec<String>,
    /// A login the server made (`##MS_…##`, `NT SERVICE\…`, `NT AUTHORITY\…`).
    pub builtin: bool,
}

/// One server role.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsServerRole {
    pub name: String,
    /// A fixed role (`sysadmin`, `##MS_…##`).
    pub fixed: bool,
    pub members: Vec<String>,
}

/// How a database user authenticates (`sys.database_principals.authentication_type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MsAuthType {
    /// 0: no login (`WITHOUT LOGIN`, a role, `guest`).
    #[default]
    None,
    /// 1: mapped to a SQL login by SID.
    Instance,
    /// 2: a contained database user with a password.
    Database,
    /// 3: Windows.
    Windows,
    /// 4: Microsoft Entra ID.
    External,
}

impl MsAuthType {
    pub fn from_code(code: &str) -> Self {
        match code {
            "1" => Self::Instance,
            "2" => Self::Database,
            "3" => Self::Windows,
            "4" => Self::External,
            _ => Self::None,
        }
    }
}

/// One database user.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsUser {
    pub name: String,
    /// `sys.database_principals.type`: `S` SQL user, `U` Windows user, `G` Windows group, `E`
    /// external user, `X` external group, `C` certificate, `K` asymmetric key.
    pub user_type: String,
    pub auth: MsAuthType,
    /// The login with the user's SID.
    pub login: Option<String>,
    pub sid: String,
    pub default_schema: Option<String>,
    /// The database roles the user is a member of.
    pub roles: Vec<String>,
    /// An instance-authenticated user whose SID has no login: the state after a restore on
    /// another server. The fix is `ALTER USER u WITH LOGIN = l`. Only `true` when
    /// [`MsUser::orphan_known`].
    pub orphaned: bool,
    /// Whether `orphaned` is known. The session sees every login only with `VIEW ANY
    /// DEFINITION` or `ALTER ANY LOGIN`, and never on Azure SQL Database: without that, a SID
    /// with no visible login proves nothing, `orphaned` is `false` and this is `false`.
    #[serde(default)]
    pub orphan_known: bool,
    /// `dbo`, `guest`, `sys` or `INFORMATION_SCHEMA`.
    pub builtin: bool,
    pub created: String,
    pub modified: String,
}

/// One database role, fixed, user-defined or application.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsDatabaseRole {
    pub name: String,
    /// `db_owner`, `db_datareader`, … and `public`.
    pub fixed: bool,
    /// An application role (type `A`). Listed, not edited.
    pub app_role: bool,
    pub owner: Option<String>,
    pub members: Vec<String>,
}

/// The users a [`MsPrincipals::users`] list knows to be orphaned ([`MsUser::orphan_known`]).
pub fn orphaned_users(p: &MsPrincipals) -> impl Iterator<Item = &MsUser> {
    p.users.iter().filter(|u| u.orphan_known && u.orphaned)
}

// ── Quoting ────────────────────────────────────────────────────────────

/// `[name]`, with `]` doubled. SQL Server quotes every name the same way, so this always
/// brackets.
pub fn quote_ident(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// `N'text'`, with `'` doubled.
pub fn quote_literal(text: &str) -> String {
    format!("N'{}'", text.replace('\'', "''"))
}

/// `[db].[schema].[name]`, or `[schema].[name]` when `db` is `None` or empty.
pub fn qualified(db: Option<&str>, schema: &str, name: &str) -> String {
    match db.filter(|d| !d.is_empty()) {
        Some(db) => format!(
            "{}.{}.{}",
            quote_ident(db),
            quote_ident(schema),
            quote_ident(name)
        ),
        None => format!("{}.{}", quote_ident(schema), quote_ident(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_ident("orders"), "[orders]");
        assert_eq!(quote_ident("a]b"), "[a]]b]");
        assert_eq!(quote_ident("a[b"), "[a[b]");
        assert_eq!(quote_literal("it's"), "N'it''s'");
        assert_eq!(quote_literal(""), "N''");
        assert_eq!(qualified(Some("db"), "dbo", "t"), "[db].[dbo].[t]");
        assert_eq!(qualified(Some(""), "dbo", "t"), "[dbo].[t]");
        assert_eq!(qualified(None, "s]", "t"), "[s]]].[t]");
    }

    #[test]
    fn codes() {
        assert_eq!(
            MsGrantState::from_code("W"),
            Some(MsGrantState::GrantWithGrant)
        );
        assert_eq!(MsGrantState::from_code("R"), None);
        assert_eq!(
            MsLoginType::from_code("X"),
            Some(MsLoginType::ExternalGroup)
        );
        assert_eq!(MsLoginType::from_code("R"), None);
        assert_eq!(MsAuthType::from_code("1"), MsAuthType::Instance);
        assert_eq!(MsAuthType::from_code(""), MsAuthType::None);
        assert!(permission_rank("SELECT") < permission_rank("CONTROL"));
        assert_eq!(permission_rank("EXECUTE"), TABLE_PERMISSIONS.len());
    }

    #[test]
    fn orphans_are_listed() {
        let p = MsPrincipals {
            users: vec![
                MsUser {
                    name: "a".into(),
                    orphaned: true,
                    orphan_known: true,
                    ..Default::default()
                },
                MsUser {
                    name: "b".into(),
                    orphan_known: true,
                    ..Default::default()
                },
                // unknown: not listed
                MsUser {
                    name: "c".into(),
                    orphaned: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            orphaned_users(&p)
                .map(|u| u.name.as_str())
                .collect::<Vec<_>>(),
            ["a"]
        );
    }
}
