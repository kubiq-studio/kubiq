//! Discovery: from the URL of an MCP server to its authorization server (MCP 2025-11-25).

use anyhow::{anyhow, bail};
use serde_json::Value;
use url::Url;

use super::http;
use crate::Result;

/// What a sign-in needs to know about an MCP server and its authorization server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    /// The URL the user configured.
    pub server_url: String,
    /// The canonical resource from the protected-resource metadata. The `resource` parameter
    /// (RFC 8707) and the grant store key use this value, never the configured URL.
    pub resource: String,
    /// The issuer of the authorization server, checked against its metadata.
    pub issuer: String,
    /// The authorization endpoint.
    pub authorization_endpoint: String,
    /// The token endpoint.
    pub token_endpoint: String,
    /// The dynamic client registration endpoint (RFC 7591), when there is one.
    pub registration_endpoint: Option<String>,
    /// Whether the authorization server accepts a client id metadata document.
    pub cimd_supported: bool,
    /// The client authentication methods the token endpoint accepts. Empty when the metadata
    /// does not say.
    pub token_auth_methods: Vec<String>,
    /// The scopes to ask for when the configuration names none: the `scope` of the
    /// `WWW-Authenticate` challenge, else the `scopes_supported` of the protected-resource
    /// metadata.
    pub scopes: Vec<String>,
}

/// The parameters of a `Bearer` challenge that discovery reads.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// `resource_metadata`: the URL of the protected-resource metadata.
    pub resource_metadata: Option<String>,
    /// `scope`: the scopes the server asks for.
    pub scope: Option<String>,
    /// `error`: for example `insufficient_scope`.
    pub error: Option<String>,
}

/// Read the `Bearer` challenge of a `WWW-Authenticate` header value.
pub fn parse_www_authenticate(value: &str) -> Challenge {
    let mut out = Challenge::default();
    let Some(start) = value.to_ascii_lowercase().find("bearer") else {
        return out;
    };
    let mut rest = &value[start + "bearer".len()..];
    loop {
        rest = rest.trim_start_matches([' ', ',', '\t']);
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_ascii_lowercase();
        if key.contains(' ') {
            // The next challenge starts here (`Basic realm=…`).
            break;
        }
        rest = &rest[eq + 1..];
        let val;
        if let Some(quoted) = rest.strip_prefix('"') {
            let mut text = String::new();
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, n)) = chars.next() {
                            text.push(n);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    _ => text.push(c),
                }
            }
            val = text;
            rest = &quoted[end.min(quoted.len())..];
        } else {
            let end = rest.find([',', ' ']).unwrap_or(rest.len());
            val = rest[..end].to_string();
            rest = &rest[end..];
        }
        match key.as_str() {
            "resource_metadata" => out.resource_metadata = Some(val),
            "scope" => out.scope = Some(val),
            "error" => out.error = Some(val),
            _ => {}
        }
    }
    out
}

