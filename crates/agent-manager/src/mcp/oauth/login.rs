//! Registration, the authorization code flow with PKCE, and the refresh.

use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use super::discover::Discovery;
use super::http::{self, Reply};
use super::{AuthError, Grant, now_ms};
use crate::Result;
use crate::config::McpServer;

/// The path of the loopback redirect URI.
const CALLBACK_PATH: &str = "/callback";

/// The choices of one sign-in that are not in the server's configuration.
#[derive(Clone, Default)]
pub struct LoginOptions {
    /// A fixed loopback port for the redirect. Outranks the server's `oauth.callback_port`.
    /// `None` and no configured port means a random port (RFC 8252).
    pub callback_port: Option<u16>,
    /// The HTTPS URL of a client id metadata document (CIMD) that the embedder publishes. A
    /// sign-in uses it as the client id only when it is given and the authorization server
    /// accepts such documents. `None` means no CIMD: the configured client, else dynamic
    /// registration.
    pub cimd_client_id: Option<String>,
    /// The secret of the configured client id, when it has one.
    pub client_secret: Option<String>,
    /// A grant from an earlier sign-in to the same server. Its registered client is used again
    /// when its redirect URI can be bound again, so a new sign-in does not register a new client
    /// each time.
    pub previous: Option<Grant>,
}

impl std::fmt::Debug for LoginOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginOptions")
            .field("callback_port", &self.callback_port)
            .field("cimd_client_id", &self.cimd_client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("previous", &self.previous)
            .finish()
    }
}

/// The client a sign-in uses.
#[derive(Clone)]
struct Client {
    id: String,
    secret: Option<String>,
}

