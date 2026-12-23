//! `conn::cosmos` — what a [`DbKind::Cosmos`] config holds: Azure Cosmos DB for NoSQL, reached
//! over its REST API ([`crate::driver::connect_doc`]).
//!
//! | Field | Meaning |
//! |---|---|
//! | `host` | The account endpoint host: `acct.documents.azure.com`. A full `https://acct.documents.azure.com:443/` URL is accepted and normalised ([`normalize_endpoint`]). Required, except for `auth = connection_string`. |
//! | `port` | `443` when unset. The emulator uses `8081`. |
//! | `database` | The default database. Optional. |
//! | `params["auth"]` | One of [`CosmosAuth`], `key` when unset. |
//! | `params["connection"]` | The Kubiq connection id, for `auth = entra`. |
//! | `params["tenant_id"]` / `params["client_id"]` | The service principal, for `auth = service_principal`. |
//! | `password` | `key`: the account key (primary, secondary or read-only). `service_principal`: the client secret. `connection_string`: the whole connection string. |
//! | `params["emulator"]` | `true`: the local Cosmos DB emulator ([`apply_emulator_preset`]). Key auth only. |
//! | `params["trust_cert"]` | `true`: accept a self-signed certificate on a remote emulator host ([`accepts_any_cert`]). |
//!
//! Connection string: `AccountEndpoint=https://acct.documents.azure.com:443/;AccountKey=…;`
//! ([`parse`]). It parses to `auth = key` with the key as the password.

use super::{ConnectionConfig, DbKind, ParseError, norm_key};

/// The Azure resource of Cosmos DB. An Entra token for it has the scope
/// `https://cosmos.azure.com/.default`.
pub const AZURE_RESOURCE: &str = "https://cosmos.azure.com";

/// The `params` key of the auth kind.
pub const AUTH: &str = "auth";
/// The `params` key of the Kubiq connection id (`auth = entra`).
pub const CONNECTION: &str = "connection";
/// The `params` key of the service principal's tenant (`auth = service_principal`).
pub const TENANT_ID: &str = "tenant_id";
/// The `params` key of the service principal's client id (`auth = service_principal`).
pub const CLIENT_ID: &str = "client_id";
/// The `params` key of the emulator switch (`"true"`).
pub const EMULATOR: &str = "emulator";
/// The `params` key of the explicit trust of a remote emulator's certificate (`"true"`).
pub const TRUST_CERT: &str = "trust_cert";

/// The host of the local emulator.
pub const EMULATOR_HOST: &str = "localhost";
/// The port of the local emulator.
pub const EMULATOR_PORT: u16 = 8081;
/// The account key of the Cosmos DB emulator. Microsoft publishes it, and every emulator
/// install uses the same one: it is not a secret.
pub const EMULATOR_KEY: &str =
    "C2y6yDjf5/R+ob0N8A7Cgv30VRDJIWEHLM+4QDU5DE2nQ9nDuVTqobD4b8mGGyPMbIZnqyMsEcaGQy67XIw/Jw==";

/// How a Cosmos DB connection signs its requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CosmosAuth {
    /// An account key (the password): each request carries an HMAC-SHA256 signature.
    #[default]
    Key,
    /// A Microsoft Entra token from a Kubiq connection (`params["connection"]`). The host
    /// resolves it.
    Entra,
    /// The Azure CLI's signed-in account: `az account get-access-token`.
    AzureCli,
    /// A service principal: `params["tenant_id"]`, `params["client_id"]` and the secret
    /// (`password`), exchanged at the Microsoft identity platform.
    ServicePrincipal,
    /// A connection string (`password`) that holds the endpoint and the account key.
    ConnectionString,
}

impl CosmosAuth {
    pub const ALL: [CosmosAuth; 5] = [
        CosmosAuth::Key,
        CosmosAuth::Entra,
        CosmosAuth::AzureCli,
        CosmosAuth::ServicePrincipal,
        CosmosAuth::ConnectionString,
    ];

