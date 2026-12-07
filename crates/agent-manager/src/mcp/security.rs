//! Who may call a loopback MCP server.
//!
//! A loopback listener is not private. Every local process can connect to it, and so can a web
//! page: a browser sends a `text/plain` `POST` to `127.0.0.1` with no preflight, and DNS
//! rebinding points a foreign host name at the loopback address. This module is the guard
//! against both. It is core — no feature, no HTTP stack — so an embedder that runs its own
//! listener checks requests with the same rules [`super::server`] uses.
//!
//! The rules, in the order [`McpSecurity::authorize`] applies them:
//!
//! 1. **Host.** The `Host` header must name the loopback listener: `127.0.0.1:<port>` or
//!    `localhost:<port>`. A rebinding attack sends the attacker's host name, so it fails here.
//! 2. **Origin.** A request with an `Origin` header comes from a browser. It is refused unless
//!    the origin is in [`McpSecurity::allowed_origins`]. A harness sends no `Origin`.
//! 3. **Token.** The request must carry `Authorization: Bearer <token>`. The token is a fresh
//!    256-bit value from the OS random source, unless the embedder supplies one or turns it off.
//!
//! Rules 1 and 2 refuse with **403**. Rule 3 refuses with **401**. Neither is a JSON-RPC error:
//! the server did not hear the request, so it does not answer it.

/// Where an MCP server's bearer token comes from.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum McpToken {
    /// A fresh random token for each server instance ([`new_token`]). The default.
    #[default]
    Random,
    /// A token the embedder supplies.
    Fixed(String),
    /// No token. Any local caller that passes the host and origin checks is served.
    Off,
}

impl std::fmt::Debug for McpToken {
    /// A token is a credential, so it never reaches a log line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Random => f.write_str("Random"),
            Self::Fixed(_) => f.write_str("Fixed(<redacted>)"),
            Self::Off => f.write_str("Off"),
        }
    }
}

/// The request policy of a loopback MCP server. [`Default`] is the safe policy: a random token,
/// the host check on, and every `Origin` refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSecurity {
    /// Where the bearer token comes from.
    pub token: McpToken,
    /// Accept only a `Host` header that names the loopback listener.
    pub check_host: bool,
    /// The `Origin` values that are accepted, compared exactly. Empty refuses every request
    /// that carries an `Origin`.
    pub allowed_origins: Vec<String>,
}

impl Default for McpSecurity {
    fn default() -> Self {
        Self {
            token: McpToken::Random,
            check_host: true,
            allowed_origins: Vec::new(),
        }
    }
}

/// The headers [`McpSecurity::authorize`] reads from one request.
#[derive(Debug, Clone, Copy, Default)]
pub struct RequestHeaders<'a> {
    /// The `Host` header.
    pub host: Option<&'a str>,
    /// The `Origin` header. A browser sends it, a harness does not.
    pub origin: Option<&'a str>,
    /// The `Authorization` header, which carries `Bearer <token>`.
    pub authorization: Option<&'a str>,
}

impl<'a> RequestHeaders<'a> {
    /// Pick the three headers out of a request's `(name, value)` pairs. Names compare
    /// case-insensitively. The first header of each name wins.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut headers = Self::default();
        for (name, value) in pairs {
            let slot = if name.eq_ignore_ascii_case("host") {
                &mut headers.host
            } else if name.eq_ignore_ascii_case("origin") {
                &mut headers.origin
            } else if name.eq_ignore_ascii_case("authorization") {
                &mut headers.authorization
            } else {
                continue;
            };
            slot.get_or_insert(value);
        }
        headers
    }
}

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// The `Host` header is missing or does not name the loopback listener.
    BadHost,
    /// The request carries an `Origin` that is not allowed.
    ForeignOrigin,
    /// The request carries no bearer token.
    MissingToken,
    /// The request carries a bearer token that does not match.
    WrongToken,
}

impl Reject {
    /// The HTTP status to answer with: 403 for the host and origin checks, 401 for the token.
    pub fn status(self) -> u16 {
        match self {
            Self::BadHost | Self::ForeignOrigin => 403,
            Self::MissingToken | Self::WrongToken => 401,
        }
    }
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadHost => "the Host header does not name this loopback listener",
            Self::ForeignOrigin => "the request comes from an origin that is not allowed",
            Self::MissingToken => "the request carries no bearer token",
            Self::WrongToken => "the bearer token does not match",
        })
    }
}

impl std::error::Error for Reject {}

impl McpSecurity {
    /// The policy with no token and no checks. Only for a caller that has its own protection.
    pub fn open() -> Self {
        Self {
            token: McpToken::Off,
            check_host: false,
            allowed_origins: Vec::new(),
        }
    }

    /// The token one server instance expects: a fresh one for [`McpToken::Random`], the
    /// embedder's for [`McpToken::Fixed`], none for [`McpToken::Off`].
    pub fn issue_token(&self) -> Option<String> {
        match &self.token {
            McpToken::Random => Some(new_token()),
            McpToken::Fixed(token) => Some(token.clone()),
            McpToken::Off => None,
        }
    }

    /// Check one request against this policy. `expected` is the token the server issued
    /// ([`Self::issue_token`]), `None` when the token is off. `port` is the port the listener is
    /// bound on.
    pub fn authorize(
        &self,
        expected: Option<&str>,
        port: u16,
        request: &RequestHeaders<'_>,
    ) -> Result<(), Reject> {
        if self.check_host
            && !request
                .host
                .is_some_and(|host| is_loopback_host(host, port))
        {
            return Err(Reject::BadHost);
        }
        if let Some(origin) = request.origin
            && !self.allowed_origins.iter().any(|allowed| allowed == origin)
        {
            return Err(Reject::ForeignOrigin);
        }
        let Some(expected) = expected else {
            return Ok(());
        };
        let presented = request
            .authorization
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.trim())
            .filter(|token| !token.is_empty())
            .ok_or(Reject::MissingToken)?;
        if constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
            Ok(())
        } else {
            Err(Reject::WrongToken)
        }
    }
}

