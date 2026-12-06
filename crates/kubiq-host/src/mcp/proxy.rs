//! The proxy route: a remote MCP server that needs a sign-in, reached through the listener (`D248`).
//!
//! ```text
//! POST|GET|DELETE /proxy/<agent-key>/<server-id>
//! ```
//!
//! A harness never holds the upstream's OAuth token. Its run is composed with this path and the
//! agent's own bearer, and the listener forwards each request to the upstream with a fresh token
//! from the [`ProxyTarget`]. So a harness never starts its own MCP sign-in, and a token never
//! reaches a harness's configuration file.
//!
//! **The checks are the listener's, but a refusal is a 403, never a 401.** A 401 from an MCP
//! server tells the client to start its own OAuth flow, which is exactly what this route exists to
//! prevent. The upstream's `WWW-Authenticate` is never forwarded, and no `/.well-known/*` path is
//! served or forwarded.
//!
//! **A token that cannot be had is a JSON-RPC error.** [`NEEDS_SIGN_IN`] (`-32001`) names the
//! server, and [`ProxyTarget::on_auth_failure`] lets the host tell the windows. An upstream 401 is
//! retried once with a refreshed token first.
//!
//! **An event stream is relayed one event at a time.** `tiny_http`'s chunked writer holds up to
//! 8 KiB before it writes, so a streamed response is written by hand on the raw connection:
//! one chunk per event, flushed. Each proxied request runs on a thread of its own, at most
//! [`MAX_STREAMS`] for one agent key.
//!
//! **The legacy SSE transport** (`McpTransport::Sse`) is a `GET` stream whose first `endpoint`
//! event names where to `POST`. That event is rewritten to this route with the upstream path in a
//! `u` query parameter, and only a same-origin endpoint is accepted.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use super::registry::Registry;
use crate::connectors::flow::{decode, encode};

/// The first path segment of a proxy route.
pub const PREFIX: &str = "proxy";

/// How many proxied requests one agent key may have in flight. A request beyond it is refused with
/// a 429, so a looping harness cannot hold every thread of the host.
pub const MAX_STREAMS: usize = 8;

/// The JSON-RPC error code that says a server needs a sign-in. In the range JSON-RPC leaves to the
/// server, and the code the `am mcp bridge` answers with too (`D247`).
pub const NEEDS_SIGN_IN: i64 = -32001;

/// How long the upstream has to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one read from the upstream may wait. Long, because a tool call can run for minutes
/// before its answer, and an event stream can be quiet for as long.
const READ_TIMEOUT: Duration = Duration::from_secs(600);
/// How long one write to the upstream may take.
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest request body and the largest JSON response this route relays.
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// The request headers that go to the upstream as the client sent them. Anything else, the
/// client's `Authorization` first, is dropped.
const FORWARDED: [&str; 5] = [
    "Accept",
    "Content-Type",
    "Mcp-Session-Id",
    "MCP-Protocol-Version",
    "Last-Event-ID",
];

/// How a remote server speaks MCP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpstreamTransport {
    /// Streamable HTTP: every method on one URL.
    Http,
    /// The legacy SSE transport: a `GET` stream that names a `POST` endpoint.
    Sse,
}

/// Where one `(agent key, server)` pair goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub url: String,
    pub transport: UpstreamTransport,
}

/// Why no token could be had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyAuthError {
    /// The grant is missing or cannot be refreshed without the user. The text says why.
    NeedsSignIn(String),
    /// The refresh failed for a reason that can go away: no network, a server error.
    Transient(String),
}

/// The source of upstream tokens. The host's grant store implements it (`G144`).
///
/// Called on the proxy's own threads, never on the coordinator's, so a refresh may talk to the
/// network.
pub trait ProxyTarget: Send + Sync {
    /// A token for `server` as `key` reaches it. `rejected` is true when the upstream refused the
    /// last token: the target refreshes rather than answering the same one.
    fn token(
        &self,
        key: &str,
        server: &str,
        upstream: &Upstream,
        rejected: bool,
    ) -> Result<String, ProxyAuthError>;