    /// The value in `params["auth"]`.
    pub fn as_str(self) -> &'static str {
        match self {
            CosmosAuth::Key => "key",
            CosmosAuth::Entra => "entra",
            CosmosAuth::AzureCli => "azure_cli",
            CosmosAuth::ServicePrincipal => "service_principal",
            CosmosAuth::ConnectionString => "connection_string",
        }
    }

    /// The label the connection form shows.
    pub fn label(self) -> &'static str {
        match self {
            CosmosAuth::Key => "Account key",
            CosmosAuth::Entra => "Kubiq connection (Microsoft Entra or named Azure CLI)",
            CosmosAuth::AzureCli => "Azure CLI (this machine's sign-in)",
            CosmosAuth::ServicePrincipal => "Service principal",
            CosmosAuth::ConnectionString => "Connection string",
        }
    }

    /// `params["auth"]`, read: `key` when unset, `None` when it names no known kind.
    pub fn parse(v: Option<&str>) -> Option<CosmosAuth> {
        let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) else {
            return Some(CosmosAuth::Key);
        };
        Self::ALL
            .into_iter()
            .find(|a| a.as_str().eq_ignore_ascii_case(v))
    }

    /// The auth kind of `cfg`, `key` when unset or unknown.
    pub fn of(cfg: &ConnectionConfig) -> CosmosAuth {
        Self::parse(cfg.params.get(AUTH).map(String::as_str)).unwrap_or_default()
    }

    /// Whether the config's password field holds the secret.
    pub fn uses_password(self) -> bool {
        matches!(
            self,
            CosmosAuth::Key | CosmosAuth::ServicePrincipal | CosmosAuth::ConnectionString
        )
    }

    /// Whether requests carry an Entra bearer token (not a key signature).
    pub fn is_token(self) -> bool {
        matches!(
            self,
            CosmosAuth::Entra | CosmosAuth::AzureCli | CosmosAuth::ServicePrincipal
        )
    }
}

/// The account endpoint suffixes of Cosmos DB: the public, China and US Government clouds. The
/// endpoint comes from the shared `db.toml`, so an Entra token goes to no other host (`D291`).
/// The emulator signs with its key and needs none.
pub const AZURE_HOSTS: &[&str] = &[
    "documents.azure.com",
    "documents.azure.cn",
    "documents.azure.us",
];

/// Whether `host` may receive an Entra token: a Cosmos DB account endpoint.
pub fn takes_azure_token(host: &str) -> bool {
    super::is_subdomain_of(host, AZURE_HOSTS)
}

/// A trimmed, non-empty `params[key]`.
pub fn param<'a>(cfg: &'a ConnectionConfig, key: &str) -> Option<&'a str> {
    cfg.params
        .get(key)
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
}

