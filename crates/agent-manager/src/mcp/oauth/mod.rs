//! The OAuth sign-in of a remote MCP server (`D247`, feature `mcp-auth`).
//!
//! A remote MCP server that needs OAuth is signed in to once, here, and the grant is kept in a
//! [`GrantStore`]. Every harness then reaches the server through something that holds the grant
//! (the `am mcp bridge`, or an embedder's own proxy), so no harness starts its own OAuth flow.
//!
//! The flow follows the MCP authorization specification of 2025-11-25:
//!
//! 1. [`discover`] finds the protected-resource metadata (PRM), the canonical resource and the
//!    authorization server, and checks the server's metadata.
//! 2. [`begin`] picks a client (a configured one, a client id metadata document, or dynamic
//!    registration), binds the loopback redirect listener and builds the authorization URL.
//! 3. [`Pending::wait`] takes the redirect on the loopback listener, or
//!    [`Pending::finish_with_redirect`] takes a redirect URL the user pasted. Both exchange the
//!    code for a [`Grant`].
//! 4. [`fresh_token`] gives an access token that is valid for at least the skew, and refreshes
//!    the grant first when it is not.
//!
//! Every HTTP request has redirects off and a timeout. No token value reaches a log line or a
//! `Debug` output.

pub mod bridge;
mod discover;
mod http;
mod login;
pub mod relay;
mod store;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use discover::{Discovery, canonical_resource, discover, parse_www_authenticate};
pub use login::{LoginOptions, Pending, begin, refresh};
pub use store::{GrantLock, GrantStore, MCP_HARNESS, SecretGrantStore, grant_name};

/// The time before expiry at which [`fresh_token`] refreshes a grant by default.
pub const DEFAULT_SKEW: Duration = Duration::from_secs(60);

/// The result of a sign-in: the tokens of one MCP server and the client that got them.
///
/// It holds no authorization server metadata beyond the token endpoint, so a stored grant stays
/// small (Windows Credential Manager limits a credential to about 2.5 KB). `Debug` is written by
/// hand: no token or secret reaches a log line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The canonical resource of the MCP server. The store key comes from it.
    pub resource: String,
    /// The canonical URL of the MCP server the sign-in was for. Two servers on one origin can
    /// share a resource, so a lookup by URL ([`find_grant`]) must match this exactly. `None` in a
    /// grant stored before the field existed: it then serves only the URL equal to `resource`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    /// The issuer of the authorization server.
    pub issuer: String,
    /// The token endpoint of the authorization server.
    pub token_endpoint: String,
    /// The client id the grant was issued to.
    pub client_id: String,
    /// The client secret, when the client has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// Send the client secret in the request body, not in a Basic `Authorization` header.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret_in_body: bool,
    /// The exact redirect URI the client was registered with.
    pub redirect_uri: String,
    /// The access token.
    pub access_token: String,
    /// The refresh token, when the server issued one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// When the access token expires, in epoch milliseconds. `None` when the server gave no
    /// lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    /// The granted scope, space-separated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hidden = |set: bool| if set { "<redacted>" } else { "<none>" };
        f.debug_struct("Grant")
            .field("resource", &self.resource)
            .field("server_url", &self.server_url)
            .field("issuer", &self.issuer)
            .field("token_endpoint", &self.token_endpoint)
            .field("client_id", &self.client_id)
            .field("client_secret", &hidden(self.client_secret.is_some()))
            .field("redirect_uri", &self.redirect_uri)
            .field("access_token", &hidden(true))
            .field("refresh_token", &hidden(self.refresh_token.is_some()))
            .field("expires_at_ms", &self.expires_at_ms)
            .field("scope", &self.scope)
            .finish()
    }
}

