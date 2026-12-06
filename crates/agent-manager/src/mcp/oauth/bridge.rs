//! The stdio bridge to a remote MCP server that needs OAuth (`am mcp bridge`, `D247`).
//!
//! A harness starts the bridge as a local stdio MCP server. The bridge reads newline-delimited
//! JSON-RPC on stdin, sends each message to the remote server with a fresh access token from the
//! [`GrantStore`], and writes every JSON-RPC message the server sends to stdout, one line each,
//! flushed. So the harness never sees the token and never starts its own OAuth flow.
//!
//! Two transports:
//!
//! - **Streamable HTTP** ([`McpTransport::Http`]): each message is a POST. The answer is JSON or
//!   an SSE stream. The bridge keeps `Mcp-Session-Id` and `MCP-Protocol-Version` and sends them
//!   on each later request. After `notifications/initialized` it opens the GET stream (HTTP 405
//!   means the server has none). On stdin EOF it deletes the session.
//! - **Legacy SSE** ([`McpTransport::Sse`]): the bridge opens the SSE stream, reads its
//!   `endpoint` event, resolves it against the SSE URL (same origin only) and POSTs each message
//!   there. The answers come on the stream.
//!
//! On HTTP 401 the bridge refreshes the grant once and sends the request again. When there is no
//! grant, when the grant needs a new sign-in, or on HTTP 403 `insufficient_scope`, the pending
//! request gets the JSON-RPC error [`NEEDS_SIGN_IN`]. A request never waits for an answer that
//! cannot come. Redirects are off. No token reaches a log line.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde_json::{Value, json};
use tracing::{debug, warn};
use url::Url;

use super::{AuthError, DEFAULT_SKEW, GrantStore, find_grant, fresh_token, refresh_rejected};
use crate::Result;
use crate::config::{McpServer, McpTransport};

/// The JSON-RPC error code of a request that needs a sign-in first.
pub const NEEDS_SIGN_IN: i64 = -32001;

/// The JSON-RPC error code of a request the bridge could not deliver or answer.
pub const UPSTREAM_FAILED: i64 = -32000;

/// The time limit to connect to the server.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// The time limit for the headers of an answer. A tool call can take long before it answers.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(600);
/// The time limit for the `endpoint` event of a legacy SSE stream.
const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(30);

/// One input of the main loop.
enum Input {
    /// One line from stdin.
    Line(String),
    /// Stdin is closed.
    Eof,
    /// The legacy SSE stream is closed.
    Closed,
}

/// Why a request was not delivered.
enum Failure {
    /// Only a new sign-in helps.
    Auth(String),
    /// Anything else: the network, the store, a server error.
    Other(String),
}

impl From<AuthError> for Failure {
    fn from(e: AuthError) -> Self {
        match e {
            AuthError::NoGrant => Failure::Auth("no sign-in is stored".into()),
            AuthError::ReauthRequired(why) => Failure::Auth(why),
            AuthError::Transient(e) => Failure::Other(format!("{e:#}")),
        }
    }
}

type Response = ureq::http::Response<ureq::Body>;

/// The state the main loop and the stream threads share.
struct Shared {
    id: String,
    url: String,
    headers: Vec<(String, String)>,
    store: Arc<dyn GrantStore>,
    agent: ureq::Agent,
    out: Mutex<Box<dyn Write + Send>>,
    resource: Mutex<Option<String>>,
    session: Mutex<Option<String>>,
    protocol: Mutex<Option<String>>,
    init_id: Mutex<Option<Value>>,
}

