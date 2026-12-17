//! `conn::mongo` — what a [`DbKind::MongoDb`] config holds. The config keeps the parts of a
//! MongoDB connection string, and [`uri`] writes the string the driver hands to the `mongodb`
//! crate.
//!
//! | Field | Meaning |
//! |---|---|
//! | `host` | One host (`db.example.com`), or the whole seed list as written (`h1:27017,h2:27018`). With `+srv`, the SRV name. |
//! | `port` | The port of a single host. `None` with a seed list and with `+srv`. |
//! | `database` | The path of the string: the default database, and the auth database when `authSource` is absent. |
//! | `user` / `password` | The credentials. The host seals the password as for every engine. |
//! | `params["srv"]` | `true` for `mongodb+srv://`. |
//! | `params[…]` | Every URI option, original spelling (`authSource`, `replicaSet`, `tls`, `directConnection`, `readPreference`, …). |
//!
//! `readonly=true` sets [`ConnectionConfig::read_only`] and is not a MongoDB option: [`uri`]
//! leaves it out.

use super::{
    ConnectionConfig, DbKind, ParseError, SslMode, norm_key, parse_bool, parse_port, pct_decode,
    pct_encode, split_host_port,
};

/// The `params` key that marks a `mongodb+srv://` string.
pub const SRV: &str = "srv";

/// The config uses DNS seed list discovery (`mongodb+srv://`).
pub fn is_srv(cfg: &ConnectionConfig) -> bool {
    cfg.params.get(SRV).is_some_and(|v| v == "true")
}

/// After `mongodb:` or `mongodb+srv:`: `//[user[:password]@]hosts[/db][?options]`.
pub(super) fn parse(srv: bool, rest: &str) -> Result<ConnectionConfig, ParseError> {
    let Some(rest) = rest.strip_prefix("//") else {
        return Err(ParseError::Malformed(
            "expected `mongodb://` followed by a host".into(),
        ));
    };
    let mut cfg = ConnectionConfig::new(DbKind::MongoDb);
    if srv {
        cfg.params.insert(SRV.into(), "true".into());
    }
    let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
    // The user info can hold a `/` only percent-encoded, so the first `/` after the last `@`
    // ends the host list.
    let (userinfo, after) = match main.rsplit_once('@') {
        Some((u, a)) => (Some(u), a),
        None => (None, main),
    };
    let (hosts, path) = after.split_once('/').unwrap_or((after, ""));
    if let Some(userinfo) = userinfo {
        let (u, p) = match userinfo.split_once(':') {
            Some((u, p)) => (u, Some(p)),
            None => (userinfo, None),
        };
        if !u.is_empty() {
            cfg.user = Some(pct_decode(u)?);
        }
        if let Some(p) = p {
            cfg.password = Some(pct_decode(p)?);
        }
    }
    let hosts = pct_decode(hosts)?;
    if hosts.contains(',') {
        cfg.host = Some(hosts);
    } else if !hosts.is_empty() {
        let (h, port) = split_host_port(&hosts, false);
        cfg.host = Some(h.to_string());
        if let Some(p) = port {
            cfg.port = Some(parse_port(p)?);
        }
    }
    let db = pct_decode(path)?;
    if !db.is_empty() {
        cfg.database = Some(db);
    }
    for pair in query.split(['&', ';']).filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (pct_decode(k)?, pct_decode(v)?);
        if norm_key(&k) == "readonly" {
            cfg.read_only = parse_bool(&k, &v)?;
        } else if k != SRV {
            cfg.params.insert(k, v);
        }
    }
    cfg.name = cfg.default_name();
    Ok(cfg)
}

/// A host, and no port, with `+srv`, which names exactly one host.
pub(super) fn validate(cfg: &ConnectionConfig) -> Result<(), ParseError> {
    let host = cfg.host.as_deref().unwrap_or("").trim();
    if is_srv(cfg) {
        if host.is_empty() {
            return Err(ParseError::Missing("SRV host name"));
        }
        if host.contains(',') {
            return Err(ParseError::Malformed(
                "a `mongodb+srv` string names exactly one host".into(),
            ));
        }
        if cfg.port.is_some() {
            return Err(ParseError::Malformed(
                "a `mongodb+srv` string has no port".into(),
            ));
        }
    }
    if host.contains(',') && cfg.port.is_some() {
        return Err(ParseError::Malformed(
            "a seed list carries its ports in the host list".into(),
        ));
    }
    Ok(())
}

/// The connection string the driver uses: [`write`] with the password, and the `readonly` key
/// left out.
pub fn uri(cfg: &ConnectionConfig) -> String {
    write(cfg, Some(false), false)
}

/// [`ConnectionConfig::to_url`] for MongoDB: [`write`] with `readonly=true` kept, so it parses
/// back to the same config.
pub(super) fn to_url(cfg: &ConnectionConfig, mask_password: bool) -> String {
    write(cfg, Some(mask_password), true)
}