/// Whether `params[key]` is `true`.
fn flag(cfg: &ConnectionConfig, key: &str) -> bool {
    param(cfg, key).is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

/// Whether the config targets the Cosmos DB emulator.
pub fn is_emulator(cfg: &ConnectionConfig) -> bool {
    flag(cfg, EMULATOR)
}

/// Whether `host` is `localhost` or a loopback address (`127.0.0.0/8`, `::1`).
pub fn is_loopback(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Whether the driver accepts any server certificate for `host`. Only an emulator config does,
/// and only on a loopback host, or on another host when the person ticked "Trust the server
/// certificate" (`params["trust_cert"]`). Every other config verifies the certificate.
pub fn accepts_any_cert(cfg: &ConnectionConfig, host: &str) -> bool {
    is_emulator(cfg) && (is_loopback(host) || flag(cfg, TRUST_CERT))
}

/// Fill what an emulator config leaves empty: the host `localhost`, the port `8081`, the auth
/// `key` and the emulator's public key as the password. A connection string keeps its own
/// endpoint and key. Does nothing on a config that is not an emulator's.
pub fn apply_emulator_preset(cfg: &mut ConnectionConfig) {
    if !is_emulator(cfg) {
        return;
    }
    if CosmosAuth::of(cfg) == CosmosAuth::ConnectionString {
        return;
    }
    cfg.params
        .insert(AUTH.into(), CosmosAuth::Key.as_str().into());
    if cfg.host.as_deref().is_none_or(|h| h.trim().is_empty()) {
        cfg.host = Some(EMULATOR_HOST.into());
        if cfg.port.is_none() {
            cfg.port = Some(EMULATOR_PORT);
        }
    }
    if cfg.password.as_deref().is_none_or(str::is_empty) {
        cfg.password = Some(EMULATOR_KEY.into());
    }
}

/// An account endpoint (`acct.documents.azure.com`, `https://acct.documents.azure.com:443/`,
/// `localhost:8081`) as a host and a port. `443` and no port are both `None`. `None` when the
/// text is empty, uses `http`, or carries a path, a query or a space.
pub fn normalize_endpoint(s: &str) -> Option<(String, Option<u16>)> {
    let s = s.trim();
    let rest = match s.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        Some(_) => return None,
        None => s,
    };
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() || rest.contains(['/', '?', '#', ' ', '@']) {
        return None;
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p.parse::<u16>().ok().filter(|p| *p != 0)?)),
        None => (rest, None),
    };
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), port.filter(|p| *p != 443)))
}

/// The parts of a Cosmos DB connection string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnString {
    pub host: String,
    pub port: Option<u16>,
    pub key: String,
    pub database: Option<String>,
}

/// `AccountEndpoint=…;AccountKey=…;[Database=…;]`, keys in any case. `None` without both the
/// endpoint and the key.
pub fn parse_conn_string(s: &str) -> Option<ConnString> {
    let (mut endpoint, mut key, mut database) = (None, None, None);
    for part in s.split(';') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match norm_key(k).as_str() {
            "accountendpoint" => endpoint = Some(v),
            "accountkey" => key = Some(v),
            "database" => database = Some(v),
            _ => {}
        }
    }
    let (host, port) = normalize_endpoint(endpoint?)?;
    let key = key.filter(|k| !k.is_empty())?.to_string();
    Some(ConnString {
        host,
        port,
        key,
        database: database.filter(|d| !d.is_empty()).map(str::to_string),
    })
}

/// A Cosmos DB connection string as a config: the endpoint as the host, the key as the password,
/// `auth = key`. `None` when `s` is not one.
pub fn parse(s: &str) -> Option<ConnectionConfig> {
    let cs = parse_conn_string(s)?;
    let mut cfg = ConnectionConfig::new(DbKind::Cosmos);
    cfg.host = Some(cs.host);
    cfg.port = cs.port;
    cfg.password = Some(cs.key);
    cfg.database = cs.database;
    cfg.params
        .insert(AUTH.into(), CosmosAuth::Key.as_str().into());
    Some(cfg)
}