impl Grant {
    /// Whether this grant was issued for the MCP server at `server_url`: its own
    /// [`Grant::server_url`] is the same canonical URL, or, in a grant that does not name one,
    /// its resource is.
    pub fn serves(&self, server_url: &str) -> bool {
        let Ok(wanted) = canonical_resource(server_url) else {
            return false;
        };
        match &self.server_url {
            Some(own) => canonical_resource(own).is_ok_and(|own| own == wanted),
            None => self.resource == wanted,
        }
    }

    /// Whether the access token expires within `skew` of `now_ms`. A grant with no expiry never
    /// does.
    pub fn expires_within(&self, now_ms: i64, skew: Duration) -> bool {
        self.expires_at_ms
            .is_some_and(|at| at <= now_ms.saturating_add(skew.as_millis() as i64))
    }

    /// The state of this grant at `now_ms`.
    pub fn state(&self, now_ms: i64) -> GrantState {
        match self.expires_at_ms {
            Some(at) if at <= now_ms && self.refresh_token.is_none() => GrantState::Expired,
            _ => GrantState::SignedIn,
        }
    }
}

/// What a stored grant is worth, without a network request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantState {
    /// A grant is stored, and its access token is valid or can be refreshed.
    SignedIn,
    /// A grant is stored, but its access token expired and it has no refresh token.
    Expired,
    /// No grant is stored.
    Missing,
}

/// Why a token is not available.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// No grant is stored for the resource.
    #[error("no sign-in is stored for this MCP server")]
    NoGrant,
    /// The grant cannot be used or refreshed. Only a new sign-in helps.
    #[error("the MCP server needs a new sign-in: {0}")]
    ReauthRequired(String),
    /// A failure that can go away: the network, the store, a server error.
    #[error(transparent)]
    Transient(#[from] anyhow::Error),
}

/// The current time in epoch milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// An access token for `resource` that is valid for at least `skew`.
///
/// Under the store's lock, it reads the grant again. When the access token expires within
/// `skew`, it refreshes the grant and saves it before it returns the new token. So a refresh
/// happens before expiry, never after a 401, and two processes never refresh one grant at the
/// same time.
pub fn fresh_token(
    store: &dyn GrantStore,
    resource: &str,
    skew: Duration,
) -> Result<String, AuthError> {
    let _lock = store.lock(resource)?;
    let grant = store.load(resource)?.ok_or(AuthError::NoGrant)?;
    if !grant.expires_within(now_ms(), skew) {
        return Ok(grant.access_token);
    }
    let fresh = refresh(&grant)?;
    store.save(&fresh)?;
    Ok(fresh.access_token)
}

/// An access token for `resource` after the MCP server refused `rejected` with HTTP 401.
///
/// Under the store's lock, it reads the grant again. When the stored token is no longer
/// `rejected` (another process refreshed it), it returns the stored token. Otherwise it
/// refreshes the grant, whatever its expiry, and saves it.
pub fn refresh_rejected(
    store: &dyn GrantStore,
    resource: &str,
    rejected: &str,
) -> Result<String, AuthError> {
    let _lock = store.lock(resource)?;
    let grant = store.load(resource)?.ok_or(AuthError::NoGrant)?;
    if grant.access_token != rejected {
        return Ok(grant.access_token);
    }
    let fresh = refresh(&grant)?;
    store.save(&fresh)?;
    Ok(fresh.access_token)
}

/// The resources a grant for the MCP server at `server_url` can be stored under, most likely
/// first: the canonical URL, then each shorter path down to the origin.
///
/// The protected-resource metadata names the canonical resource, and it can be a prefix of the
/// configured URL. This list lets a caller find a grant with no network request. A grant found
/// under one of them serves `server_url` only when [`Grant::serves`] says so.
pub fn resource_candidates(server_url: &str) -> Vec<String> {
    let Ok(mut current) = canonical_resource(server_url) else {
        return Vec::new();
    };
    let mut out = vec![current.clone()];
    let origin_len = url::Url::parse(&current)
        .map(|u| u.origin().ascii_serialization().len())
        .unwrap_or(current.len());
    current.truncate(current.find(['?', '#']).unwrap_or(current.len()));
    while let Some(cut) = current.rfind('/').filter(|&i| i >= origin_len) {
        current.truncate(cut);
        if !out.contains(&current) {
            out.push(current.clone());
        }
    }
    out
}