/// Bridge `stdin` and `stdout` to the remote MCP server `server`, with the grant `store` holds
/// for its URL. Returns when stdin is closed, or with an error when the legacy SSE stream
/// closes.
///
/// `server.url` is required. `server.transport` chooses the transport. `server.headers` go on
/// every request, but an `Authorization` header is replaced by the grant's token.
pub fn run<R, W>(server: &McpServer, store: Arc<dyn GrantStore>, stdin: R, stdout: W) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    let url = server
        .url
        .clone()
        .ok_or_else(|| anyhow!("the MCP server '{}' has no URL", server.id))?;
    Url::parse(&url).map_err(|e| anyhow!("'{url}' is not a URL: {e}"))?;
    let shared = Arc::new(Shared {
        id: server.id.clone(),
        url,
        headers: server
            .headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        store,
        agent: ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into(),
        out: Mutex::new(Box::new(stdout)),
        resource: Mutex::new(None),
        session: Mutex::new(None),
        protocol: Mutex::new(None),
        init_id: Mutex::new(None),
    });

    let (tx, rx) = mpsc::channel();
    let lines = tx.clone();
    std::thread::spawn(move || {
        for line in stdin.lines() {
            let Ok(line) = line else { break };
            if lines.send(Input::Line(line)).is_err() {
                return;
            }
        }
        let _ = lines.send(Input::Eof);
    });

    match server.transport {
        McpTransport::Sse => legacy_loop(&shared, &rx, &tx),
        _ => streamable_loop(&shared, &rx),
    }
}

/// The ids of the requests in a message (a request, or a batch). Notifications and answers have
/// none.
fn request_ids(msg: &Value) -> Vec<Value> {
    let one = |m: &Value| {
        (m.get("method").is_some())
            .then(|| m.get("id").filter(|id| !id.is_null()).cloned())
            .flatten()
    };
    match msg {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        m => one(m).into_iter().collect(),
    }
}

fn method(msg: &Value) -> Option<&str> {
    msg.get("method").and_then(Value::as_str)
}