/// A fresh bearer token: 256 bits from the OS random source, as 64 lowercase hex digits.
///
/// Panics only when the OS random source fails, which leaves no safe token to issue.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source failed");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The `Authorization` header value that carries `token`.
pub fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

/// `host` is `127.0.0.1:<port>` or `localhost:<port>`.
fn is_loopback_host(host: &str, port: u16) -> bool {
    let Some((name, given)) = host.trim().rsplit_once(':') else {
        return false;
    };
    given.parse::<u16>() == Ok(port)
        && (name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost"))
}

/// Compare two byte strings in time that depends only on their lengths.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 4242;

    fn request<'a>(
        host: Option<&'a str>,
        origin: Option<&'a str>,
        auth: Option<&'a str>,
    ) -> RequestHeaders<'a> {
        RequestHeaders {
            host,
            origin,
            authorization: auth,
        }
    }

    #[test]
    fn a_good_token_on_a_loopback_host_passes() {
        let policy = McpSecurity::default();
        let token = policy.issue_token().unwrap();
        let auth = bearer(&token);
        for host in ["127.0.0.1:4242", "localhost:4242", "LOCALHOST:4242"] {
            assert_eq!(
                policy.authorize(Some(&token), PORT, &request(Some(host), None, Some(&auth))),
                Ok(())
            );
        }
        let lower = format!("bearer {token}");
        assert_eq!(
            policy.authorize(
                Some(&token),
                PORT,
                &request(Some("127.0.0.1:4242"), None, Some(&lower))
            ),
            Ok(())
        );
    }

    #[test]
    fn a_missing_or_wrong_token_is_401() {
        let policy = McpSecurity::default();
        let token = policy.issue_token().unwrap();
        let host = Some("127.0.0.1:4242");
        let missing = policy.authorize(Some(&token), PORT, &request(host, None, None));
        assert_eq!(missing, Err(Reject::MissingToken));
        assert_eq!(missing.unwrap_err().status(), 401);
        let basic = format!("Basic {token}");
        assert_eq!(
            policy.authorize(Some(&token), PORT, &request(host, None, Some(&basic))),
            Err(Reject::MissingToken)
        );
        let wrong = bearer(&new_token());
        let refused = policy.authorize(Some(&token), PORT, &request(host, None, Some(&wrong)));
        assert_eq!(refused, Err(Reject::WrongToken));
        assert_eq!(refused.unwrap_err().status(), 401);
    }

    #[test]
    fn a_foreign_or_missing_host_is_403() {
        let policy = McpSecurity::default();
        let token = policy.issue_token().unwrap();
        let auth = bearer(&token);
        for host in [
            None,
            Some("evil.example:4242"),
            Some("127.0.0.1:4243"),
            Some("127.0.0.1"),
            Some("localhost.evil.example:4242"),
        ] {
            let refused = policy.authorize(Some(&token), PORT, &request(host, None, Some(&auth)));
            assert_eq!(refused, Err(Reject::BadHost), "host {host:?}");
            assert_eq!(refused.unwrap_err().status(), 403);
        }
    }

    #[test]
    fn an_origin_is_403_unless_allowed() {
        let mut policy = McpSecurity::default();
        let token = policy.issue_token().unwrap();
        let auth = bearer(&token);
        let sent = request(
            Some("127.0.0.1:4242"),
            Some("https://evil.example"),
            Some(&auth),
        );
        assert_eq!(
            policy.authorize(Some(&token), PORT, &sent),
            Err(Reject::ForeignOrigin)
        );
        policy.allowed_origins = vec!["https://evil.example".to_string()];
        assert_eq!(policy.authorize(Some(&token), PORT, &sent), Ok(()));
    }

    #[test]
    fn the_token_can_be_fixed_or_turned_off() {
        let fixed = McpSecurity {
            token: McpToken::Fixed("s3cret".to_string()),
            ..Default::default()
        };
        assert_eq!(fixed.issue_token().as_deref(), Some("s3cret"));
        assert!(!format!("{fixed:?}").contains("s3cret"));

        let off = McpSecurity {
            token: McpToken::Off,
            ..Default::default()
        };
        assert_eq!(off.issue_token(), None);
        assert_eq!(
            off.authorize(None, PORT, &request(Some("localhost:4242"), None, None)),
            Ok(())
        );
        // The host check still holds with the token off.
        assert_eq!(
            off.authorize(None, PORT, &request(Some("evil.example:4242"), None, None)),
            Err(Reject::BadHost)
        );

        let open = McpSecurity::open();
        assert_eq!(
            open.authorize(None, PORT, &request(None, None, None)),
            Ok(())
        );
    }

    #[test]
    fn tokens_are_fresh_256_bit_hex() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn headers_are_picked_case_insensitively() {
        let headers = RequestHeaders::from_pairs([
            ("HOST", "127.0.0.1:1"),
            ("Content-Type", "application/json"),
            ("authorization", "Bearer x"),
            ("Origin", "null"),
        ]);
        assert_eq!(headers.host, Some("127.0.0.1:1"));
        assert_eq!(headers.authorization, Some("Bearer x"));
        assert_eq!(headers.origin, Some("null"));
    }
}
