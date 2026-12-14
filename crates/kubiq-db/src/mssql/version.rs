//! The server facts every builder takes (proposal §2.3): the product major version, the engine
//! edition and the database's compatibility level, read once from `SERVERPROPERTY`.

use serde::{Deserialize, Serialize};

/// SQL Server 2017, the oldest version the advanced mode supports.
pub const MIN_MAJOR: u32 = 14;
/// SQL Server 2019: resumable `CREATE INDEX`.
pub const RESUMABLE_CREATE_INDEX: u32 = 15;

/// `SERVERPROPERTY('EngineEdition')` values.
pub const ENGINE_STANDARD: u32 = 2;
/// Enterprise, also Developer and Evaluation.
pub const ENGINE_ENTERPRISE: u32 = 3;
pub const ENGINE_EXPRESS: u32 = 4;
pub const ENGINE_AZURE_SQL_DATABASE: u32 = 5;
pub const ENGINE_AZURE_MANAGED_INSTANCE: u32 = 8;

/// The facts of one server, and of the database the session reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsServer {
    /// `ProductMajorVersion`: 14 (2017), 15 (2019), 16 (2022), 17 (2025). Azure SQL Database
    /// answers 12.
    pub major: u32,
    /// `Edition`, as text (`Developer Edition (64-bit)`).
    pub edition: String,
    /// `EngineEdition` (the `ENGINE_*` constants).
    pub engine_edition: u32,
    /// The database's `compatibility_level`, when it was read.
    pub compat: Option<u32>,
}

impl MsServer {
    /// The facts from the text of `SERVERPROPERTY('ProductMajorVersion')`,
    /// `SERVERPROPERTY('Edition')`, `SERVERPROPERTY('EngineEdition')` and the database's
    /// `compatibility_level`. `ProductMajorVersion` is `NULL` before SQL Server 2012: the major
    /// version then comes from `ProductVersion` (`11.0.2100.60`), passed as `product_version`.
    pub fn parse(
        major: Option<&str>,
        product_version: Option<&str>,
        edition: Option<&str>,
        engine_edition: Option<&str>,
        compat: Option<&str>,
    ) -> Result<Self, String> {
        let num = |t: Option<&str>| t.and_then(|t| t.trim().parse::<u32>().ok());
        let major = num(major)
            .or_else(|| num(product_version.and_then(|v| v.trim().split('.').next())))
            .ok_or_else(|| "the server did not report its version".to_string())?;
        let engine_edition = num(engine_edition)
            .ok_or_else(|| "the server did not report its engine edition".to_string())?;
        Ok(Self {
            major,
            edition: edition.unwrap_or_default().trim().to_string(),
            engine_edition,
            compat: num(compat),
        })
    }

    /// Azure SQL Database or Azure SQL Managed Instance.
    pub fn is_azure(&self) -> bool {
        matches!(
            self.engine_edition,
            ENGINE_AZURE_SQL_DATABASE | ENGINE_AZURE_MANAGED_INSTANCE
        )
    }

    /// Azure SQL Database (engine edition 5), not Managed Instance.
    pub fn is_azure_sql_database(&self) -> bool {
        self.engine_edition == ENGINE_AZURE_SQL_DATABASE
    }

    /// Whether a user database sees the server's logins and server roles and runs their DDL.
    /// Azure SQL Database does not: login DDL runs in `master` only, alone and outside a
    /// transaction, it has no `CREATE SERVER ROLE`, and `sys.server_principals` shows only the
    /// session's own login. Managed Instance has the full set.
    pub fn has_server_principals(&self) -> bool {
        !self.is_azure_sql_database()
    }

    /// Whether a statement may name another database (`[db].sys.…`, `EXEC [db].sys.…`). Azure
    /// SQL Database refuses it (Msg 40515): only the current database can be named.
    pub fn allows_cross_database(&self) -> bool {
        !self.is_azure_sql_database()
    }

    /// `ONLINE = ON` index operations: Enterprise (and Developer), or Azure.
    pub fn has_online_index(&self) -> bool {
        self.engine_edition == ENGINE_ENTERPRISE || self.is_azure()
    }

    /// Resumable `CREATE INDEX`: SQL Server 2019, or Azure.
    pub fn has_resumable_create_index(&self) -> bool {
        self.major >= RESUMABLE_CREATE_INDEX || self.is_azure()
    }
}

/// Whether the server can have the advanced mode: SQL Server 2017 or later, or Azure (whose
/// `ProductMajorVersion` does not follow the box product). Below 2017 the mode stays off.
pub fn is_advanced(server: &MsServer) -> bool {
    server.major >= MIN_MAJOR || server.is_azure()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_serverproperty() {
        let s = MsServer::parse(
            Some("16"),
            Some("16.0.4135.4"),
            Some("Developer Edition (64-bit)"),
            Some("3"),
            Some("160"),
        )
        .unwrap();
        assert_eq!(
            s,
            MsServer {
                major: 16,
                edition: "Developer Edition (64-bit)".into(),
                engine_edition: 3,
                compat: Some(160),
            }
        );
        assert!(is_advanced(&s) && s.has_online_index() && s.has_resumable_create_index());
        let old = MsServer::parse(None, Some("11.0.2100.60"), None, Some("4"), None).unwrap();
        assert_eq!(old.major, 11);
        assert_eq!(old.compat, None);
        assert!(!is_advanced(&old) && !old.has_online_index());
        assert!(MsServer::parse(None, None, None, Some("3"), None).is_err());
        assert!(MsServer::parse(Some("14"), None, None, None, None).is_err());
    }

    #[test]
    fn the_gates() {
        let at = |major, engine| MsServer {
            major,
            engine_edition: engine,
            ..Default::default()
        };
        assert!(!is_advanced(&at(13, ENGINE_ENTERPRISE)));
        assert!(is_advanced(&at(14, ENGINE_EXPRESS)));
        assert!(is_advanced(&at(12, ENGINE_AZURE_SQL_DATABASE)));
        assert!(!at(17, ENGINE_STANDARD).has_online_index());
        assert!(at(12, ENGINE_AZURE_MANAGED_INSTANCE).has_online_index());
        assert!(!at(14, ENGINE_ENTERPRISE).has_resumable_create_index());
        assert!(at(15, ENGINE_STANDARD).has_resumable_create_index());
    }

    #[test]
    fn azure_sql_database_has_no_server_principals_and_no_other_database() {
        let at = |engine| MsServer {
            major: 12,
            engine_edition: engine,
            ..Default::default()
        };
        let db = at(ENGINE_AZURE_SQL_DATABASE);
        assert!(db.is_azure_sql_database());
        assert!(!db.has_server_principals() && !db.allows_cross_database());
        // Managed Instance keeps the full set
        let mi = at(ENGINE_AZURE_MANAGED_INSTANCE);
        assert!(mi.has_server_principals() && mi.allows_cross_database());
        let box_product = at(ENGINE_ENTERPRISE);
        assert!(box_product.has_server_principals() && box_product.allows_cross_database());
    }
}
