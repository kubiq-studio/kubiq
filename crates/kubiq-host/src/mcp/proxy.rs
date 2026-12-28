//! The proxy route: a remote MCP server that needs a sign-in, reached through the listener (`D248`).
//!
//! ```text
//! POST|GET|DELETE /proxy/<agent-key>/<server-id>
//! ```
//!
//! A harness never holds the upstream's OAuth token. Its run is composed with this path and the
//! agent's own bearer, and the listener forwards each request to the upstream with a fresh token
//! from the [`ProxyTarget`]. So a harness never starts its own MCP sign-in, and a token never
//! reaches a harness's configuration file. Both path segments are percent-encoded, so a server
//! id with a `/` or a `?` is still one segment. Any other method is a 405.
//!
//! **The checks are the listener's, but a refusal is a 403, never a 401.** A 401 from an MCP
//! server tells the client to start its own OAuth flow, which is exactly what this route exists to
//! prevent. The upstream's `WWW-Authenticate` is never forwarded, and no `/.well-known/*` path is
//! served or forwarded.
//!
//! **A token that cannot be had is a JSON-RPC error.** [`NEEDS_SIGN_IN`] (`-32001`) names the
//! server, and [`ProxyTarget::on_auth_failure`] lets the host tell the windows. An upstream 401 is
//! retried once, with a token refreshed because the upstream refused the one it got.
//!
//! **An event stream is relayed one event at a time.** `tiny_http`'s chunked writer holds up to
//! 8 KiB before it writes, so a streamed response is written by hand on the raw connection:
//! one chunk per event, flushed. A thread reads the upstream, and the request's own thread writes.
//! When the upstream is quiet, the writer sends an SSE comment every [`KEEP_ALIVE`], so a client
//! that went is noticed and its slot is given back. A line longer than [`MAX_LINE`] or an event
//! larger than [`MAX_BODY`] ends the stream.
//!
//! **Two budgets.** Each proxied request runs on a thread of its own. One agent key may have at
//! most [`MAX_REQUESTS`] `POST` and `DELETE` requests in flight, and at most [`MAX_LISTENS`] `GET`
//! streams for each server. A request beyond a budget is a 429. A `GET` stream ends after
//! [`LISTEN_IDLE`] with no byte from the upstream, and the client opens a new one.
//!
//! **Size caps.** A request body larger than [`MAX_BODY`] is a 413. A JSON answer larger than it
//! is a 502 with a JSON-RPC error.
//!
//! **The legacy SSE transport** (`McpTransport::Sse`) is a `GET` stream whose first `endpoint`
//! event names where to `POST`. That event is rewritten to this route with the upstream path in a
//! `u` query parameter, and only a same-origin endpoint is accepted. The route remembers each
//! endpoint it issued for the `(agent key, server)` pair, and a `POST` to any other is a 404.
//!
//! **The upstream is reached through the proxy the environment names**, as the sign-in reaches
//! it: `HTTPS_PROXY` or `HTTP_PROXY` by scheme, then `ALL_PROXY`, in either case. `NO_PROXY` and a
//! loopback host go direct.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use super::registry::Registry;
use crate::connectors::flow::encode;

/// The first path segment of a proxy route.
pub const PREFIX: &str = "proxy";

/// How many `POST` and `DELETE` requests one agent key may have in flight. A request beyond it is
/// refused with a 429, so a looping harness cannot hold every thread of the host.
pub const MAX_REQUESTS: usize = 8;

/// How many `GET` streams one agent key may hold open to one server. A client holds one, and a
/// second covers a reconnect that arrives before the first stream is seen to be gone.
pub const MAX_LISTENS: usize = 2;

/// The JSON-RPC error code that says a server needs a sign-in. In the range JSON-RPC leaves to the
/// server, and the code the `am mcp bridge` answers with too (`D247`).
pub const NEEDS_SIGN_IN: i64 = -32001;

