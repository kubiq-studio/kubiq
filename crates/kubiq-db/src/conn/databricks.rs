//! `conn::databricks` — what a [`DbKind::Databricks`] config holds beyond the common fields.
//!
//! | Field | Meaning |
//! |---|---|
//! | `host` | The workspace host: `adb-123.4.azuredatabricks.net`, `xxx.cloud.databricks.com`. Required. |
//! | `port` | `443` when unset. |
//! | `database` | The default catalog. `None` lets the warehouse pick its own. |
//! | `params["http_path"]` | The warehouse HTTP path, `/sql/1.0/warehouses/<id>`. Required: its last segment is the warehouse id. |
//! | `params["schema"]` | The default schema (the JDBC URL path). Optional. |
//! | `params["auth"]` | One of [`DatabricksAuth`], `pat` when unset. |
//! | `params["connection"]` | The Kubiq connection id, for `auth = entra`. |
//! | `user` / `password` | `pat`: no user, the token is the password. `m2m`: the client id and the client secret. |
//!
//! Connection strings: `databricks://token:<pat>@<host>:443/<catalog>?http_path=…` and the JDBC
//! form `jdbc:databricks://<host>:443/default;transportMode=http;ssl=1;httpPath=…;AuthMech=3;UID=token;PWD=…`
//! (`AuthMech=11;Auth_Flow=1;OAuth2ClientId=…;OAuth2Secret=…` is `m2m`). The JDBC path is the
//! schema, and `ConnCatalog` names the catalog.

use super::{ConnectionConfig, DbKind, ParseError, norm_key};

/// The Azure resource (application id) of Azure Databricks. An Entra token for it has the scope
/// `2ff814a6-3304-4ab8-85cb-cd0e6f879c1d/.default`.
pub const AZURE_RESOURCE: &str = "2ff814a6-3304-4ab8-85cb-cd0e6f879c1d";

/// The `params` key of the warehouse HTTP path.
pub const HTTP_PATH: &str = "http_path";
/// The `params` key of the auth kind.
pub const AUTH: &str = "auth";
/// The `params` key of the Kubiq connection id (`auth = entra`).
pub const CONNECTION: &str = "connection";
/// The `params` key of the default schema.
pub const SCHEMA: &str = "schema";

/// How a Databricks connection gets its bearer token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DatabricksAuth {
    /// A personal access token: the config's password.
    #[default]
    Pat,
    /// A Microsoft Entra token from a Kubiq connection (`params["connection"]`). The host
    /// resolves it.
    Entra,
    /// Databricks OAuth machine-to-machine: a service principal's client id (`user`) and secret
    /// (`password`), exchanged at `https://<host>/oidc/v1/token`.
    M2m,
    /// The Azure CLI's signed-in account: `az account get-access-token`.
    AzureCli,
}

impl DatabricksAuth {
    pub const ALL: [DatabricksAuth; 4] = [
        DatabricksAuth::Pat,
        DatabricksAuth::Entra,
        DatabricksAuth::M2m,
        DatabricksAuth::AzureCli,
    ];

    /// The value in `params["auth"]`.
    pub fn as_str(self) -> &'static str {
        match self {
            DatabricksAuth::Pat => "pat",
            DatabricksAuth::Entra => "entra",
            DatabricksAuth::M2m => "m2m",
            DatabricksAuth::AzureCli => "azure_cli",
        }
    }

    /// The label the connection form shows.
    pub fn label(self) -> &'static str {
        match self {
            DatabricksAuth::Pat => "Personal access token",
            DatabricksAuth::Entra => "Kubiq connection (Microsoft Entra or named Azure CLI)",
            DatabricksAuth::M2m => "Service principal (OAuth M2M)",
            DatabricksAuth::AzureCli => "Azure CLI (this machine's sign-in)",
        }
    }

    /// `params["auth"]`, read: `pat` when unset, `None` when it names no known kind.
    pub fn parse(v: Option<&str>) -> Option<DatabricksAuth> {
        let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) else {
            return Some(DatabricksAuth::Pat);
        };
        Self::ALL
            .into_iter()
            .find(|a| a.as_str().eq_ignore_ascii_case(v))
    }

    /// The auth kind of `cfg`, `pat` when unset or unknown.
    pub fn of(cfg: &ConnectionConfig) -> DatabricksAuth {
        Self::parse(cfg.params.get(AUTH).map(String::as_str)).unwrap_or_default()
    }

    /// Whether the config's password field holds the secret (the token or the client secret).
    pub fn uses_password(self) -> bool {
        matches!(self, DatabricksAuth::Pat | DatabricksAuth::M2m)
    }

    /// Whether requests carry a Microsoft Entra token (from Kubiq or the Azure CLI), which only
    /// an [`AZURE_HOSTS`] workspace may receive. A PAT and an M2M token are the workspace's own.
    pub fn is_azure_token(self) -> bool {
        matches!(self, DatabricksAuth::Entra | DatabricksAuth::AzureCli)
    }
}