    /// The proxy answered `key` with [`NEEDS_SIGN_IN`] for `server`. The host tells the windows.
    fn on_auth_failure(&self, key: &str, server: &str, reason: &str);
}

/// A proxy path, read off a request URL.
#[derive(Debug, PartialEq, Eq)]
pub struct Route {
    pub key: String,
    pub server: String,
    /// The legacy transport's `POST` endpoint path, from the `u` query parameter.
    pub endpoint: Option<String>,
}

/// Read `/proxy/<key>/<server>[?u=<path>]` off a request URL. `None` for anything else, a path
/// with a `.well-known` segment included.
pub fn route(url: &str) -> Option<Route> {
    let (path, query) = match url.split('#').next().unwrap_or(url).split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (url.split('#').next().unwrap_or(url), None),
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let [prefix, key, server] = segments.as_slice() else {
        return None;
    };
    if *prefix != PREFIX || key.starts_with('.') || server.starts_with('.') {
        return None;
    }
    let endpoint = query.and_then(|query| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == "u")
            .map(|(_, value)| decode(value))
    });
    Some(Route {
        key: key.to_string(),
        server: server.to_string(),
        endpoint,
    })
}

/// Whether `url` is a proxy path at all, well-formed or not.
pub fn is_proxy_path(url: &str) -> bool {
    url.trim_start_matches('/')
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|first| first == PREFIX)
}

/// Whether a path asks for OAuth metadata, which this listener never serves or forwards.
pub fn is_well_known(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or(url)
        .split('/')
        .any(|segment| segment == ".well-known")
}

/// Serve one proxied request that passed the listener's checks, on a thread of its own.
///
/// The slot for `key` is taken here and given back when the thread ends. A request beyond
/// [`MAX_STREAMS`] is answered with a 429 at once.
pub fn spawn(
    request: tiny_http::Request,
    route: Route,
    upstream: Upstream,
    target: Arc<dyn ProxyTarget>,
    registry: &Registry,
) {
    if !registry.claim_stream(&route.key, MAX_STREAMS) {
        tracing::debug!(agent = %route.key, mcp = %route.server, "a proxied MCP request was refused: too many in flight");
        let _ = request.respond(tiny_http::Response::empty(429));
        return;
    }
    let slot = Slot {
        registry: registry.clone(),
        key: route.key.clone(),
    };
    let spawned = std::thread::Builder::new()
        .name("kubiq-mcp-proxy".to_string())
        .spawn(move || {
            let _slot = slot;
            forward(request, &route, &upstream, target.as_ref());
        });
    if let Err(error) = spawned {
        // The request went into the closure and is dropped with it, which closes the connection.
        tracing::error!(
            "a proxied MCP request could not be served on a thread of its own: {error}"
        );
    }
}

/// One proxied request in flight, given back on drop.
struct Slot {
    registry: Registry,
    key: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.registry.release_stream(&self.key);
    }
}