fn header(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn is_event_stream(response: &Response) -> bool {
    header(response, "content-type").is_some_and(|t| {
        t.trim_start()
            .to_ascii_lowercase()
            .starts_with("text/event-stream")
    })
}

impl Shared {
    /// The canonical resource of the stored grant, found once with no network request.
    fn resource(&self) -> Result<String, Failure> {
        let mut cached = self.resource.lock().expect("resource lock");
        if let Some(r) = cached.as_ref() {
            return Ok(r.clone());
        }
        let grant = find_grant(self.store.as_ref(), &self.url)
            .map_err(|e| Failure::Other(format!("{e:#}")))?
            .ok_or(AuthError::NoGrant)?;
        *cached = Some(grant.resource.clone());
        Ok(grant.resource)
    }

    /// Send one request with the grant's token. On HTTP 401, refresh once and send it again.
    /// HTTP 403 `insufficient_scope` is an auth failure. Any other answer is returned.
    fn send(
        &self,
        verb: &str,
        url: &str,
        body: Option<&str>,
        accept: &str,
    ) -> Result<Response, Failure> {
        let resource = self.resource()?;
        let mut token = fresh_token(self.store.as_ref(), &resource, DEFAULT_SKEW)?;
        for attempt in 0..2 {
            let response = self
                .request(verb, url, body, accept, &token)
                .map_err(|e| Failure::Other(format!("{verb} {url}: {e}")))?;
            let status = response.status().as_u16();
            debug!(server = %self.id, verb, status, "upstream answer");
            match status {
                401 if attempt == 0 => {
                    token = refresh_rejected(self.store.as_ref(), &resource, &token)?;
                }
                401 => {
                    return Err(Failure::Auth(
                        "the server refused the refreshed token".into(),
                    ));
                }
                403 if header(&response, "www-authenticate").is_some_and(|v| {
                    super::parse_www_authenticate(&v).error.as_deref() == Some("insufficient_scope")
                }) =>
                {
                    return Err(Failure::Auth("the grant has too few scopes".into()));
                }
                _ => return Ok(response),
            }
        }
        unreachable!("the loop returns on its second attempt")
    }

    fn request(
        &self,
        verb: &str,
        url: &str,
        body: Option<&str>,
        accept: &str,
        token: &str,
    ) -> std::result::Result<Response, ureq::Error> {
        if let Some(body) = body {
            let r = self.headers(self.agent.post(url), accept, token);
            return r
                .header("Content-Type", "application/json")
                .send(body.as_bytes());
        }
        let r = if verb == "DELETE" {
            self.agent.delete(url)
        } else {
            self.agent.get(url)
        };
        self.headers(r, accept, token).call()
    }

    fn headers<B>(
        &self,
        mut r: ureq::RequestBuilder<B>,
        accept: &str,
        token: &str,
    ) -> ureq::RequestBuilder<B> {
        for (k, v) in &self.headers {
            r = r.header(k.as_str(), v.as_str());
        }
        r = r
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", accept);
        if let Some(s) = self.session.lock().expect("session lock").as_ref() {
            r = r.header("Mcp-Session-Id", s.as_str());
        }
        if let Some(p) = self.protocol.lock().expect("protocol lock").as_ref() {
            r = r.header("MCP-Protocol-Version", p.as_str());
        }
        r
    }

    /// Write one JSON-RPC message to stdout as one line, and flush. Returns the message, or
    /// `None` when `data` is not JSON. An answer to `initialize` sets the protocol version.
    fn emit(&self, data: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => {
                warn!(server = %self.id, "the server sent a message that is not JSON");
                return None;
            }
        };
        let init = self.init_id.lock().expect("init lock").clone();
        if let (Some(init), Some(version)) = (
            init,
            msg.pointer("/result/protocolVersion")
                .and_then(Value::as_str),
        ) && msg.get("id") == Some(&init)
        {
            *self.protocol.lock().expect("protocol lock") = Some(version.to_string());
        }
        self.write(&msg);
        Some(msg)
    }

    fn write(&self, msg: &Value) {
        let mut out = self.out.lock().expect("stdout lock");
        let line = serde_json::to_string(msg).unwrap_or_default();
        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
            warn!(server = %self.id, "stdout is closed");
        }
    }

    fn error(&self, id: &Value, code: i64, message: String, reason: &str) {
        self.write(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message, "data": {"reason": reason}},
        }));
    }

    /// Answer every id of `ids` with the error of `failure`.
    fn fail(&self, ids: &[Value], failure: &Failure) {
        for id in ids {
            match failure {
                Failure::Auth(why) => self.error(
                    id,
                    NEEDS_SIGN_IN,
                    format!(
                        "MCP server {0} needs a sign-in: run `am mcp login {0}`",
                        self.id
                    ),
                    why,
                ),
                Failure::Other(why) => self.error(
                    id,
                    UPSTREAM_FAILED,
                    format!("MCP server {}: {why}", self.id),
                    why,
                ),
            }
        }
        match failure {
            Failure::Auth(why) | Failure::Other(why) => {
                warn!(server = %self.id, reason = %why, "a message was not delivered")
            }
        }
    }

    /// Read the SSE `body` and emit each `message` event. The ids of `pending` that no event
    /// answered get an error when the stream ends.
    fn pump(&self, body: impl Read, mut pending: Vec<Value>) {
        let mut reader = BufReader::new(body);
        while let Some(event) = next_event(&mut reader) {
            if event.kind.as_deref().is_some_and(|k| k != "message") {
                continue;
            }
            if let Some(msg) = self.emit(&event.data)
                && let Some(id) = msg.get("id")
                && (msg.get("result").is_some() || msg.get("error").is_some())
            {
                pending.retain(|p| p != id);
            }
        }
        self.fail(
            &pending,
            &Failure::Other("the stream ended before the answer".into()),
        );
    }

    /// Read the answer to a POST of the streamable HTTP transport.
    fn answer(self: &Arc<Self>, response: Response, ids: Vec<Value>, initialize: bool) {
        if let Some(s) = header(&response, "mcp-session-id") {
            *self.session.lock().expect("session lock") = Some(s);
        }
        let status = response.status().as_u16();
        if status == 202 || status == 204 {
            return;
        }
        if (200..300).contains(&status) && is_event_stream(&response) {
            let body = response.into_body().into_reader();
            if initialize {
                // The protocol version and the session must be known before the next message.
                self.pump(body, ids);
            } else {
                let shared = Arc::clone(self);
                std::thread::spawn(move || shared.pump(body, ids));
            }
            return;
        }
        let text = response
            .into_body()
            .with_config()
            .limit(16 << 20)
            .read_to_string()
            .unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&text).ok();
        match msg {
            Some(v) if v.get("jsonrpc").is_some() || v.is_array() => {
                self.emit(&text);
            }
            _ if (200..300).contains(&status) && text.trim().is_empty() => {}
            _ => {
                let why = if status == 404 && self.session.lock().expect("session lock").is_some() {
                    "the session expired (HTTP 404)".to_string()
                } else {
                    format!("HTTP {status}")
                };
                self.fail(&ids, &Failure::Other(why));
            }
        }
    }

    /// Open the GET stream of the streamable HTTP transport and emit its messages until it
    /// ends. HTTP 405 means the server offers none.
    fn listen(&self) {
        match self.send("GET", &self.url, None, "text/event-stream") {
            Ok(r) if r.status().is_success() && is_event_stream(&r) => {
                self.pump(r.into_body().into_reader(), Vec::new());
            }
            Ok(r) => debug!(server = %self.id, status = r.status().as_u16(), "no GET stream"),
            Err(Failure::Auth(why) | Failure::Other(why)) => {
                debug!(server = %self.id, reason = %why, "no GET stream")
            }
        }
    }
}