/// How long the upstream has to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one read from the upstream may wait. Long, because a tool call can run for minutes
/// before its answer, and its event stream can be quiet for as long.
const READ_TIMEOUT: Duration = Duration::from_secs(600);
/// How long one read of a `GET` stream may wait. Shorter than [`READ_TIMEOUT`]: a stream that is
/// quiet this long is ended, and the client opens a new one.
pub const LISTEN_IDLE: Duration = Duration::from_secs(300);
/// How long one write to the upstream may take.
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// How often a quiet event stream gets an SSE comment, to find out whether the client is still
/// there.
pub const KEEP_ALIVE: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(15)
};
/// The largest request body, the largest JSON answer and the largest event this route relays.
pub const MAX_BODY: usize = if cfg!(test) {
    64 * 1024
} else {
    16 * 1024 * 1024
};
/// The longest line of an event stream this route relays.
pub const MAX_LINE: usize = if cfg!(test) { 4 * 1024 } else { 1024 * 1024 };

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

/// The source of upstream tokens. The host's grant store implements it
/// ([`super::auth::HostProxy`]).
///
/// Called on the proxy's own threads, never on the coordinator's, so a refresh may talk to the
/// network.
pub trait ProxyTarget: Send + Sync {
    /// A token for `server` as `key` reaches it. `rejected` is the token the upstream refused
    /// with a 401: the target refreshes rather than answering the same one, unless another request
    /// already replaced it.
    fn token(
        &self,
        key: &str,
        server: &str,
        upstream: &Upstream,
        rejected: Option<&str>,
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

/// Read `/proxy/<key>/<server>[?u=<path>]` off a request URL, each segment percent-decoded.
/// `None` for anything else: a path with a `.well-known` segment, a segment that does not decode.
pub fn route(url: &str) -> Option<Route> {
    let (path, query) = match url.split('#').next().unwrap_or(url).split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (url.split('#').next().unwrap_or(url), None),
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let [prefix, key, server] = segments.as_slice() else {
        return None;
    };
    let (key, server) = (unescape(key)?, unescape(server)?);
    if *prefix != PREFIX || key.starts_with('.') || server.starts_with('.') {
        return None;
    }
    let endpoint = match query.and_then(|query| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == "u")
    }) {
        Some((_, value)) => Some(unescape(value)?),
        None => None,
    };
    Some(Route {
        key,
        server,
        endpoint,
    })
}