/// A sign-in that waits for its redirect.
///
/// It holds the loopback listener, the PKCE verifier and the `state`. Show
/// [`Pending::authorize_url`] to the user, then call [`Pending::wait`] for the loopback
/// redirect, or [`Pending::finish_with_redirect`] with the redirect URL the user pasted.
pub struct Pending {
    listener: tiny_http::Server,
    authorize_url: String,
    redirect_uri: String,
    state: String,
    verifier: String,
    client: Client,
    secret_in_body: bool,
    resource: String,
    issuer: String,
    token_endpoint: String,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("redirect_uri", &self.redirect_uri)
            .field("resource", &self.resource)
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

/// Random bytes, base64url without padding.
fn random_token(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("no random source: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// The PKCE `S256` challenge of `verifier` (RFC 7636 §4.2).
pub(super) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn redirect_uri_for(port: u16) -> String {
    format!("http://127.0.0.1:{port}{CALLBACK_PATH}")
}

/// The port of a loopback redirect URI, when it is one.
fn loopback_port(redirect_uri: &str) -> Option<u16> {
    let url = Url::parse(redirect_uri).ok()?;
    (url.host_str() == Some("127.0.0.1")).then(|| url.port())?
}

fn bind(port: u16) -> Result<tiny_http::Server> {
    tiny_http::Server::http(("127.0.0.1", port))
        .map_err(|e| anyhow!("cannot listen on 127.0.0.1:{port} for the sign-in redirect: {e}"))
}

/// Register a client with dynamic client registration (RFC 7591).
fn register_dynamic(endpoint: &str, redirect_uri: &str, scope: &str) -> Result<Client> {
    let mut body = json!({
        "client_name": "agent-manager",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    if !scope.is_empty() {
        body["scope"] = Value::String(scope.to_string());
    }
    let reply = http::post_json(endpoint, &body)?;
    if !reply.ok() {
        bail!(
            "the client registration failed with HTTP {}{}",
            reply.status,
            oauth_error(&reply)
                .map(|(e, d)| format!(": {e} {d}"))
                .unwrap_or_default()
        );
    }
    let v = reply
        .json()
        .ok_or_else(|| anyhow!("the client registration answer is not JSON"))?;
    let id = v
        .get("client_id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("the client registration answer has no client_id"))?;
    Ok(Client {
        id: id.to_string(),
        secret: v
            .get("client_secret")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// Start a sign-in to `server`.
///
/// It chooses the client in this order: the configured `oauth.client_id`, the client of
/// [`LoginOptions::previous`] when its redirect port can be bound again, the client id metadata
/// document of [`LoginOptions::cimd_client_id`] when it is given and the authorization server
/// accepts one, and dynamic client registration. It
/// binds the loopback redirect listener and builds the authorization URL with PKCE `S256`, a
/// random `state` and the canonical `resource`.
pub fn begin(server: &McpServer, d: &Discovery, opts: &LoginOptions) -> Result<Pending> {
    let config = server.oauth.clone().unwrap_or_default();
    let scopes = if config.scopes.is_empty() {
        d.scopes.clone()
    } else {
        config.scopes.clone()
    };
    let scope = scopes.join(" ");
    let port = opts.callback_port.or(config.callback_port);

    let reuse = opts.previous.as_ref().filter(|g| {
        g.issuer == d.issuer
            && g.resource == d.resource
            && config
                .client_id
                .as_ref()
                .is_none_or(|id| *id == g.client_id)
    });
    let (listener, client, secret_in_body) = if let Some(id) = &config.client_id {
        let listener = bind(port.unwrap_or(0))?;
        let secret = opts
            .client_secret
            .clone()
            .or_else(|| reuse.and_then(|g| g.client_secret.clone()));
        let client = Client {
            id: id.clone(),
            secret,
        };
        (listener, client, secret_in_body(d))
    } else if let Some((listener, grant)) = reuse.and_then(|g| {
        let p = loopback_port(&g.redirect_uri)?;
        if port.is_some_and(|want| want != p) {
            return None;
        }
        bind(p).ok().map(|l| (l, g))
    }) {
        let client = Client {
            id: grant.client_id.clone(),
            secret: grant.client_secret.clone(),
        };
        (listener, client, grant.secret_in_body)
    } else if let Some(id) = opts.cimd_client_id.clone().filter(|_| d.cimd_supported) {
        let listener = bind(port.unwrap_or(0))?;
        (listener, Client { id, secret: None }, false)
    } else if let Some(endpoint) = &d.registration_endpoint {
        let listener = bind(port.unwrap_or(0))?;
        let redirect = redirect_uri_for(local_port(&listener)?);
        let client = register_dynamic(endpoint, &redirect, &scope)?;
        (listener, client, secret_in_body(d))
    } else {
        let cimd = if d.cimd_supported {
            ", or give the URL of a client id metadata document (--client-metadata-url)"
        } else {
            ""
        };
        bail!(
            "the authorization server {} offers no dynamic client registration: configure \
             oauth.client_id for the server '{}'{cimd}",
            d.issuer,
            server.id
        );
    };

    let redirect_uri = redirect_uri_for(local_port(&listener)?);
    let verifier = random_token(32)?;
    let state = random_token(16)?;
    let mut url = Url::parse(&d.authorization_endpoint)
        .with_context(|| format!("'{}' is not a URL", d.authorization_endpoint))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client.id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &pkce_challenge(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("resource", &d.resource);
        if !scope.is_empty() {
            q.append_pair("scope", &scope);
        }
    }
    Ok(Pending {
        listener,
        authorize_url: url.to_string(),
        redirect_uri,
        state,
        verifier,
        client,
        secret_in_body,
        resource: d.resource.clone(),
        issuer: d.issuer.clone(),
        token_endpoint: d.token_endpoint.clone(),
    })
}

fn local_port(listener: &tiny_http::Server) -> Result<u16> {
    listener
        .server_addr()
        .to_ip()
        .map(|a| a.port())
        .ok_or_else(|| anyhow!("the redirect listener has no IP address"))
}

/// Send the client secret in the body only when the server accepts that and not Basic
/// (RFC 6749 §2.3.1 makes Basic the default).
fn secret_in_body(d: &Discovery) -> bool {
    let m = &d.token_auth_methods;
    m.iter().any(|x| x == "client_secret_post") && !m.iter().any(|x| x == "client_secret_basic")
}

/// The `code` of a redirect URL (or its query alone), after the `state` check.
fn code_from_redirect(query: &str, state: &str) -> Result<String> {
    let query = query.trim();
    let query = query
        .split_once('?')
        .map_or(query, |(_, q)| q)
        .split('#')
        .next()
        .unwrap_or_default();
    let mut code = None;
    let mut got_state = None;
    let mut error = None;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match &*k {
            "code" => code = Some(v.into_owned()),
            "state" => got_state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            _ => {}
        }
    }
    if let Some(error) = error {
        bail!("the authorization server refused the sign-in: {error}");
    }
    if got_state.as_deref() != Some(state) {
        bail!("the redirect does not belong to this sign-in (the state does not match)");
    }
    code.ok_or_else(|| anyhow!("the redirect has no authorization code"))
}

const DONE_PAGE: &str = "<!doctype html><title>Signed in</title><p>The sign-in is complete. \
                         You can close this tab.</p>";
const FAILED_PAGE: &str = "<!doctype html><title>Sign-in failed</title><p>The sign-in failed. \
                           Go back to the terminal for the reason.</p>";

fn html(body: &str, status: u16) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let header = tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8")
        .expect("a static header is valid");
    tiny_http::Response::from_string(body)
        .with_status_code(status)
        .with_header(header)
}

impl Pending {
    /// The URL the user opens in a browser.
    pub fn authorize_url(&self) -> &str {
        &self.authorize_url
    }

    /// The loopback redirect URI the client is registered with.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Wait on the loopback listener for the redirect, at most `timeout`, and exchange its code.
    /// `cancel` is asked about every 200 ms; `true` stops the wait with an error.
    pub fn wait(self, timeout: Duration, cancel: &dyn Fn() -> bool) -> Result<Grant> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel() {
                bail!("the sign-in was cancelled");
            }
            if Instant::now() >= deadline {
                bail!("no sign-in redirect came within {} s", timeout.as_secs());
            }
            let Some(request) = self.listener.recv_timeout(Duration::from_millis(200))? else {
                continue;
            };
            let target = request.url().to_string();
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            if path != CALLBACK_PATH {
                let _ = request.respond(tiny_http::Response::empty(404));
                continue;
            }
            match code_from_redirect(query, &self.state) {
                Ok(code) => {
                    let grant = self.exchange(&code);
                    let page = if grant.is_ok() {
                        DONE_PAGE
                    } else {
                        FAILED_PAGE
                    };
                    let _ = request.respond(html(page, 200));
                    return grant;
                }
                // A redirect with an error from the server ends the sign-in. A stray request
                // with a wrong state does not.
                Err(e) if query.contains("error=") => {
                    let _ = request.respond(html(FAILED_PAGE, 400));
                    return Err(e);
                }
                Err(_) => {
                    let _ = request.respond(html(FAILED_PAGE, 400));
                }
            }
        }
    }

    /// Exchange the code of a redirect URL the user pasted (when the browser cannot reach the
    /// loopback listener, for example on a remote host).
    pub fn finish_with_redirect(self, pasted_url: &str) -> Result<Grant> {
        let code = code_from_redirect(pasted_url, &self.state)?;
        self.exchange(&code)
    }

    fn exchange(&self, code: &str) -> Result<Grant> {
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("resource", self.resource.as_str()),
        ];
        let base = Grant {
            resource: self.resource.clone(),
            issuer: self.issuer.clone(),
            token_endpoint: self.token_endpoint.clone(),
            client_id: self.client.id.clone(),
            client_secret: self.client.secret.clone(),
            secret_in_body: self.secret_in_body,
            redirect_uri: self.redirect_uri.clone(),
            access_token: String::new(),
            refresh_token: None,
            expires_at_ms: None,
            scope: None,
        };
        let auth = client_auth(&base, &mut form);
        let reply = http::post_form(&self.token_endpoint, auth.as_deref(), &form)?;
        match token_reply(&reply, base) {
            Ok(grant) => Ok(grant),
            Err(AuthError::ReauthRequired(why)) => Err(anyhow!("the code exchange failed: {why}")),
            Err(AuthError::NoGrant) => Err(anyhow!("the code exchange failed")),
            Err(AuthError::Transient(e)) => Err(e),
        }
    }
}

/// Add the client to a token request: `client_id` always, the secret in the body or in a Basic
/// header. Returns the header value.
fn client_auth<'a>(grant: &'a Grant, form: &mut Vec<(&'static str, &'a str)>) -> Option<String> {
    form.push(("client_id", grant.client_id.as_str()));
    let secret = grant.client_secret.as_deref()?;
    if grant.secret_in_body {
        form.push(("client_secret", secret));
        return None;
    }
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let pair = format!("{}:{}", enc(&grant.client_id), enc(secret));
    Some(format!("Basic {}", STANDARD.encode(pair)))
}

/// The `error` and `error_description` of an OAuth error answer.
fn oauth_error(reply: &Reply) -> Option<(String, String)> {
    let v = reply.json()?;
    let error = v.get("error")?.as_str()?.to_string();
    let description = v
        .get("error_description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some((error, description))
}

/// Read a token endpoint answer into `base`. A refresh token the server does not send again is
/// kept from `base`.
fn token_reply(reply: &Reply, mut base: Grant) -> Result<Grant, AuthError> {
    if !reply.ok() {
        if let Some((error, description)) = oauth_error(reply)
            && reply.status < 500
        {
            let why = format!("{error} {description}").trim().to_string();
            return Err(match error.as_str() {
                "invalid_grant"
                | "invalid_client"
                | "unauthorized_client"
                | "invalid_scope"
                | "insufficient_scope"
                | "access_denied" => AuthError::ReauthRequired(why),
                _ => AuthError::Transient(anyhow!("the token endpoint refused the request: {why}")),
            });
        }
        return Err(AuthError::Transient(anyhow!(
            "the token endpoint answered HTTP {}",
            reply.status
        )));
    }
    let v = reply
        .json()
        .ok_or_else(|| anyhow!("the token endpoint answer is not JSON"))?;
    let access = v
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("the token endpoint answer has no access_token"))?;
    if let Some(kind) = v.get("token_type").and_then(Value::as_str)
        && !kind.eq_ignore_ascii_case("bearer")
    {
        return Err(AuthError::Transient(anyhow!(
            "the token endpoint issued a '{kind}' token, not a bearer token"
        )));
    }
    base.access_token = access.to_string();
    if let Some(refresh) = v.get("refresh_token").and_then(Value::as_str)
        && !refresh.is_empty()
    {
        base.refresh_token = Some(refresh.to_string());
    }
    base.expires_at_ms = v
        .get("expires_in")
        .and_then(|e| e.as_i64().or_else(|| e.as_str()?.parse().ok()))
        .map(|secs| now_ms().saturating_add(secs.saturating_mul(1000)));
    if let Some(scope) = v.get("scope").and_then(Value::as_str) {
        base.scope = Some(scope.to_string());
    }
    Ok(base)
}

/// Refresh `grant` at its token endpoint.
///
/// The answer's refresh token replaces the old one (rotation). When the server sends none, the
/// old one is kept. `invalid_grant` and the other refusals that only a new sign-in can mend are
/// [`AuthError::ReauthRequired`], and so is a grant with no refresh token.
pub fn refresh(grant: &Grant) -> Result<Grant, AuthError> {
    let Some(refresh_token) = grant.refresh_token.as_deref() else {
        return Err(AuthError::ReauthRequired(
            "the access token expired and there is no refresh token".to_string(),
        ));
    };
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("resource", grant.resource.as_str()),
    ];
    let auth = client_auth(grant, &mut form);
    let reply = http::post_form(&grant.token_endpoint, auth.as_deref(), &form)?;
    token_reply(&reply, grant.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pkce_challenge_is_base64url_sha256() {
        // base64url(sha256(verifier)) with no padding, as computed by Python's hashlib.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K1uhbUjDNPrS2O9cs8_FXYmL2E"),
            "bDqA4bHrQJdIVo0ixRxx3bqa0Qv1l-XMlc7Wik_HZXY"
        );
        let v = random_token(32).unwrap();
        assert_eq!(v.len(), 43);
        assert_ne!(v, random_token(32).unwrap());
    }

    #[test]
    fn a_redirect_needs_the_right_state() {
        assert_eq!(
            code_from_redirect("http://127.0.0.1:1/callback?code=abc&state=s1", "s1").unwrap(),
            "abc"
        );
        assert_eq!(
            code_from_redirect("code=x%2By&state=s1", "s1").unwrap(),
            "x+y"
        );
        assert!(code_from_redirect("code=abc&state=other", "s1").is_err());
        let e = code_from_redirect("error=access_denied&state=s1", "s1").unwrap_err();
        assert!(e.to_string().contains("access_denied"), "{e}");
    }

    #[test]
    fn a_refresh_without_a_new_refresh_token_keeps_the_old_one() {
        let base = super::super::tests::grant("https://mcp.example");
        let reply = Reply {
            status: 200,
            www_authenticate: None,
            body: r#"{"access_token":"new","token_type":"Bearer","expires_in":3600}"#.into(),
        };
        let g = token_reply(&reply, base.clone()).unwrap();
        assert_eq!(g.access_token, "new");
        assert_eq!(g.refresh_token, base.refresh_token);
        assert!(g.expires_at_ms.unwrap() > now_ms());

        let reply = Reply {
            status: 200,
            www_authenticate: None,
            body: r#"{"access_token":"n2","token_type":"bearer","refresh_token":"r2"}"#.into(),
        };
        let g = token_reply(&reply, base.clone()).unwrap();
        assert_eq!(g.refresh_token.as_deref(), Some("r2"));
        assert_eq!(g.expires_at_ms, None);
    }

    #[test]
    fn invalid_grant_needs_a_new_sign_in_and_a_server_error_does_not() {
        let base = super::super::tests::grant("r");
        let reply = Reply {
            status: 400,
            www_authenticate: None,
            body: r#"{"error":"invalid_grant"}"#.into(),
        };
        assert!(matches!(
            token_reply(&reply, base.clone()),
            Err(AuthError::ReauthRequired(_))
        ));
        let reply = Reply {
            status: 503,
            www_authenticate: None,
            body: String::new(),
        };
        assert!(matches!(
            token_reply(&reply, base.clone()),
            Err(AuthError::Transient(_))
        ));
        let mut none = base;
        none.refresh_token = None;
        assert!(matches!(refresh(&none), Err(AuthError::ReauthRequired(_))));
    }

    #[test]
    fn basic_client_auth_is_the_default() {
        let mut g = super::super::tests::grant("r");
        let mut form = Vec::new();
        let header = client_auth(&g, &mut form).unwrap();
        assert!(header.starts_with("Basic "));
        assert_eq!(form, [("client_id", "c")]);
        g.secret_in_body = true;
        let mut form = Vec::new();
        assert!(client_auth(&g, &mut form).is_none());
        assert_eq!(form.len(), 2);
    }
}