fn forward(
    mut request: tiny_http::Request,
    route: &Route,
    upstream: &Upstream,
    target: &dyn ProxyTarget,
) {
    let method = request.method().as_str().to_ascii_uppercase();
    let post = method == "POST";
    let mut body = Vec::new();
    if post && let Err(error) = request.as_reader().take(MAX_BODY).read_to_end(&mut body) {
        let _ = request.respond(rpc_response(
            400,
            &rpc_error(Value::Null, -32700, &error.to_string()),
        ));
        return;
    }
    // The id the answer must carry when this route answers in the upstream's place.
    let id = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|parsed| parsed.get("id").cloned())
        .unwrap_or(Value::Null);

    let Some(url) = target_url(upstream, &method, route.endpoint.as_deref()) else {
        let _ = request.respond(tiny_http::Response::empty(404));
        return;
    };
    let headers: Vec<(String, String)> = FORWARDED
        .iter()
        .filter_map(|name| header(&request, name).map(|value| (name.to_string(), value)))
        .collect();

    let mut rejected = false;
    let response = loop {
        let token = match target.token(&route.key, &route.server, upstream, rejected) {
            Ok(token) => token,
            Err(ProxyAuthError::NeedsSignIn(reason)) => {
                return needs_sign_in(request, route, target, id, post, &reason);
            }
            Err(ProxyAuthError::Transient(reason)) => {
                let message = format!("MCP server {} could not be reached: {reason}", route.server);
                let status = if post { 200 } else { 502 };
                let _ = request.respond(rpc_response(status, &rpc_error(id, -32603, &message)));
                return;
            }
        };
        let mut call = agent().request(&method, &url);
        for (name, value) in &headers {
            call = call.set(name, value);
        }
        call = call.set("Authorization", &format!("Bearer {token}"));
        let sent = if post {
            call.send_bytes(&body)
        } else {
            call.call()
        };
        let answered = match sent {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(error)) => {
                let message = format!("MCP server {} did not answer: {error}", route.server);
                let status = if post { 200 } else { 502 };
                let _ = request.respond(rpc_response(status, &rpc_error(id, -32603, &message)));
                return;
            }
        };
        match answered.status() {
            401 if !rejected => rejected = true,
            401 => {
                let reason = "the server refused the refreshed token";
                return needs_sign_in(request, route, target, id, post, reason);
            }
            403 if answered
                .header("WWW-Authenticate")
                .is_some_and(|value| value.contains("insufficient_scope")) =>
            {
                let reason = "the server asks for a scope the grant does not hold";
                return needs_sign_in(request, route, target, id, post, reason);
            }
            _ => break answered,
        }
    };

    let events = response
        .header("Content-Type")
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"));
    if events {
        let rewrite =
            (upstream.transport == UpstreamTransport::Sse && method == "GET").then(|| Rewrite {
                upstream: upstream.url.clone(),
                proxy: format!("/{PREFIX}/{}/{}", route.key, route.server),
            });
        stream(request, response, rewrite.as_ref());
    } else {
        relay(request, response);
    }
}

/// The upstream URL for one method. The streamable transport takes every method on its one URL.
/// The legacy transport streams on its URL and takes a `POST` on the endpoint it named, joined to
/// its own origin, so a `POST` can never leave that origin.
fn target_url(upstream: &Upstream, method: &str, endpoint: Option<&str>) -> Option<String> {
    match (upstream.transport, method) {
        (UpstreamTransport::Http, _) => Some(upstream.url.clone()),
        (UpstreamTransport::Sse, "GET") => Some(upstream.url.clone()),
        (UpstreamTransport::Sse, "POST") => {
            let path = endpoint?;
            if !path.starts_with('/') || path.starts_with("//") || is_well_known(path) {
                return None;
            }
            Some(format!(
                "{}{path}",
                kubiq_proto::connectors::origin(&upstream.url)?
            ))
        }
        _ => None,
    }
}

/// Answer in the upstream's place: the server needs a sign-in. A `POST` gets the JSON-RPC error
/// with a 200, so the harness reads it as the answer to its call. A stream or a `DELETE` gets a
/// 403 with the same body.
fn needs_sign_in(
    request: tiny_http::Request,
    route: &Route,
    target: &dyn ProxyTarget,
    id: Value,
    post: bool,
    reason: &str,
) {
    tracing::info!(agent = %route.key, mcp = %route.server, "an MCP server needs a sign-in: {reason}");
    target.on_auth_failure(&route.key, &route.server, reason);
    let message = format!("MCP server {} needs a sign-in", route.server);
    let status = if post { 200 } else { 403 };
    let _ = request.respond(rpc_response(
        status,
        &rpc_error(id, NEEDS_SIGN_IN, &message),
    ));
}