/// What a Cosmos DB config cannot do without: a known auth kind, an endpoint host (except for a
/// connection string, which holds one), the connection id for `entra`, and the tenant and client
/// ids for `service_principal`. The secret is not checked here: a filed config holds none until
/// the host restores it.
pub fn validate(cfg: &ConnectionConfig) -> Result<(), ParseError> {
    let raw = cfg.params.get(AUTH).map(String::as_str);
    let auth = CosmosAuth::parse(raw).ok_or_else(|| {
        ParseError::Malformed(format!(
            "unknown Cosmos DB auth `{}`",
            raw.unwrap_or_default()
        ))
    })?;
    if auth != CosmosAuth::ConnectionString {
        let host = cfg.host.as_deref().map(str::trim).filter(|h| !h.is_empty());
        // The emulator preset fills an empty endpoint.
        let host = match host {
            Some(host) => host,
            None if is_emulator(cfg) => EMULATOR_HOST,
            None => return Err(ParseError::Missing("account endpoint")),
        };
        if normalize_endpoint(host).is_none() {
            return Err(ParseError::Malformed(format!(
                "`{host}` is not an account endpoint (`acct.documents.azure.com`)"
            )));
        }
    }
    if cfg.port == Some(0) {
        return Err(ParseError::InvalidPort("0".into()));
    }
    if is_emulator(cfg) && !matches!(auth, CosmosAuth::Key | CosmosAuth::ConnectionString) {
        return Err(ParseError::Malformed(
            "the Cosmos DB emulator signs in with its account key only".into(),
        ));
    }
    match auth {
        CosmosAuth::Entra if param(cfg, CONNECTION).is_none() => {
            Err(ParseError::Missing("Kubiq connection"))
        }
        CosmosAuth::ServicePrincipal if param(cfg, TENANT_ID).is_none() => {
            Err(ParseError::Missing("tenant id"))
        }
        CosmosAuth::ServicePrincipal if param(cfg, CLIENT_ID).is_none() => {
            Err(ParseError::Missing("client id"))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ConnectionConfig {
        let mut c = ConnectionConfig::new(DbKind::Cosmos);
        c.host = Some("acct.documents.azure.com".into());
        c
    }

    #[test]
    fn endpoints_normalise() {
        let n = |s: &str| normalize_endpoint(s);
        assert_eq!(
            n("https://Acct.documents.azure.com:443/"),
            Some(("acct.documents.azure.com".into(), None))
        );
        assert_eq!(
            n("acct.documents.azure.com"),
            Some(("acct.documents.azure.com".into(), None))
        );
        assert_eq!(
            n("https://localhost:8081/"),
            Some(("localhost".into(), Some(8081)))
        );
        assert_eq!(n("http://acct.documents.azure.com"), None);
        assert_eq!(n("https://acct.documents.azure.com/dbs"), None);
        assert_eq!(n("acct:x"), None);
        assert_eq!(n(""), None);
    }

    #[test]
    fn a_connection_string_parses() {
        let c = parse(
            "AccountEndpoint=https://acct.documents.azure.com:443/;AccountKey=abc/def==;Database=shop;",
        )
        .expect("parses");
        assert_eq!(c.kind, DbKind::Cosmos);
        assert_eq!(c.host.as_deref(), Some("acct.documents.azure.com"));
        assert_eq!(c.port, None);
        assert_eq!(c.password.as_deref(), Some("abc/def=="));
        assert_eq!(c.database.as_deref(), Some("shop"));
        assert_eq!(CosmosAuth::of(&c), CosmosAuth::Key);
        assert_eq!(validate(&c), Ok(()));
        // A storage connection string has no endpoint.
        assert!(parse("DefaultEndpointsProtocol=https;AccountName=a;AccountKey=k==").is_none());
        assert!(parse("AccountEndpoint=https://a.documents.azure.com/;").is_none());
    }

    #[test]
    fn validate_needs_the_auth_facts() {
        assert_eq!(validate(&base()), Ok(()));
        let mut c = base();
        c.host = None;
        assert_eq!(validate(&c), Err(ParseError::Missing("account endpoint")));
        c.params
            .insert(AUTH.into(), CosmosAuth::ConnectionString.as_str().into());
        assert_eq!(validate(&c), Ok(()));
        let mut c = base();
        c.host = Some("https://a.documents.azure.com/x".into());
        assert!(matches!(validate(&c), Err(ParseError::Malformed(_))));
        let mut c = base();
        c.params.insert(AUTH.into(), "kerberos".into());
        assert!(matches!(validate(&c), Err(ParseError::Malformed(_))));
        let mut c = base();
        c.params.insert(AUTH.into(), "entra".into());
        assert_eq!(validate(&c), Err(ParseError::Missing("Kubiq connection")));
        c.params.insert(CONNECTION.into(), "01JC".into());
        assert_eq!(validate(&c), Ok(()));
        let mut c = base();
        c.params.insert(AUTH.into(), "service_principal".into());
        assert_eq!(validate(&c), Err(ParseError::Missing("tenant id")));
        c.params.insert(TENANT_ID.into(), "t".into());
        assert_eq!(validate(&c), Err(ParseError::Missing("client id")));
        c.params.insert(CLIENT_ID.into(), "c".into());
        assert_eq!(validate(&c), Ok(()));
        let mut c = base();
        c.params.insert(AUTH.into(), "Azure_CLI".into());
        assert_eq!(validate(&c), Ok(()));
        assert_eq!(CosmosAuth::of(&c), CosmosAuth::AzureCli);
    }

    #[test]
    fn an_emulator_config_validates_with_the_key_only() {
        let mut c = ConnectionConfig::new(DbKind::Cosmos);
        c.params.insert(EMULATOR.into(), "true".into());
        // The emulator needs no endpoint: the preset fills `localhost:8081`.
        assert_eq!(validate(&c), Ok(()));
        c.params.insert(AUTH.into(), "azure_cli".into());
        assert!(matches!(validate(&c), Err(ParseError::Malformed(_))));
        c.params.insert(AUTH.into(), "connection_string".into());
        assert_eq!(validate(&c), Ok(()));
        c.params.insert(AUTH.into(), "key".into());
        c.host = Some("http://x".into());
        assert!(matches!(validate(&c), Err(ParseError::Malformed(_))));
    }

    #[test]
    fn the_emulator_preset_fills_only_what_is_empty() {
        let mut c = ConnectionConfig::new(DbKind::Cosmos);
        apply_emulator_preset(&mut c);
        assert_eq!(c.host, None, "not an emulator config: untouched");
        c.params.insert(EMULATOR.into(), "TRUE".into());
        c.params.insert(AUTH.into(), "entra".into());
        apply_emulator_preset(&mut c);
        assert_eq!(c.host.as_deref(), Some("localhost"));
        assert_eq!(c.port, Some(8081));
        assert_eq!(c.password.as_deref(), Some(EMULATOR_KEY));
        assert_eq!(CosmosAuth::of(&c), CosmosAuth::Key);
        let mut c = ConnectionConfig::new(DbKind::Cosmos);
        c.params.insert(EMULATOR.into(), "true".into());
        c.host = Some("cosmos-box".into());
        c.password = Some("own==".into());
        apply_emulator_preset(&mut c);
        assert_eq!(c.host.as_deref(), Some("cosmos-box"));
        assert_eq!(c.port, None);
        assert_eq!(c.password.as_deref(), Some("own=="));
    }

    #[test]
    fn only_an_emulator_on_loopback_or_trusted_skips_the_certificate() {
        for h in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
        ] {
            assert!(is_loopback(h), "{h}");
        }
        for h in [
            "acct.documents.azure.com",
            "10.0.0.5",
            "localhost.evil.com",
            "cosmos",
        ] {
            assert!(!is_loopback(h), "{h}");
        }
        let mut c = ConnectionConfig::new(DbKind::Cosmos);
        assert!(!accepts_any_cert(&c, "localhost"), "not an emulator");
        c.params.insert(TRUST_CERT.into(), "true".into());
        assert!(
            !accepts_any_cert(&c, "localhost"),
            "trust needs the emulator switch"
        );
        c.params.insert(EMULATOR.into(), "true".into());
        c.params.remove(TRUST_CERT);
        assert!(accepts_any_cert(&c, "localhost"));
        assert!(accepts_any_cert(&c, "127.0.0.1"));
        assert!(!accepts_any_cert(&c, "cosmos.lan"));
        c.params.insert(TRUST_CERT.into(), "true".into());
        assert!(accepts_any_cert(&c, "cosmos.lan"));
    }
}