/// The workspace host suffixes of Azure Databricks: the public, China and US Government clouds.
/// The host comes from the shared `db.toml`, so an Entra token goes to no other host (`D291`).
pub const AZURE_HOSTS: &[&str] = &[
    "azuredatabricks.net",
    "databricks.azure.cn",
    "databricks.azure.us",
];

/// Whether `host` may receive an Entra token: an Azure Databricks workspace.
pub fn takes_azure_token(host: &str) -> bool {
    super::is_subdomain_of(host, AZURE_HOSTS)
}

/// `params["http_path"]`, trimmed, when set.
pub fn http_path(cfg: &ConnectionConfig) -> Option<&str> {
    cfg.params
        .get(HTTP_PATH)
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
}

/// The warehouse id: the last non-empty segment of an HTTP path (`/sql/1.0/warehouses/<id>`).
pub fn warehouse_id(http_path: &str) -> Option<&str> {
    http_path
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// `params["connection"]`, trimmed, when set.
pub fn connection_id(cfg: &ConnectionConfig) -> Option<&str> {
    cfg.params
        .get(CONNECTION)
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
}

/// `params["schema"]`, trimmed, when set.
pub fn default_schema(cfg: &ConnectionConfig) -> Option<&str> {
    cfg.params
        .get(SCHEMA)
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
}

/// What a Databricks config cannot do without: a host, an HTTP path with a warehouse id, a known
/// auth kind, the connection id for `entra` and the client id for `m2m`. The secret is not
/// checked here: a filed config holds none until the host restores it.
pub(super) fn validate(cfg: &ConnectionConfig) -> Result<(), ParseError> {
    if cfg.host.as_deref().is_none_or(|h| h.trim().is_empty()) {
        return Err(ParseError::Missing("workspace host"));
    }
    let path = http_path(cfg).ok_or(ParseError::Missing("HTTP path"))?;
    if warehouse_id(path).is_none() {
        return Err(ParseError::Malformed(format!(
            "`{path}` is not a warehouse HTTP path (`/sql/1.0/warehouses/<id>`)"
        )));
    }
    let auth =
        DatabricksAuth::parse(cfg.params.get(AUTH).map(String::as_str)).ok_or_else(|| {
            ParseError::Malformed(format!(
                "unknown Databricks auth `{}`",
                cfg.params.get(AUTH).map(String::as_str).unwrap_or_default()
            ))
        })?;
    match auth {
        DatabricksAuth::Entra if connection_id(cfg).is_none() => {
            Err(ParseError::Missing("Kubiq connection"))
        }
        DatabricksAuth::M2m if cfg.user.as_deref().is_none_or(|u| u.trim().is_empty()) => {
            Err(ParseError::Missing("client id"))
        }
        _ => Ok(()),
    }
}

/// Map the JDBC and URL keys a parsed Databricks string left in `params` to this module's keys.
/// `token` as the user means a personal access token: it is dropped.
pub(super) fn normalize(cfg: &mut ConnectionConfig) {
    debug_assert_eq!(cfg.kind, DbKind::Databricks);
    let mut auth_mech = None;
    let mut auth_flow = None;
    let params = std::mem::take(&mut cfg.params);
    for (key, val) in params {
        match norm_key(&key).as_str() {
            "httppath" => {
                cfg.params.insert(HTTP_PATH.into(), val);
            }
            "conncatalog" | "catalog" => cfg.database = Some(val),
            "connschema" | "schema" => {
                cfg.params.insert(SCHEMA.into(), val);
            }
            "authmech" => auth_mech = Some(val.trim().to_string()),
            "authflow" => auth_flow = Some(val.trim().to_string()),
            "oauth2clientid" => cfg.user = Some(val),
            "oauth2secret" => cfg.password = Some(val),
            "auth" => {
                cfg.params.insert(AUTH.into(), val);
            }
            "connection" => {
                cfg.params.insert(CONNECTION.into(), val);
            }
            // JDBC transport keys: always HTTPS here.
            "transportmode" => {}
            _ => {
                cfg.params.insert(key, val);
            }
        }
    }
    if auth_mech.as_deref() == Some("11") && auth_flow.as_deref() == Some("1") {
        cfg.params
            .insert(AUTH.into(), DatabricksAuth::M2m.as_str().into());
    }
    if cfg.user.as_deref() == Some("token") {
        cfg.user = None;
    }
    cfg.instance = None;
    // Always HTTPS: the TLS keys of a JDBC string say nothing here.
    cfg.ssl = super::SslMode::default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conn::parse_connection_string;

    fn base() -> ConnectionConfig {
        let mut c = ConnectionConfig::new(DbKind::Databricks);
        c.host = Some("adb-1.2.azuredatabricks.net".into());
        c.params
            .insert(HTTP_PATH.into(), "/sql/1.0/warehouses/abc123".into());
        c
    }

    #[test]
    fn warehouse_id_is_the_last_segment() {
        assert_eq!(warehouse_id("/sql/1.0/warehouses/abc123"), Some("abc123"));
        assert_eq!(warehouse_id("/sql/1.0/warehouses/abc123/"), Some("abc123"));
        assert_eq!(warehouse_id("/sql/1.0/endpoints/a-b"), Some("a-b"));
        assert_eq!(warehouse_id(""), None);
        assert_eq!(warehouse_id("/sql/1.0/warehouses/a?b"), None);
    }

    #[test]
    fn validate_needs_host_path_and_auth_facts() {
        assert_eq!(base().validate(), Ok(()));
        let mut c = base();
        c.host = None;
        assert_eq!(c.validate(), Err(ParseError::Missing("workspace host")));
        let mut c = base();
        c.params.remove(HTTP_PATH);
        assert_eq!(c.validate(), Err(ParseError::Missing("HTTP path")));
        let mut c = base();
        c.params.insert(HTTP_PATH.into(), "/".into());
        assert!(matches!(c.validate(), Err(ParseError::Malformed(_))));
        let mut c = base();
        c.params.insert(AUTH.into(), "kerberos".into());
        assert!(matches!(c.validate(), Err(ParseError::Malformed(_))));
        let mut c = base();
        c.params.insert(AUTH.into(), "entra".into());
        assert_eq!(c.validate(), Err(ParseError::Missing("Kubiq connection")));
        c.params.insert(CONNECTION.into(), "01JC".into());
        assert_eq!(c.validate(), Ok(()));
        let mut c = base();
        c.params.insert(AUTH.into(), "m2m".into());
        assert_eq!(c.validate(), Err(ParseError::Missing("client id")));
        c.user = Some("sp-id".into());
        assert_eq!(c.validate(), Ok(()));
        let mut c = base();
        c.params.insert(AUTH.into(), "azure_cli".into());
        assert_eq!(c.validate(), Ok(()));
        assert_eq!(DatabricksAuth::of(&c), DatabricksAuth::AzureCli);
    }

    #[test]
    fn parses_the_url_form() {
        let c = parse_connection_string(
            "databricks://token:dapi%2Bx@adb-1.2.azuredatabricks.net:443/main?http_path=%2Fsql%2F1.0%2Fwarehouses%2Fabc123",
        )
        .expect("parses");
        assert_eq!(c.kind, DbKind::Databricks);
        assert_eq!(c.host.as_deref(), Some("adb-1.2.azuredatabricks.net"));
        assert_eq!(c.port, Some(443));
        assert_eq!(c.database.as_deref(), Some("main"));
        assert_eq!(c.user, None);
        assert_eq!(c.password.as_deref(), Some("dapi+x"));
        assert_eq!(http_path(&c), Some("/sql/1.0/warehouses/abc123"));
        assert_eq!(DatabricksAuth::of(&c), DatabricksAuth::Pat);
        // to_url writes the token back and parses to the same config.
        let again = parse_connection_string(&c.to_url(false)).expect("round trip");
        assert_eq!(again, c);
    }

    #[test]
    fn parses_the_jdbc_form() {
        let c = parse_connection_string(
            "jdbc:databricks://xyz.cloud.databricks.com:443/default;transportMode=http;ssl=1;\
             httpPath=/sql/1.0/warehouses/w1;AuthMech=3;UID=token;PWD=dapi123;ConnCatalog=sales",
        )
        .expect("parses");
        assert_eq!(c.kind, DbKind::Databricks);
        assert_eq!(c.host.as_deref(), Some("xyz.cloud.databricks.com"));
        assert_eq!(c.port, Some(443));
        assert_eq!(c.database.as_deref(), Some("sales"));
        assert_eq!(default_schema(&c), Some("default"));
        assert_eq!(c.user, None);
        assert_eq!(c.password.as_deref(), Some("dapi123"));
        assert_eq!(http_path(&c), Some("/sql/1.0/warehouses/w1"));
        assert!(!c.params.contains_key("transportMode"));
        assert!(!c.params.contains_key("AuthMech"));

        let m2m = parse_connection_string(
            "jdbc:databricks://xyz.cloud.databricks.com:443;httpPath=/sql/1.0/warehouses/w1;\
             AuthMech=11;Auth_Flow=1;OAuth2ClientId=cid;OAuth2Secret=sec",
        )
        .expect("parses");
        assert_eq!(DatabricksAuth::of(&m2m), DatabricksAuth::M2m);
        assert_eq!(m2m.user.as_deref(), Some("cid"));
        assert_eq!(m2m.password.as_deref(), Some("sec"));
    }

    #[test]
    fn a_url_without_http_path_does_not_validate() {
        assert_eq!(
            parse_connection_string("databricks://token:x@h.cloud.databricks.com/main"),
            Err(ParseError::Missing("HTTP path"))
        );
    }
}