/// Relay a response that is not a stream: its status, its body, its `Content-Type` and its
/// `Mcp-Session-Id`. Nothing else, `WWW-Authenticate` above all.
fn relay(request: tiny_http::Request, response: ureq::Response) {
    let status = response.status();
    let kept = kept_headers(&response);
    let mut body = Vec::new();
    if let Err(error) = response.into_reader().take(MAX_BODY).read_to_end(&mut body) {
        tracing::debug!("an MCP upstream response could not be read: {error}");
        let _ = request.respond(tiny_http::Response::empty(502));
        return;
    }
    let mut answer = tiny_http::Response::from_data(body).with_status_code(status);
    for (name, value) in kept {
        if let Ok(header) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()) {
            answer.add_header(header);
        }
    }
    let _ = request.respond(answer);
}

fn kept_headers(response: &ureq::Response) -> Vec<(&'static str, String)> {
    ["Content-Type", "Mcp-Session-Id"]
        .into_iter()
        .filter_map(|name| response.header(name).map(|value| (name, value.to_string())))
        .collect()
}

/// How the legacy transport's `endpoint` event is rewritten.
struct Rewrite {
    /// The upstream SSE URL the endpoint is resolved against.
    upstream: String,
    /// This route's own path, which the rewritten endpoint names.
    proxy: String,
}

/// Relay an event stream, one event at a time, each flushed as it is complete.
///
/// Written by hand on the raw connection, in HTTP/1.1 chunked framing, because `tiny_http`'s own
/// chunked writer buffers 8 KiB before it writes anything (module header). The stream ends when
/// the upstream ends it or the client goes.
fn stream(request: tiny_http::Request, response: ureq::Response, rewrite: Option<&Rewrite>) {
    let status = response.status();
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\n",
        reason(status)
    );
    for (name, value) in kept_headers(&response) {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");

    let mut out = request.into_writer();
    if out
        .write_all(head.as_bytes())
        .and_then(|()| out.flush())
        .is_err()
    {
        return;
    }
    let mut lines = BufReader::new(response.into_reader());
    let mut event = String::new();
    loop {
        let mut line = String::new();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let blank = line.trim_end_matches(['\r', '\n']).is_empty();
        event.push_str(&line);
        if !blank {
            continue;
        }
        let ready = match rewrite {
            Some(rewrite) => match rewrite_endpoint(&event, rewrite) {
                Some(ready) => ready,
                None => {
                    tracing::warn!(
                        "an MCP upstream named an endpoint on another origin; the stream was closed"
                    );
                    break;
                }
            },
            None => std::mem::take(&mut event),
        };
        event.clear();
        if chunk(&mut out, ready.as_bytes()).is_err() {
            return;
        }
    }
    if !event.is_empty() {
        let _ = chunk(&mut out, event.as_bytes());
    }
    let _ = out.write_all(b"0\r\n\r\n").and_then(|()| out.flush());
}

/// One chunk, flushed.
fn chunk(out: &mut dyn Write, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    write!(out, "{:x}\r\n", bytes.len())?;
    out.write_all(bytes)?;
    out.write_all(b"\r\n")?;
    out.flush()
}

/// The event as it goes to the client. An `endpoint` event names this route, with the upstream
/// path in `u`. `None` when the endpoint is on another origin, which ends the stream.
fn rewrite_endpoint(event: &str, rewrite: &Rewrite) -> Option<String> {
    let is_endpoint = event
        .lines()
        .any(|line| line.trim_end() == "event: endpoint" || line.trim_end() == "event:endpoint");
    if !is_endpoint {
        return Some(event.to_string());
    }
    let data: Vec<&str> = event
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|value| value.strip_prefix(' ').unwrap_or(value))
        .collect();
    let path = resolve(&rewrite.upstream, data.join("\n").trim())?;
    Some(format!(
        "event: endpoint\ndata: {}?u={}\n\n",
        rewrite.proxy,
        encode(&path)
    ))
}