/// The grant stored for the MCP server at `server_url`, found with [`resource_candidates`] and
/// no network request. A grant of another server on the same origin is never returned: the
/// grant must [`Grant::serves`] `server_url`.
pub fn find_grant(store: &dyn GrantStore, server_url: &str) -> crate::Result<Option<Grant>> {
    for resource in resource_candidates(server_url) {
        if let Some(grant) = store.load(&resource)?
            && grant.serves(server_url)
        {
            return Ok(Some(grant));
        }
    }
    Ok(None)
}

/// The state of the grant stored for `resource`, without a network request.
pub fn grant_state(store: &dyn GrantStore, resource: &str) -> crate::Result<GrantState> {
    Ok(match store.load(resource)? {
        Some(grant) => grant.state(now_ms()),
        None => GrantState::Missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn grant(resource: &str) -> Grant {
        Grant {
            resource: resource.to_string(),
            server_url: Some(resource.to_string()),
            issuer: "https://as.example".into(),
            token_endpoint: "https://as.example/token".into(),
            client_id: "c".into(),
            client_secret: Some("client-s3cret".into()),
            secret_in_body: false,
            redirect_uri: "http://127.0.0.1:1/callback".into(),
            access_token: "access-s3cret".into(),
            refresh_token: Some("refresh-s3cret".into()),
            expires_at_ms: Some(10_000),
            scope: None,
        }
    }

    #[test]
    fn resource_candidates_walk_up_to_the_origin() {
        assert_eq!(
            resource_candidates("https://H.example/a/mcp/"),
            [
                "https://h.example/a/mcp",
                "https://h.example/a",
                "https://h.example"
            ]
        );
        assert_eq!(
            resource_candidates("https://h.example"),
            ["https://h.example"]
        );
        assert!(resource_candidates("not a url").is_empty());
    }

    #[test]
    fn a_grant_serves_only_its_own_server_url() {
        let mut g = grant("https://h.example");
        g.server_url = Some("https://h.example/a/mcp".into());
        assert!(g.serves("https://H.example/a/mcp/"));
        assert!(!g.serves("https://h.example/b/mcp"));
        assert!(!g.serves("https://h.example"));
        // A grant stored before `server_url` existed serves the URL of its resource only.
        g.server_url = None;
        assert!(g.serves("https://h.example/"));
        assert!(!g.serves("https://h.example/a/mcp"));
    }

    #[test]
    fn find_grant_never_returns_the_grant_of_another_server_on_the_origin() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = SecretGrantStore::new(
            Box::new(crate::credentials::MemorySecretStore::new()),
            dir.path(),
        );
        // The resource is the origin, shared by two servers. Only `a` signed in.
        let mut g = grant("https://h.example");
        g.server_url = Some("https://h.example/a/mcp".into());
        store.save(&g).unwrap();
        assert!(
            find_grant(&store, "https://h.example/a/mcp")
                .unwrap()
                .is_some()
        );
        assert!(
            find_grant(&store, "https://h.example/b/mcp")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn debug_hides_every_secret() {
        let shown = format!("{:?}", grant("https://mcp.example/mcp"));
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("https://mcp.example/mcp"), "{shown}");
    }

    #[test]
    fn expiry_and_state() {
        let mut g = grant("r");
        assert!(g.expires_within(9_000, Duration::from_secs(1)));
        assert!(!g.expires_within(8_000, Duration::from_millis(1_000)));
        assert_eq!(g.state(20_000), GrantState::SignedIn);
        g.refresh_token = None;
        assert_eq!(g.state(20_000), GrantState::Expired);
        g.expires_at_ms = None;
        assert!(!g.expires_within(i64::MAX - 1, DEFAULT_SKEW));
    }
}