fn streamable_loop(shared: &Arc<Shared>, rx: &Receiver<Input>) -> Result<()> {
    let listening = AtomicBool::new(false);
    loop {
        let line = match rx.recv() {
            Ok(Input::Line(line)) => line,
            Ok(Input::Closed) => continue,
            Ok(Input::Eof) | Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            shared.error(
                &Value::Null,
                -32700,
                "parse error".into(),
                "stdin line is not JSON",
            );
            continue;
        };
        let ids = request_ids(&msg);
        let initialize = method(&msg) == Some("initialize");
        if initialize {
            *shared.init_id.lock().expect("init lock") = msg.get("id").cloned();
        }
        match shared.send(
            "POST",
            &shared.url,
            Some(&line),
            "application/json, text/event-stream",
        ) {
            Ok(response) => shared.answer(response, ids, initialize),
            Err(failure) => {
                shared.fail(&ids, &failure);
                continue;
            }
        }
        if method(&msg) == Some("notifications/initialized")
            && !listening.swap(true, Ordering::SeqCst)
        {
            let s = Arc::clone(shared);
            std::thread::spawn(move || s.listen());
        }
    }
    let session = shared.session.lock().expect("session lock").clone();
    if session.is_some() {
        match shared.send("DELETE", &shared.url, None, "application/json") {
            Ok(r) => debug!(server = %shared.id, status = r.status().as_u16(), "session deleted"),
            Err(Failure::Auth(why) | Failure::Other(why)) => {
                debug!(server = %shared.id, reason = %why, "the session was not deleted")
            }
        }
    }
    Ok(())
}

/// Resolve the `endpoint` of a legacy SSE stream against the SSE URL. It must have the same
/// origin: a message never goes to another host with the token.
pub fn resolve_endpoint(sse_url: &str, endpoint: &str) -> Result<String> {
    let base = Url::parse(sse_url)?;
    let target = base.join(endpoint.trim())?;
    if target.origin() != base.origin() {
        bail!("the SSE endpoint '{target}' is not on the origin of '{sse_url}'");
    }
    Ok(target.to_string())
}

/// Open the legacy SSE stream. Its thread sends the resolved endpoint on the returned channel,
/// emits every later `message` event, and sends [`Input::Closed`] when the stream ends.
fn connect_legacy(shared: &Arc<Shared>, tx: &Sender<Input>) -> Result<String, Failure> {
    let response = shared.send("GET", &shared.url, None, "text/event-stream")?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Failure::Other(format!(
            "the SSE stream answered HTTP {status}"
        )));
    }
    let (etx, erx) = mpsc::channel::<Result<String, String>>();
    let s = Arc::clone(shared);
    let closed = tx.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(response.into_body().into_reader());
        let mut endpoint = Some(etx);
        while let Some(event) = next_event(&mut reader) {
            match event.kind.as_deref() {
                Some("endpoint") => {
                    if let Some(etx) = endpoint.take() {
                        let _ = etx
                            .send(resolve_endpoint(&s.url, &event.data).map_err(|e| e.to_string()));
                    }
                }
                None | Some("message") => {
                    s.emit(&event.data);
                }
                Some(_) => {}
            }
        }
        let _ = closed.send(Input::Closed);
    });
    match erx.recv_timeout(ENDPOINT_TIMEOUT) {
        Ok(Ok(endpoint)) => Ok(endpoint),
        Ok(Err(why)) => Err(Failure::Other(why)),
        Err(_) => Err(Failure::Other(
            "the SSE stream sent no endpoint event".into(),
        )),
    }
}