/// Resolve an `endpoint` against the SSE URL it came from, to a path on the same origin. An
/// absolute URL on another origin is `None`.
fn resolve(base: &str, endpoint: &str) -> Option<String> {
    if endpoint.contains("://") {
        let origin = kubiq_proto::connectors::origin(endpoint)?;
        if Some(origin) != kubiq_proto::connectors::origin(base) {
            return None;
        }
        let rest = endpoint.split_once("://")?.1;
        let path = rest.find('/').map_or("/", |at| &rest[at..]);
        return Some(path.to_string());
    }
    if endpoint.starts_with("//") {
        return None;
    }
    if endpoint.starts_with('/') {
        return Some(endpoint.to_string());
    }
    // A relative path is resolved against the SSE URL's own folder.
    let rest = base.split_once("://")?.1;
    let path = rest.find('/').map_or("/", |at| &rest[at..]);
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let folder = &path[..=path.rfind('/').unwrap_or(0)];
    Some(format!("{folder}{endpoint}"))
}

fn header(request: &tiny_http::Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|header| header.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str().to_string())
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn rpc_response(status: u16, body: &Value) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    let content_type =
        tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
            .expect("a static header is valid");
    tiny_http::Response::from_data(bytes)
        .with_status_code(status)
        .with_header(content_type)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        _ => "Status",
    }
}