/// The canonical form of a resource URL (RFC 8707, MCP): lower-case scheme and host, no
/// fragment, and no trailing slash.
pub fn canonical_resource(url: &str) -> Result<String> {
    let mut parsed = Url::parse(url).map_err(|e| anyhow!("'{url}' is not a URL: {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        bail!("'{url}' is not an http or https URL");
    }
    parsed.set_fragment(None);
    let text = parsed.to_string();
    Ok(match text.strip_suffix('/') {
        Some(stripped) if parsed.query().is_none() => stripped.to_string(),
        _ => text,
    })
}

/// The URL `<origin>/.well-known/<name>` with the path of `base` inserted after it
/// (RFC 8414 §3.1, RFC 9728 §3.1). With no path, the root form.
fn inserted(base: &Url, name: &str) -> String {
    let path = base.path().trim_end_matches('/');
    format!(
        "{}/.well-known/{name}{path}",
        base.origin().ascii_serialization()
    )
}

/// The protected-resource metadata URLs to try, in order, for an MCP server URL with no
/// `resource_metadata` in its challenge: the path-aware form, then the root form.
pub(super) fn prm_candidates(server: &Url) -> Vec<String> {
    let mut out = vec![inserted(server, "oauth-protected-resource")];
    let root = format!(
        "{}/.well-known/oauth-protected-resource",
        server.origin().ascii_serialization()
    );
    if !out.contains(&root) {
        out.push(root);
    }
    out
}

/// The authorization server metadata URLs to try, in order (MCP 2025-11-25): OAuth path
/// insertion, OpenID path insertion, OpenID path appending. With no path: OAuth, then OpenID.
pub(super) fn as_candidates(issuer: &Url) -> Vec<String> {
    let path = issuer.path().trim_end_matches('/');
    if path.is_empty() {
        let origin = issuer.origin().ascii_serialization();
        return vec![
            format!("{origin}/.well-known/oauth-authorization-server"),
            format!("{origin}/.well-known/openid-configuration"),
        ];
    }
    vec![
        inserted(issuer, "oauth-authorization-server"),
        inserted(issuer, "openid-configuration"),
        format!(
            "{}{path}/.well-known/openid-configuration",
            issuer.origin().ascii_serialization()
        ),
    ]
}

fn same_issuer(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Discover the authorization server of the MCP server at `server_url`.
///
/// `www_authenticate` is the header of a 401 the caller already has. When it is `None`, this
/// function sends one unauthenticated request to read it. The order is that of the MCP
/// specification of 2025-11-25: the `resource_metadata` of the challenge, else the path-aware
/// and then the root protected-resource metadata; then the authorization server metadata, OAuth
/// first and OpenID second. The `issuer` of the metadata must equal the authorization server
/// URL, and the server must accept PKCE `S256`.
pub fn discover(server_url: &str, www_authenticate: Option<&str>) -> Result<Discovery> {
    let server = Url::parse(server_url).map_err(|e| anyhow!("'{server_url}' is not a URL: {e}"))?;
    let header = match www_authenticate {
        Some(h) => Some(h.to_string()),
        None => http::probe(server_url)?.www_authenticate,
    };
    let challenge = header
        .as_deref()
        .map(parse_www_authenticate)
        .unwrap_or_default();

    let mut candidates = Vec::new();
    if let Some(url) = &challenge.resource_metadata {
        candidates.push(url.clone());
    }
    candidates.extend(prm_candidates(&server));
    let mut prm = None;
    for url in &candidates {
        if let Some(found) = http::get_json(url)? {
            prm = Some(found);
            break;
        }
    }
    let prm = prm.ok_or_else(|| {
        anyhow!("the MCP server {server_url} publishes no OAuth protected-resource metadata")
    })?;

    let resource = match text(&prm, "resource") {
        Some(resource) => {
            let resource = canonical_resource(&resource)?;
            let named = Url::parse(&resource)?;
            if named.origin() != server.origin() {
                bail!(
                    "the protected-resource metadata of {server_url} names a resource on another \
                     origin ({resource})"
                );
            }
            resource
        }
        None => canonical_resource(server_url)?,
    };
    let issuer = strings(prm.get("authorization_servers"))
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("the MCP server {server_url} names no authorization server"))?;
    let issuer_url = Url::parse(&issuer).map_err(|e| anyhow!("'{issuer}' is not a URL: {e}"))?;

    let mut metadata = None;
    for url in as_candidates(&issuer_url) {
        if let Some(found) = http::get_json(&url)? {
            metadata = Some(found);
            break;
        }
    }
    let metadata = metadata
        .ok_or_else(|| anyhow!("the authorization server {issuer} publishes no metadata"))?;
    match text(&metadata, "issuer") {
        Some(named) if same_issuer(&named, &issuer) => {}
        Some(named) => {
            bail!("the authorization server metadata names the issuer '{named}', not '{issuer}'")
        }
        None => bail!("the authorization server metadata of {issuer} names no issuer"),
    }
    let methods = strings(metadata.get("code_challenge_methods_supported"));
    if !methods.is_empty() && !methods.iter().any(|m| m == "S256") {
        bail!("the authorization server {issuer} does not accept PKCE S256");
    }
    let authorization_endpoint = text(&metadata, "authorization_endpoint").ok_or_else(|| {
        anyhow!("the authorization server {issuer} names no authorization endpoint")
    })?;
    let token_endpoint = text(&metadata, "token_endpoint")
        .ok_or_else(|| anyhow!("the authorization server {issuer} names no token endpoint"))?;

    let scopes = match &challenge.scope {
        Some(scope) => scope.split_whitespace().map(str::to_string).collect(),
        None => strings(prm.get("scopes_supported")),
    };
    Ok(Discovery {
        server_url: server_url.to_string(),
        resource,
        issuer,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint: text(&metadata, "registration_endpoint"),
        cimd_supported: metadata
            .get("client_id_metadata_document_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        token_auth_methods: strings(metadata.get("token_endpoint_auth_methods_supported")),
        scopes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_gives_metadata_url_and_scope() {
        let c = parse_www_authenticate(
            r#"Bearer error="invalid_token", resource_metadata="https://h/.well-known/oauth-protected-resource/mcp", scope="read write""#,
        );
        assert_eq!(
            c.resource_metadata.as_deref(),
            Some("https://h/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(c.scope.as_deref(), Some("read write"));
        assert_eq!(c.error.as_deref(), Some("invalid_token"));
        let c = parse_www_authenticate(r#"Basic realm="x", Bearer scope=files"#);
        assert_eq!(c.scope.as_deref(), Some("files"));
        assert_eq!(
            parse_www_authenticate("Basic realm=\"x\""),
            Challenge::default()
        );
    }

    #[test]
    fn prm_urls_are_path_aware_first() {
        let u = Url::parse("https://H.example/a/mcp?x=1").unwrap();
        assert_eq!(
            prm_candidates(&u),
            [
                "https://h.example/.well-known/oauth-protected-resource/a/mcp",
                "https://h.example/.well-known/oauth-protected-resource",
            ]
        );
        let u = Url::parse("https://h.example/").unwrap();
        assert_eq!(
            prm_candidates(&u),
            ["https://h.example/.well-known/oauth-protected-resource"]
        );
    }

    #[test]
    fn as_urls_follow_the_2025_11_25_order() {
        let u = Url::parse("https://as.example/tenant1").unwrap();
        assert_eq!(
            as_candidates(&u),
            [
                "https://as.example/.well-known/oauth-authorization-server/tenant1",
                "https://as.example/.well-known/openid-configuration/tenant1",
                "https://as.example/tenant1/.well-known/openid-configuration",
            ]
        );
        let u = Url::parse("https://as.example").unwrap();
        assert_eq!(
            as_candidates(&u),
            [
                "https://as.example/.well-known/oauth-authorization-server",
                "https://as.example/.well-known/openid-configuration",
            ]
        );
    }

    #[test]
    fn the_canonical_resource_drops_case_fragment_and_trailing_slash() {
        assert_eq!(
            canonical_resource("HTTPS://MCP.Example.com/mcp#x").unwrap(),
            "https://mcp.example.com/mcp"
        );
        assert_eq!(
            canonical_resource("https://mcp.example.com/").unwrap(),
            "https://mcp.example.com"
        );
        assert_eq!(
            canonical_resource("https://mcp.example.com:8443/a/").unwrap(),
            "https://mcp.example.com:8443/a"
        );
        assert!(canonical_resource("file:///x").is_err());
    }
}