fn legacy_loop(shared: &Arc<Shared>, rx: &Receiver<Input>, tx: &Sender<Input>) -> Result<()> {
    let mut endpoint: Option<String> = None;
    loop {
        let line = match rx.recv() {
            Ok(Input::Line(line)) => line,
            Ok(Input::Closed) => bail!("the MCP server {} closed its event stream", shared.id),
            Ok(Input::Eof) | Err(_) => return Ok(()),
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            shared.error(
                &Value::Null,
                -32700,
                "parse error".into(),
                "stdin line is not JSON",
            );
            continue;
        };
        let ids = request_ids(&msg);
        if method(&msg) == Some("initialize") {
            *shared.init_id.lock().expect("init lock") = msg.get("id").cloned();
        }
        let target = match &endpoint {
            Some(e) => e.clone(),
            None => match connect_legacy(shared, tx) {
                Ok(e) => endpoint.insert(e).clone(),
                Err(failure) => {
                    shared.fail(&ids, &failure);
                    continue;
                }
            },
        };
        match shared.send(
            "POST",
            &target,
            Some(&line),
            "application/json, text/event-stream",
        ) {
            Ok(response) => {
                let status = response.status().as_u16();
                if !(200..300).contains(&status) {
                    shared.fail(&ids, &Failure::Other(format!("HTTP {status}")));
                }
                // The answers come on the stream; a body here is an acknowledgement.
            }
            Err(failure) => shared.fail(&ids, &failure),
        }
    }
}

/// One server-sent event.
#[derive(Debug, Default, PartialEq, Eq)]
struct Event {
    /// The `event` field. `None` is the default type, `message`.
    kind: Option<String>,
    /// The `data` lines, joined with `\n`.
    data: String,
}

/// Read the next event of an SSE stream, or `None` at its end.
fn next_event(reader: &mut impl BufRead) -> Option<Event> {
    let mut event = Event::default();
    let mut has_data = false;
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return has_data.then_some(event),
            Ok(_) => {}
        }
        let text = line.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            if has_data {
                return Some(event);
            }
            event.kind = None;
            continue;
        }
        if text.starts_with(':') {
            continue;
        }
        let (field, value) = text.split_once(':').unwrap_or((text, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => event.kind = Some(value.to_string()),
            "data" => {
                if has_data {
                    event.data.push('\n');
                }
                event.data.push_str(value);
                has_data = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_events_are_parsed() {
        let text = ": hi\nevent: endpoint\ndata: /messages?s=1\n\ndata: {\"a\":\ndata: 1}\r\n\r\nid: 3\n\n";
        let mut r = BufReader::new(text.as_bytes());
        assert_eq!(
            next_event(&mut r),
            Some(Event {
                kind: Some("endpoint".into()),
                data: "/messages?s=1".into()
            })
        );
        assert_eq!(next_event(&mut r).unwrap().data, "{\"a\":\n1}");
        assert_eq!(next_event(&mut r), None);
    }

    #[test]
    fn the_endpoint_stays_on_the_origin() {
        assert_eq!(
            resolve_endpoint("https://h.example/a/sse", "/messages?s=1").unwrap(),
            "https://h.example/messages?s=1"
        );
        assert_eq!(
            resolve_endpoint("https://h.example/a/sse", "msg").unwrap(),
            "https://h.example/a/msg"
        );
        assert!(resolve_endpoint("https://h.example/sse", "https://evil.example/m").is_err());
        assert!(resolve_endpoint("https://h.example/sse", "//evil.example/m").is_err());
    }

    #[test]
    fn only_requests_have_ids() {
        assert_eq!(
            request_ids(&json!({"jsonrpc":"2.0","id":1,"method":"x"})),
            [json!(1)]
        );
        assert!(request_ids(&json!({"jsonrpc":"2.0","method":"n"})).is_empty());
        assert!(request_ids(&json!({"jsonrpc":"2.0","id":1,"result":{}})).is_empty());
        assert_eq!(
            request_ids(&json!([{"id":"a","method":"x"},{"method":"n"}])),
            [json!("a")]
        );
    }
}