/// The one HTTP client of the route: redirects off, so a token never follows a redirect to
/// another host, and the timeouts above.
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .build()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_route_reads_its_key_server_and_endpoint() {
        assert_eq!(
            route("/proxy/k1/linear?u=%2Fmessages%3Fs%3D1"),
            Some(Route {
                key: "k1".into(),
                server: "linear".into(),
                endpoint: Some("/messages?s=1".into()),
            })
        );
        assert_eq!(route("/proxy/k1"), None);
        assert_eq!(route("/proxy/k1/linear/extra"), None);
        assert_eq!(route("/proxy/k1/.well-known"), None);
        assert!(is_well_known(
            "/.well-known/oauth-protected-resource/proxy/k/s"
        ));
    }

    #[test]
    fn an_endpoint_resolves_on_the_same_origin_only() {
        let base = "https://mcp.example/v1/sse";
        assert_eq!(
            resolve(base, "/v1/messages?s=1").as_deref(),
            Some("/v1/messages?s=1")
        );
        assert_eq!(
            resolve(base, "messages?s=1").as_deref(),
            Some("/v1/messages?s=1")
        );
        assert_eq!(
            resolve(base, "https://mcp.example/m?s=2").as_deref(),
            Some("/m?s=2")
        );
        assert_eq!(resolve(base, "https://evil.example/m"), None);
        assert_eq!(resolve(base, "//evil.example/m"), None);
    }

    #[test]
    fn a_legacy_post_goes_to_the_upstream_origin_and_nowhere_else() {
        let upstream = Upstream {
            url: "https://mcp.example/v1/sse".into(),
            transport: UpstreamTransport::Sse,
        };
        assert_eq!(
            target_url(&upstream, "POST", Some("/v1/messages?s=1")).as_deref(),
            Some("https://mcp.example/v1/messages?s=1")
        );
        assert_eq!(
            target_url(&upstream, "POST", Some("//evil.example/x")),
            None
        );
        assert_eq!(target_url(&upstream, "POST", Some("/.well-known/x")), None);
        assert_eq!(target_url(&upstream, "POST", None), None);
        assert_eq!(target_url(&upstream, "DELETE", None), None);
    }

    // ── the route, end to end: the real listener in front of a `tiny_http` upstream ──

    use std::sync::Mutex;
    use std::sync::mpsc;

    use kubiq_proto::bus;

    const KEY: &str = "01JBPROXYAGENTULID0000000";
    const SERVER: &str = "remote";
    const TOKEN: &str = "test-token";

    /// A token source that answers `old`, then `new` once the upstream refused, or no grant at all.
    #[derive(Default)]
    struct Target {
        no_grant: bool,
        asked: Mutex<Vec<bool>>,
        failures: Mutex<Vec<String>>,
    }

    impl ProxyTarget for Target {
        fn token(
            &self,
            _key: &str,
            _server: &str,
            _upstream: &Upstream,
            rejected: bool,
        ) -> Result<String, ProxyAuthError> {
            self.asked.lock().unwrap().push(rejected);
            if self.no_grant {
                return Err(ProxyAuthError::NeedsSignIn("no grant is stored".into()));
            }
            Ok(if rejected { "new" } else { "old" }.to_string())
        }

        fn on_auth_failure(&self, _key: &str, server: &str, _reason: &str) {
            self.failures.lock().unwrap().push(server.to_string());
        }
    }

    type Handler = Arc<dyn Fn(tiny_http::Request) + Send + Sync>;

    /// A mock upstream: every request on a thread of its own, so a stream does not hold back a
    /// `POST`. Answers its base URL.
    fn upstream(handler: impl Fn(tiny_http::Request) + Send + Sync + 'static) -> String {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("the upstream binds");
        let port = server.server_addr().to_ip().expect("an IP").port();
        let handler: Handler = Arc::new(handler);
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || handler(request));
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// The listener, with one agent whose `SERVER` goes to `url`.
    fn proxied(
        url: &str,
        transport: UpstreamTransport,
        target: Arc<Target>,
    ) -> (super::super::Serving, bus::Hub, bus::HostEnd) {
        let (hub, host) = bus::hub();
        let registry = Registry::new();
        registry.set_token(KEY, TOKEN);
        registry.set_upstream(
            KEY,
            SERVER,
            Upstream {
                url: url.to_string(),
                transport,
            },
        );
        registry.set_proxy_target(target);
        let serving = super::super::server::start(
            registry,
            host.voice(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Vec::new(),
        )
        .expect("the listener binds");
        (serving, hub, host)
    }

    fn proxy_url(serving: &super::super::Serving) -> String {
        format!("{}/{PREFIX}/{KEY}/{SERVER}", serving.base_url())
    }

    fn authed(method: &str, url: &str) -> ureq::Request {
        ureq::request(method, url)
            .timeout(Duration::from_secs(5))
            .set("Authorization", &format!("Bearer {TOKEN}"))
    }

    fn answered(result: Result<ureq::Response, ureq::Error>) -> ureq::Response {
        match result {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(error) => panic!("the request failed outright: {error}"),
        }
    }

    fn bearer(request: &tiny_http::Request) -> Option<String> {
        header(request, "Authorization")
    }

    fn json(
        status: u16,
        body: &Value,
        session: Option<&str>,
    ) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
        let mut response = rpc_response(status, body);
        response.add_header(
            tiny_http::Header::from_bytes(&b"WWW-Authenticate"[..], &b"Bearer realm=\"x\""[..])
                .unwrap(),
        );
        if let Some(session) = session {
            response.add_header(
                tiny_http::Header::from_bytes(&b"Mcp-Session-Id"[..], session.as_bytes()).unwrap(),
            );
        }
        response
    }

    /// Write a streamed answer by hand, one flushed chunk per event, as the proxy itself does.
    fn events(request: tiny_http::Request, each: impl IntoIterator<Item = String>) {
        let mut out = request.into_writer();
        out.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
        )
        .unwrap();
        out.flush().unwrap();
        for event in each {
            if chunk(&mut out, event.as_bytes()).is_err() {
                return;
            }
        }
        let _ = out.write_all(b"0\r\n\r\n").and_then(|()| out.flush());
    }

    #[test]
    fn a_json_answer_is_relayed_with_its_session_and_without_www_authenticate() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let held = Arc::clone(&seen);
        let url = upstream(move |mut request| {
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            held.lock().unwrap().push((
                bearer(&request),
                header(&request, "Mcp-Session-Id"),
                header(&request, "MCP-Protocol-Version"),
            ));
            let echoed: Value = serde_json::from_str(&body).unwrap();
            let _ = request.respond(json(
                200,
                &json!({"jsonrpc": "2.0", "id": echoed["id"], "result": {}}),
                Some("s1"),
            ));
        });
        let target = Arc::new(Target::default());
        let (serving, _hub, _host) = proxied(&url, UpstreamTransport::Http, Arc::clone(&target));

        let first = answered(
            authed("POST", &proxy_url(&serving))
                .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"})),
        );
        assert_eq!(first.status(), 200);
        assert_eq!(first.header("Mcp-Session-Id"), Some("s1"));
        assert_eq!(first.header("WWW-Authenticate"), None);
        let body: Value = first.into_json().unwrap();
        assert_eq!(body["id"], 1);

        let second = answered(
            authed("POST", &proxy_url(&serving))
                .set("Mcp-Session-Id", "s1")
                .set("MCP-Protocol-Version", "2025-06-18")
                .send_json(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
        );
        assert_eq!(second.status(), 200);
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0], (Some("Bearer old".into()), None, None));
        assert_eq!(
            seen[1],
            (
                Some("Bearer old".into()),
                Some("s1".into()),
                Some("2025-06-18".into())
            )
        );
    }

    #[test]
    fn an_event_stream_is_relayed_one_event_at_a_time() {
        let (release, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let url = upstream(move |request| {
            let wait = wait.lock().unwrap();
            let first = "event: message\ndata: {\"n\":1}\n\n".to_string();
            let second = "event: message\ndata: {\"n\":2}\n\n".to_string();
            // The second event is held until the client has read the first: a proxy that buffers
            // would never let the client see the first, and the test would time out.
            let staged = std::iter::once(first).chain(std::iter::once_with(|| {
                let _ = wait.recv_timeout(Duration::from_secs(5));
                second
            }));
            events(request, staged);
        });
        let (serving, _hub, _host) =
            proxied(&url, UpstreamTransport::Http, Arc::new(Target::default()));

        let response = answered(
            authed("POST", &proxy_url(&serving))
                .set("Accept", "application/json, text/event-stream")
                .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call"})),
        );
        assert_eq!(response.header("Content-Type"), Some("text/event-stream"));
        let mut lines = BufReader::new(response.into_reader());
        let mut line = String::new();
        lines.read_line(&mut line).unwrap();
        assert_eq!(line, "event: message\n");
        line.clear();
        lines.read_line(&mut line).unwrap();
        assert_eq!(line, "data: {\"n\":1}\n");
        release.send(()).unwrap();
        let mut rest = String::new();
        lines.read_to_string(&mut rest).unwrap();
        assert!(rest.contains("data: {\"n\":2}"), "{rest}");
    }

    #[test]
    fn an_upstream_401_is_retried_once_with_a_refreshed_token() {
        let url = upstream(|request| {
            let status = if bearer(&request).as_deref() == Some("Bearer new") {
                200
            } else {
                401
            };
            let _ = request.respond(json(
                status,
                &json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
                None,
            ));
        });
        let target = Arc::new(Target::default());
        let (serving, _hub, _host) = proxied(&url, UpstreamTransport::Http, Arc::clone(&target));

        let response = answered(
            authed("POST", &proxy_url(&serving))
                .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        );
        assert_eq!(response.status(), 200);
        assert_eq!(*target.asked.lock().unwrap(), vec![false, true]);
        assert!(target.failures.lock().unwrap().is_empty());
    }

    #[test]
    fn a_missing_grant_is_a_json_rpc_error_and_the_host_is_told() {
        let url = upstream(|request| {
            let _ = request.respond(tiny_http::Response::empty(500));
        });
        let target = Arc::new(Target {
            no_grant: true,
            ..Target::default()
        });
        let (serving, _hub, _host) = proxied(&url, UpstreamTransport::Http, Arc::clone(&target));

        let response = answered(
            authed("POST", &proxy_url(&serving))
                .send_json(json!({"jsonrpc": "2.0", "id": 7, "method": "initialize"})),
        );
        assert_eq!(response.status(), 200);
        let body: Value = response.into_json().unwrap();
        assert_eq!(body["id"], 7);
        assert_eq!(body["error"]["code"], NEEDS_SIGN_IN);
        assert_eq!(
            body["error"]["message"],
            "MCP server remote needs a sign-in"
        );
        assert_eq!(*target.failures.lock().unwrap(), vec![SERVER.to_string()]);

        // A stream gets the same body with a 403, never a 401.
        let stream = answered(authed("GET", &proxy_url(&serving)).call());
        assert_eq!(stream.status(), 403);
    }

    #[test]
    fn a_missing_or_wrong_bearer_is_a_403_and_well_known_is_never_served() {
        let url = upstream(|request| {
            let _ = request.respond(json(200, &json!({}), None));
        });
        let (serving, _hub, _host) =
            proxied(&url, UpstreamTransport::Http, Arc::new(Target::default()));

        let missing = answered(ureq::post(&proxy_url(&serving)).send_string("{}"));
        assert_eq!(missing.status(), 403);
        let wrong = answered(
            ureq::post(&proxy_url(&serving))
                .set("Authorization", "Bearer nope")
                .send_string("{}"),
        );
        assert_eq!(wrong.status(), 403);
        for path in [
            format!("/.well-known/oauth-protected-resource/{PREFIX}/{KEY}/{SERVER}"),
            format!("/{PREFIX}/{KEY}/{SERVER}/.well-known/oauth-authorization-server"),
            "/.well-known/oauth-authorization-server".to_string(),
        ] {
            let response = answered(authed("GET", &format!("{}{path}", serving.base_url())).call());
            assert_eq!(response.status(), 404, "{path}");
        }
    }

    #[test]
    fn a_legacy_endpoint_is_rewritten_to_the_route_and_its_post_is_routed() {
        let posted = Arc::new(Mutex::new(None));
        let held = Arc::clone(&posted);
        let url = upstream(move |mut request| {
            if request.method().as_str() == "GET" {
                events(
                    request,
                    ["event: endpoint\ndata: /messages?sid=1\n\n".to_string()],
                );
                return;
            }
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            *held.lock().unwrap() = Some((request.url().to_string(), bearer(&request)));
            let _ = request.respond(tiny_http::Response::empty(202));
        });
        let sse = format!("{url}/sse");
        let (serving, _hub, _host) =
            proxied(&sse, UpstreamTransport::Sse, Arc::new(Target::default()));

        let stream = answered(
            authed("GET", &proxy_url(&serving))
                .set("Accept", "text/event-stream")
                .call(),
        );
        let mut text = String::new();
        stream.into_reader().read_to_string(&mut text).unwrap();
        let expected = format!("data: /{PREFIX}/{KEY}/{SERVER}?u=%2Fmessages%3Fsid%3D1");
        assert!(text.contains("event: endpoint"), "{text}");
        assert!(text.contains(&expected), "{text}");

        let endpoint = format!(
            "{}/{PREFIX}/{KEY}/{SERVER}?u=%2Fmessages%3Fsid%3D1",
            serving.base_url()
        );
        let response = answered(
            authed("POST", &endpoint)
                .send_json(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
        );
        assert_eq!(response.status(), 202);
        assert_eq!(
            *posted.lock().unwrap(),
            Some((
                "/messages?sid=1".to_string(),
                Some("Bearer old".to_string())
            ))
        );
    }
}