/// The string. `password`: `None` leaves it out, `Some(true)` writes `***`. `SslMode` becomes
/// `tls` options only when no `tls` / `ssl` option is set (a parsed string keeps its own).
fn write(cfg: &ConnectionConfig, password: Option<bool>, with_readonly: bool) -> String {
    let mut out = String::from(if is_srv(cfg) {
        "mongodb+srv://"
    } else {
        "mongodb://"
    });
    if let Some(u) = &cfg.user {
        out.push_str(&pct_encode(u, b""));
        if let (Some(p), Some(mask)) = (&cfg.password, password) {
            out.push(':');
            out.push_str(&if mask {
                "***".into()
            } else {
                pct_encode(p, b"")
            });
        }
        out.push('@');
    }
    let host = cfg.host.as_deref().unwrap_or("");
    if host.contains(',') {
        out.push_str(&pct_encode(host, b",.:[]"));
    } else if host.contains(':') {
        out.push('[');
        out.push_str(host);
        out.push(']');
    } else if host.is_empty() {
        out.push_str("localhost");
    } else {
        out.push_str(&pct_encode(host, b"."));
    }
    if let Some(port) = cfg.port {
        out.push_str(&format!(":{port}"));
    }
    out.push('/');
    if let Some(db) = &cfg.database {
        out.push_str(&pct_encode(db, b""));
    }
    let mut query: Vec<(String, String)> = Vec::new();
    let has_tls = cfg
        .params
        .keys()
        .any(|k| k.eq_ignore_ascii_case("tls") || k.eq_ignore_ascii_case("ssl"));
    if !has_tls {
        match cfg.ssl {
            SslMode::Prefer => {}
            SslMode::Disable => query.push(("tls".into(), "false".into())),
            SslMode::Require => {
                query.push(("tls".into(), "true".into()));
                query.push(("tlsAllowInvalidCertificates".into(), "true".into()));
            }
            SslMode::VerifyFull => query.push(("tls".into(), "true".into())),
        }
    }
    if with_readonly && cfg.read_only {
        query.push(("readonly".into(), "true".into()));
    }
    query.extend(
        cfg.params
            .iter()
            .filter(|(k, _)| k.as_str() != SRV)
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    for (i, (k, v)) in query.iter().enumerate() {
        out.push(if i == 0 { '?' } else { '&' });
        out.push_str(&pct_encode(k, b""));
        out.push('=');
        out.push_str(&pct_encode(v, b""));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::parse_connection_string;
    use super::*;

    fn p(s: &str) -> ConnectionConfig {
        parse_connection_string(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    #[test]
    fn a_single_host_string_parses_into_fields() {
        let c = p("mongodb://app:s%40cret@db.example.com:27018/shop?authSource=admin&tls=true");
        assert_eq!(c.kind, DbKind::MongoDb);
        assert_eq!(c.host.as_deref(), Some("db.example.com"));
        assert_eq!(c.port, Some(27018));
        assert_eq!(c.user.as_deref(), Some("app"));
        assert_eq!(c.password.as_deref(), Some("s@cret"));
        assert_eq!(c.database.as_deref(), Some("shop"));
        assert_eq!(
            c.params.get("authSource").map(String::as_str),
            Some("admin")
        );
        assert_eq!(c.params.get("tls").map(String::as_str), Some("true"));
        assert!(!is_srv(&c));
        assert_eq!(c.name, "shop @ db.example.com");
        assert_eq!(c.effective_port(), Some(27018));
    }

    #[test]
    fn a_seed_list_stays_whole_and_round_trips() {
        let s = "mongodb://u:p@h1:27017,h2:27018,h3/app?replicaSet=rs0&readPreference=secondaryPreferred&directConnection=false";
        let c = p(s);
        assert_eq!(c.host.as_deref(), Some("h1:27017,h2:27018,h3"));
        assert_eq!(c.port, None);
        assert_eq!(c.params.len(), 3);
        let back = p(&c.to_url(false));
        assert_eq!(back, c);
        assert!(uri(&c).starts_with("mongodb://u:p@h1:27017,h2:27018,h3/app?"));
    }

    #[test]
    fn srv_round_trips_and_refuses_a_port() {
        let c = p("mongodb+srv://u@cluster0.ab1cd.mongodb.net/?retryWrites=true&w=majority");
        assert!(is_srv(&c));
        assert_eq!(c.host.as_deref(), Some("cluster0.ab1cd.mongodb.net"));
        assert_eq!(c.database, None);
        assert_eq!(c.params.get("w").map(String::as_str), Some("majority"));
        let url = c.to_url(false);
        assert!(url.starts_with("mongodb+srv://u@cluster0.ab1cd.mongodb.net/?"));
        assert!(!url.contains("srv=true"));
        assert_eq!(p(&url), c);
        assert!(parse_connection_string("mongodb+srv://c.example.net:27017/").is_err());
        assert!(parse_connection_string("mongodb+srv://a.net,b.net/").is_err());
    }

    #[test]
    fn the_password_is_masked_and_readonly_is_not_a_driver_option() {
        let c = p("mongodb://u:pw@h/db?readonly=true&authSource=admin");
        assert!(c.read_only);
        assert!(!c.params.contains_key("readonly"));
        let masked = c.to_url(true);
        assert!(masked.contains("u:***@"));
        assert!(!masked.contains("pw"));
        assert!(uri(&c).contains("u:pw@"));
        assert!(!uri(&c).contains("readonly"));
        // A config whose password the host stripped writes no password at all.
        let mut sealed = c.clone();
        sealed.password = None;
        let url = sealed.to_url(false);
        assert!(url.starts_with("mongodb://u@h/db?"));
        assert_eq!(p(&url), sealed);
    }

    #[test]
    fn ssl_mode_becomes_tls_only_without_a_tls_option() {
        let mut c = ConnectionConfig::new(DbKind::MongoDb);
        c.host = Some("h".into());
        c.ssl = SslMode::VerifyFull;
        assert_eq!(uri(&c), "mongodb://h/?tls=true");
        c.params.insert("tls".into(), "false".into());
        assert_eq!(uri(&c), "mongodb://h/?tls=false");
    }
}