/// Percent-decode one URL part. `None` for a `%` not followed by two hex digits, or for bytes that
/// are not UTF-8.
fn unescape(part: &str) -> Option<String> {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes.get(index + 1..index + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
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
/// A method other than `GET`, `POST` or `DELETE` is a 405. The slot of the request's budget is
/// taken here and given back when the thread ends. A request beyond its budget is a 429 at once.
pub fn spawn(
    request: tiny_http::Request,
    route: Route,
    upstream: Upstream,
    target: Arc<dyn ProxyTarget>,
    registry: &Registry,
) {
    let method = request.method().as_str().to_ascii_uppercase();
    let (budget, limit) = match method.as_str() {
        "GET" => (format!("get\n{}\n{}", route.key, route.server), MAX_LISTENS),
        "POST" | "DELETE" => (format!("request\n{}", route.key), MAX_REQUESTS),
        _ => {
            let _ = request.respond(tiny_http::Response::empty(405));
            return;
        }
    };
    if !registry.claim_stream(&budget, limit) {
        tracing::debug!(agent = %route.key, mcp = %route.server, "a proxied MCP request was refused: too many in flight");
        let _ = request.respond(tiny_http::Response::empty(429));
        return;
    }
    let slot = Slot {
        registry: registry.clone(),
        budget,
    };
    let registry = registry.clone();
    let spawned = std::thread::Builder::new()
        .name("kubiq-mcp-proxy".to_string())
        .spawn(move || {
            let _slot = slot;
            forward(request, &route, &upstream, target.as_ref(), &registry);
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
    budget: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.registry.release_stream(&self.budget);
    }
}

fn forward(
    mut request: tiny_http::Request,
    route: &Route,
    upstream: &Upstream,
    target: &dyn ProxyTarget,
    registry: &Registry,
) {
    let method = request.method().as_str().to_ascii_uppercase();
    let post = method == "POST";
    let mut body = Vec::new();
    if post {
        let read = request
            .as_reader()
            .take(MAX_BODY as u64 + 1)
            .read_to_end(&mut body);
        if let Err(error) = read {
            let _ = request.respond(rpc_response(
                400,
                &rpc_error(Value::Null, -32700, &error.to_string()),
            ));
            return;
        }
        if body.len() > MAX_BODY {
            let message = format!("the request is larger than {MAX_BODY} bytes");
            let _ = request.respond(rpc_response(413, &rpc_error(Value::Null, -32600, &message)));
            return;
        }
    }
    // The id the answer must carry when this route answers in the upstream's place.
    let id = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|parsed| parsed.get("id").cloned())
        .unwrap_or(Value::Null);

    // A legacy `POST` goes only to an endpoint this route issued to this pair.
    let endpoint = route
        .endpoint
        .as_deref()
        .filter(|path| registry.endpoint_issued(&route.key, &route.server, path));
    let Some(url) = target_url(upstream, &method, endpoint) else {
        let _ = request.respond(tiny_http::Response::empty(404));
        return;
    };
    let headers: Vec<(String, String)> = FORWARDED
        .iter()
        .filter_map(|name| header(&request, name).map(|value| (name.to_string(), value)))
        .collect();
    let listen = method == "GET";

    let mut rejected: Option<String> = None;
    let response = loop {
        let token = match target.token(&route.key, &route.server, upstream, rejected.as_deref()) {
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
        let mut call = agent(&url, listen).request(&method, &url);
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
            401 if rejected.is_none() => rejected = Some(token),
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
        let rewrite = (upstream.transport == UpstreamTransport::Sse && listen).then(|| Rewrite {
            upstream: upstream.url.clone(),
            proxy: format!("/{PREFIX}/{}/{}", encode(&route.key), encode(&route.server)),
            registry: registry.clone(),
            key: route.key.clone(),
            server: route.server.clone(),
        });
        stream(request, response, rewrite.as_ref());
    } else {
        relay(request, response, &route.server, id);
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
/// `Mcp-Session-Id`. Nothing else, `WWW-Authenticate` above all. A body larger than [`MAX_BODY`]
/// is a 502 with a JSON-RPC error for `id`.
fn relay(request: tiny_http::Request, response: ureq::Response, server: &str, id: Value) {
    let status = response.status();
    let kept = kept_headers(&response);
    let mut body = Vec::new();
    if let Err(error) = response
        .into_reader()
        .take(MAX_BODY as u64 + 1)
        .read_to_end(&mut body)
    {
        tracing::debug!("an MCP upstream response could not be read: {error}");
        let _ = request.respond(tiny_http::Response::empty(502));
        return;
    }
    if body.len() > MAX_BODY {
        let message = format!("MCP server {server} answered with more than {MAX_BODY} bytes");
        let _ = request.respond(rpc_response(502, &rpc_error(id, -32603, &message)));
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
    /// Where an issued endpoint is remembered, for the pair `(key, server)`.
    registry: Registry,
    key: String,
    server: String,
}

/// What the thread that reads an upstream event stream hands the writer.
enum Piece {
    /// One whole event, its blank line included.
    Event(String),
    /// The stream broke a cap. The text says which.
    TooLarge(&'static str),
}

/// Relay an event stream, one event at a time, each flushed as it is complete.
///
/// Written by hand on the raw connection, in HTTP/1.1 chunked framing, because `tiny_http`'s own
/// chunked writer buffers 8 KiB before it writes anything (module header). A thread of its own
/// reads the upstream, so this thread can write a keep-alive comment while the upstream is quiet.
/// The stream ends when the upstream ends it, when it breaks a cap, or when the client goes.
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
    let (events, read) = mpsc::sync_channel::<Piece>(16);
    let reader = std::thread::Builder::new()
        .name("kubiq-mcp-proxy-read".to_string())
        .spawn(move || read_events(response, &events));
    if let Err(error) = reader {
        tracing::error!("an MCP event stream could not be read on a thread of its own: {error}");
        return;
    }
    loop {
        let ready = match read.recv_timeout(KEEP_ALIVE) {
            Ok(Piece::Event(event)) => match rewrite {
                Some(rewrite) => match rewrite_endpoint(&event, rewrite) {
                    Some(ready) => ready,
                    None => {
                        tracing::warn!(
                            "an MCP upstream named an endpoint on another origin; the stream was closed"
                        );
                        break;
                    }
                },
                None => event,
            },
            Ok(Piece::TooLarge(what)) => {
                tracing::warn!("an MCP event stream sent {what}; the stream was closed");
                break;
            }
            // A comment, which every SSE client skips. A failed write is a client that went.
            Err(RecvTimeoutError::Timeout) => ": keep-alive\n\n".to_string(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if chunk(&mut out, ready.as_bytes()).is_err() {
            // The receiver goes with this frame, so the reader ends at its next event.
            return;
        }
    }
    let _ = out.write_all(b"0\r\n\r\n").and_then(|()| out.flush());
}

/// Read the upstream's events into `events`, one whole event at a time, until the upstream ends,
/// a cap is broken, or the writer is gone.
fn read_events(response: ureq::Response, events: &mpsc::SyncSender<Piece>) {
    let mut lines = BufReader::new(response.into_reader());
    let mut event = String::new();
    loop {
        let mut line = String::new();
        match (&mut lines).take(MAX_LINE as u64 + 1).read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.len() > MAX_LINE {
            let _ = events.send(Piece::TooLarge("a line longer than the cap"));
            return;
        }
        let blank = line.trim_end_matches(['\r', '\n']).is_empty();
        event.push_str(&line);
        if event.len() > MAX_BODY {
            let _ = events.send(Piece::TooLarge("an event larger than the cap"));
            return;
        }
        if !blank {
            continue;
        }
        if events
            .send(Piece::Event(std::mem::take(&mut event)))
            .is_err()
        {
            return;
        }
    }
    if !event.is_empty() {
        let _ = events.send(Piece::Event(event));
    }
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
/// path in `u`, and the path is remembered as issued to the pair. `None` when the endpoint is on
/// another origin, which ends the stream.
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
    rewrite
        .registry
        .issue_endpoint(&rewrite.key, &rewrite.server, &path);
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

/// The HTTP client of the route for `url`: redirects off, so a token never follows a redirect to
/// another host, the timeouts above, and the proxy of the environment for `url`'s host. `listen`
/// is a `GET` stream, whose reads wait [`LISTEN_IDLE`] at most.
fn agent(url: &str, listen: bool) -> ureq::Agent {
    type Agents = Mutex<HashMap<(Option<String>, bool), ureq::Agent>>;
    static AGENTS: OnceLock<Agents> = OnceLock::new();
    let via = proxy_for(url, &|name| std::env::var(name).ok());
    let mut agents = AGENTS
        .get_or_init(Agents::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    agents
        .entry((via.clone(), listen))
        .or_insert_with(|| {
            let mut builder = ureq::AgentBuilder::new()
                .tls_config(crate::connectors::tls::client_config())
                .redirects(0)
                .timeout_connect(CONNECT_TIMEOUT)
                .timeout_read(if listen { LISTEN_IDLE } else { READ_TIMEOUT })
                .timeout_write(WRITE_TIMEOUT);
            if let Some(via) = via.as_deref() {
                match ureq::Proxy::new(via) {
                    Ok(proxy) => builder = builder.proxy(proxy),
                    Err(error) => tracing::warn!("the proxy {via} is not usable: {error}"),
                }
            }
            builder.build()
        })
        .clone()
}

/// The proxy a request to `url` goes through, from `env`: `HTTPS_PROXY` or `HTTP_PROXY` by the
/// scheme of `url`, then `ALL_PROXY`, each in upper case and then in lower case. `None` for a
/// loopback host, for a host that `NO_PROXY` names or a subdomain of one, and for `NO_PROXY=*`.
fn proxy_for(url: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    }
    .to_ascii_lowercase();
    if matches!(host.as_str(), "localhost" | "::1") || host.starts_with("127.") {
        return None;
    }
    let read = |name: &str| {
        env(name)
            .or_else(|| env(&name.to_ascii_lowercase()))
            .filter(|value| !value.trim().is_empty())
    };
    if let Some(skip) = read("NO_PROXY") {
        let named = skip.split(',').map(str::trim).any(|entry| {
            let entry = entry.trim_start_matches('.').to_ascii_lowercase();
            entry == "*"
                || (!entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}"))))
        });
        if named {
            return None;
        }
    }
    let by_scheme = if scheme.eq_ignore_ascii_case("https") {
        "HTTPS_PROXY"
    } else {
        "HTTP_PROXY"
    };
    read(by_scheme).or_else(|| read("ALL_PROXY"))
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
        assert_eq!(route("/proxy/k1/%2Ewell-known"), None);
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
        asked: Mutex<Vec<Option<String>>>,
        failures: Mutex<Vec<String>>,
    }

    impl ProxyTarget for Target {
        fn token(
            &self,
            _key: &str,
            _server: &str,
            _upstream: &Upstream,
            rejected: Option<&str>,
        ) -> Result<String, ProxyAuthError> {
            self.asked
                .lock()
                .unwrap()
                .push(rejected.map(str::to_string));
            if self.no_grant {
                return Err(ProxyAuthError::NeedsSignIn("no grant is stored".into()));
            }
            Ok(if rejected.is_some() { "new" } else { "old" }.to_string())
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
        assert_eq!(
            *target.asked.lock().unwrap(),
            vec![None, Some("old".to_string())]
        );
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

    #[test]
    fn a_server_id_is_one_percent_encoded_segment() {
        let id = "my server/x?y";
        let routed = route(&format!("/{PREFIX}/k1/{}", encode(id))).unwrap();
        assert_eq!(routed.server, id);
        assert_eq!(route("/proxy/k1/bad%zz"), None);
        assert_eq!(route("/proxy/k1/bad%e9"), None);
        assert_eq!(route("/proxy/k1/s?u=%zz"), None);
    }

    #[test]
    fn the_proxy_of_the_environment_is_used_except_for_loopback_and_no_proxy() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        let both = env(&[
            ("HTTPS_PROXY", "http://proxy:3128"),
            ("http_proxy", "http://plain:80"),
            ("NO_PROXY", "corp.example, .internal"),
        ]);
        assert_eq!(
            proxy_for("https://mcp.example/mcp", &both).as_deref(),
            Some("http://proxy:3128")
        );
        assert_eq!(
            proxy_for("http://mcp.example/mcp", &both).as_deref(),
            Some("http://plain:80")
        );
        assert_eq!(proxy_for("https://corp.example/mcp", &both), None);
        assert_eq!(proxy_for("https://a.corp.example/mcp", &both), None);
        assert_eq!(proxy_for("https://x.internal:8443/mcp", &both), None);
        assert_eq!(proxy_for("http://127.0.0.1:9/mcp", &both), None);
        assert_eq!(proxy_for("http://[::1]:9/mcp", &both), None);
        let all = env(&[("ALL_PROXY", "socks5://s:1")]);
        assert_eq!(
            proxy_for("https://mcp.example/", &all).as_deref(),
            Some("socks5://s:1")
        );
        assert_eq!(proxy_for("https://mcp.example/", &env(&[])), None);
        let star = env(&[("HTTPS_PROXY", "http://p:1"), ("no_proxy", "*")]);
        assert_eq!(proxy_for("https://mcp.example/", &star), None);
    }

    #[test]
    fn a_method_other_than_get_post_or_delete_is_a_405() {
        let url = upstream(|request| {
            let _ = request.respond(json(200, &json!({}), None));
        });
        let (serving, _hub, _host) =
            proxied(&url, UpstreamTransport::Http, Arc::new(Target::default()));
        for method in ["PUT", "PATCH", "OPTIONS"] {
            let response = answered(authed(method, &proxy_url(&serving)).call());
            assert_eq!(response.status(), 405, "{method}");
        }
    }

    #[test]
    fn a_body_over_the_cap_is_a_413_and_an_answer_over_it_a_502() {
        let url = upstream(|mut request| {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let big = "x".repeat(MAX_BODY + 1);
            let answer = json!({"jsonrpc": "2.0", "id": 3, "result": {"text": big}});
            let _ = request.respond(json(200, &answer, None));
        });
        let (serving, _hub, _host) =
            proxied(&url, UpstreamTransport::Http, Arc::new(Target::default()));

        let big = "x".repeat(MAX_BODY + 1);
        let refused = answered(authed("POST", &proxy_url(&serving)).send_string(&big));
        assert_eq!(refused.status(), 413);

        let response = answered(
            authed("POST", &proxy_url(&serving))
                .send_json(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call"})),
        );
        assert_eq!(response.status(), 502);
        let body: Value = response.into_json().unwrap();
        assert_eq!(body["id"], 3);
        assert_eq!(body["error"]["code"], -32603);
    }

    #[test]
    fn a_line_over_the_cap_ends_the_stream() {
        let url = upstream(|request| {
            let long = format!("data: {}\n\n", "y".repeat(MAX_LINE + 1));
            events(
                request,
                [
                    "data: {\"n\":1}\n\n".to_string(),
                    long,
                    "data: {\"n\":3}\n\n".to_string(),
                ],
            );
        });
        let (serving, _hub, _host) =
            proxied(&url, UpstreamTransport::Http, Arc::new(Target::default()));
        let response = answered(
            authed("POST", &proxy_url(&serving))
                .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call"})),
        );
        let mut text = String::new();
        response.into_reader().read_to_string(&mut text).unwrap();
        assert!(text.contains("{\"n\":1}"), "{text}");
        assert!(!text.contains("yyyy"), "the long line is not relayed");
        assert!(
            !text.contains("{\"n\":3}"),
            "the stream ends at the long line"
        );
    }

    #[test]
    fn a_legacy_post_to_an_endpoint_never_issued_is_a_404() {
        let hits = Arc::new(Mutex::new(0));
        let held = Arc::clone(&hits);
        let url = upstream(move |request| {
            *held.lock().unwrap() += 1;
            let _ = request.respond(tiny_http::Response::empty(202));
        });
        let (serving, _hub, _host) = proxied(
            &format!("{url}/sse"),
            UpstreamTransport::Sse,
            Arc::new(Target::default()),
        );
        let endpoint = format!(
            "{}/{PREFIX}/{KEY}/{SERVER}?u=%2Fadmin%2Fdelete",
            serving.base_url()
        );
        let response = answered(
            authed("POST", &endpoint)
                .send_json(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
        );
        assert_eq!(response.status(), 404);
        assert_eq!(*hits.lock().unwrap(), 0);
    }

    #[test]
    fn get_streams_have_a_budget_of_their_own_and_a_gone_client_gives_its_slot_back() {
        let url = upstream(|request| {
            if request.method().as_str() == "GET" {
                // A quiet stream: one event, then nothing for longer than the test.
                let quiet =
                    std::iter::once(": open\n\n".to_string()).chain(std::iter::once_with(|| {
                        std::thread::sleep(Duration::from_secs(5));
                        String::new()
                    }));
                events(request, quiet);
                return;
            }
            let _ = request.respond(json(
                200,
                &json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
                None,
            ));
        });
        let (serving, _hub, _host) =
            proxied(&url, UpstreamTransport::Http, Arc::new(Target::default()));
        let listen = || {
            answered(
                authed("GET", &proxy_url(&serving))
                    .set("Accept", "text/event-stream")
                    .call(),
            )
        };

        let first = listen();
        let second = listen();
        assert_eq!((first.status(), second.status()), (200, 200));
        assert_eq!(listen().status(), 429);
        // A `POST` has a budget of its own.
        let post = answered(
            authed("POST", &proxy_url(&serving))
                .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        );
        assert_eq!(post.status(), 200);

        // The client goes. The next keep-alive finds out, and the slot is free again.
        drop(first);
        let until = std::time::Instant::now() + Duration::from_secs(3);
        let mut again = listen();
        while again.status() == 429 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
            again = listen();
        }
        assert_eq!(again.status(), 200);
        let mut line = String::new();
        BufReader::new(again.into_reader())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, ": open\n");
        drop(second);
    }
}
