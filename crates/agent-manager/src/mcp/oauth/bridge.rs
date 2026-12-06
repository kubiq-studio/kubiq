//! The stdio bridge to a remote MCP server that needs OAuth (`am mcp bridge`, `D247`).
//!
//! A harness starts the bridge as a local stdio MCP server, directly or through
//! [`super::relay`]. The bridge reads newline-delimited JSON-RPC on its input, sends each message
//! to the remote server with a fresh access token from the [`GrantStore`], and writes every
//! JSON-RPC message the server sends to its output, one line each, flushed. So the harness never
//! sees the token and never starts its own OAuth flow.
//!
//! Two transports:
//!
//! - **Streamable HTTP** ([`McpTransport::Http`]): each message is a POST. The answer is JSON or
//!   an SSE stream. The bridge keeps `Mcp-Session-Id` and `MCP-Protocol-Version` and sends them
//!   on each later request. `initialize` and `notifications/initialized` go in order, before any
//!   other message. Each other request goes on its own thread, so a slow tool call never holds
//!   back a cancellation, a ping or a reply to a request of the server. Notifications and replies
//!   go in order. After `notifications/initialized` the bridge opens the GET stream (HTTP 405
//!   means the server has none) and opens it again with a backoff when it ends. A request stream
//!   that ends before its answer is resumed with `Last-Event-ID`, when its events had ids. HTTP
//!   404 on a session means it expired: the bridge sends the `initialize` and
//!   `notifications/initialized` it has kept again (their answers go nowhere), then sends the
//!   message again. At the end of input it waits a short time for the requests in flight, then
//!   deletes the session.
//! - **Legacy SSE** ([`McpTransport::Sse`]): the bridge opens the SSE stream, reads its
//!   `endpoint` event, resolves it against the SSE URL (same origin only) and POSTs each message
//!   there. The answers come on the stream.
//!
//! On HTTP 401 the bridge refreshes the grant once and sends the request again. When there is no
//! grant, when the grant needs a new sign-in, or on HTTP 403 `insufficient_scope`, the pending
//! request gets the JSON-RPC error [`NEEDS_SIGN_IN`]. A request never waits for an answer that
//! cannot come. Redirects are off. No token reaches a log line.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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
/// The wait before a request stream is resumed, when the server sent no `retry` field.
const RESUME_DELAY: Duration = Duration::from_millis(500);
/// How many times one request stream is resumed.
const MAX_RESUMES: u32 = 3;
/// The first wait before the GET stream is opened again. It doubles up to [`LISTEN_BACKOFF_MAX`].
const LISTEN_BACKOFF: Duration = Duration::from_secs(1);
/// The longest wait before the GET stream is opened again.
const LISTEN_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Failed opens of the GET stream in a row, after which the bridge stops.
const LISTEN_FAILURES: u32 = 5;
/// At the end of input, the longest wait for the requests still in flight to be answered.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

const ACCEPT_ANY: &str = "application/json, text/event-stream";
const ACCEPT_SSE: &str = "text/event-stream";

/// One input of the main loop.
enum Input {
    /// One line from the input.
    Line(String),
    /// The input is closed.
    Eof,
    /// The legacy SSE stream of this generation is closed.
    Closed(u64),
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

/// The state the main loop and the worker and stream threads share.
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
    /// The `initialize` line, sent again when the session expires.
    init_line: Mutex<Option<String>>,
    /// The `notifications/initialized` line, sent again after it.
    initialized_line: Mutex<Option<String>>,
    /// Held while a new session starts, so two requests that find the session expired start one.
    renewing: Mutex<()>,
    /// Set at the end of input: the stream threads stop.
    closing: AtomicBool,
    /// The generation of the current legacy SSE stream. A stream of an older one is stale.
    generation: AtomicU64,
    /// The number of requests in flight on their own threads.
    inflight: (Mutex<usize>, Condvar),
}

/// Bridge `input` and `output` to the remote MCP server `server`, with the grant `store` holds
/// for its URL. Returns when `input` is closed, or with an error when the legacy SSE stream
/// closes.
///
/// `server.url` is required. `server.transport` chooses the transport. `server.headers` go on
/// every request, but an `Authorization` header is replaced by the grant's token.
pub fn run<R, W>(server: &McpServer, store: Arc<dyn GrantStore>, input: R, output: W) -> Result<()>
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
        out: Mutex::new(Box::new(output)),
        resource: Mutex::new(None),
        session: Mutex::new(None),
        protocol: Mutex::new(None),
        init_id: Mutex::new(None),
        init_line: Mutex::new(None),
        initialized_line: Mutex::new(None),
        renewing: Mutex::new(()),
        closing: AtomicBool::new(false),
        generation: AtomicU64::new(0),
        inflight: (Mutex::new(0), Condvar::new()),
    });

    let (tx, rx) = mpsc::channel();
    let lines = tx.clone();
    std::thread::spawn(move || {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if lines.send(Input::Line(line)).is_err() {
                return;
            }
        }
        let _ = lines.send(Input::Eof);
    });

    let result = match server.transport {
        McpTransport::Sse => legacy_loop(&shared, &rx, &tx),
        _ => streamable_loop(&shared, &rx),
    };
    shared.closing.store(true, Ordering::SeqCst);
    result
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

/// The ids an answer (or a batch of answers) answers.
fn answered_ids(msg: &Value) -> Vec<Value> {
    let one = |m: &Value| {
        (m.get("result").is_some() || m.get("error").is_some())
            .then(|| m.get("id").cloned())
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

/// Where an SSE stream is: the id of its last event, and the wait the server asked for before a
/// reconnection.
#[derive(Default)]
struct Cursor {
    last_id: Option<String>,
    retry: Option<Duration>,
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

    fn session(&self) -> Option<String> {
        self.session.lock().expect("session lock").clone()
    }

    /// Send one request with the grant's token. On HTTP 401, refresh once and send it again.
    /// HTTP 403 `insufficient_scope` is an auth failure. Any other answer is returned.
    fn send(
        &self,
        verb: &str,
        url: &str,
        body: Option<&str>,
        accept: &str,
        last_event_id: Option<&str>,
    ) -> Result<Response, Failure> {
        let resource = self.resource()?;
        let mut token = fresh_token(self.store.as_ref(), &resource, DEFAULT_SKEW)?;
        for attempt in 0..2 {
            let response = self
                .request(verb, url, body, accept, &token, last_event_id)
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
        last_event_id: Option<&str>,
    ) -> std::result::Result<Response, ureq::Error> {
        if let Some(body) = body {
            let r = self.headers(self.agent.post(url), accept, token, last_event_id);
            return r
                .header("Content-Type", "application/json")
                .send(body.as_bytes());
        }
        let r = if verb == "DELETE" {
            self.agent.delete(url)
        } else {
            self.agent.get(url)
        };
        self.headers(r, accept, token, last_event_id).call()
    }

    fn headers<B>(
        &self,
        mut r: ureq::RequestBuilder<B>,
        accept: &str,
        token: &str,
        last_event_id: Option<&str>,
    ) -> ureq::RequestBuilder<B> {
        for (k, v) in &self.headers {
            r = r.header(k.as_str(), v.as_str());
        }
        r = r
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", accept);
        if let Some(s) = self.session() {
            r = r.header("Mcp-Session-Id", s.as_str());
        }
        if let Some(p) = self.protocol.lock().expect("protocol lock").as_ref() {
            r = r.header("MCP-Protocol-Version", p.as_str());
        }
        if let Some(id) = last_event_id {
            r = r.header("Last-Event-ID", id);
        }
        r
    }

    /// Write one JSON-RPC message to the output as one line, and flush. Returns the message, or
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
        let mut out = self.out.lock().expect("output lock");
        let line = serde_json::to_string(msg).unwrap_or_default();
        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
            warn!(server = %self.id, "the output is closed");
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
        if ids.is_empty() {
            return;
        }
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

    /// Read the events of an SSE `body` and emit each `message` event that has data. Each id an
    /// event answers leaves `pending`. With `until_answered`, return as soon as `pending` is
    /// empty. Returns the number of messages emitted.
    fn read_stream(
        &self,
        body: impl Read,
        pending: &mut Vec<Value>,
        cursor: &mut Cursor,
        until_answered: bool,
    ) -> usize {
        let mut reader = BufReader::new(body);
        let mut count = 0;
        while let Some(event) = next_event(&mut reader) {
            if let Some(id) = event.id {
                cursor.last_id = (!id.is_empty()).then_some(id);
            }
            if let Some(ms) = event.retry {
                cursor.retry = Some(Duration::from_millis(ms));
            }
            if event.data.is_empty() || event.kind.as_deref().is_some_and(|k| k != "message") {
                continue;
            }
            if let Some(msg) = self.emit(&event.data) {
                count += 1;
                let answered = answered_ids(&msg);
                pending.retain(|p| !answered.contains(p));
            }
            if until_answered && pending.is_empty() {
                break;
            }
        }
        count
    }

    /// Read the SSE answer to the requests `pending` until each one is answered. A stream that
    /// ends first is resumed with a GET that carries `Last-Event-ID`, when its events had ids
    /// (MCP 2025-11-25). The ids no event answered get an error.
    fn pump_request(&self, body: impl Read, mut pending: Vec<Value>) {
        let mut cursor = Cursor::default();
        self.read_stream(body, &mut pending, &mut cursor, true);
        let mut resumes = 0;
        while !pending.is_empty() && resumes < MAX_RESUMES && !self.closing.load(Ordering::SeqCst) {
            let Some(last) = cursor.last_id.clone() else {
                break;
            };
            resumes += 1;
            std::thread::sleep(cursor.retry.unwrap_or(RESUME_DELAY).min(LISTEN_BACKOFF_MAX));
            match self.send("GET", &self.url, None, ACCEPT_SSE, Some(&last)) {
                Ok(r) if r.status().is_success() && is_event_stream(&r) => {
                    debug!(server = %self.id, "a request stream is resumed");
                    self.read_stream(r.into_body().into_reader(), &mut pending, &mut cursor, true);
                }
                Ok(r) => {
                    debug!(server = %self.id, status = r.status().as_u16(), "no resumed stream")
                }
                Err(Failure::Auth(why) | Failure::Other(why)) => {
                    debug!(server = %self.id, reason = %why, "no resumed stream")
                }
            }
        }
        self.fail(
            &pending,
            &Failure::Other("the stream ended before the answer".into()),
        );
    }

    /// Read the answer to a POST of the streamable HTTP transport.
    fn answer(self: &Arc<Self>, response: Response, ids: Vec<Value>) {
        if let Some(s) = header(&response, "mcp-session-id") {
            *self.session.lock().expect("session lock") = Some(s);
        }
        let status = response.status().as_u16();
        if status == 202 || status == 204 {
            return;
        }
        if (200..300).contains(&status) && is_event_stream(&response) {
            let body = response.into_body().into_reader();
            if ids.is_empty() {
                // A stream with no request behind it: read it to its end on its own thread.
                let shared = Arc::clone(self);
                std::thread::spawn(move || {
                    shared.read_stream(body, &mut Vec::new(), &mut Cursor::default(), false)
                });
            } else {
                self.pump_request(body, ids);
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
                let why = if status == 404 && self.session().is_some() {
                    "the session expired (HTTP 404)".to_string()
                } else {
                    format!("HTTP {status}")
                };
                self.fail(&ids, &Failure::Other(why));
            }
        }
    }

    /// POST one message of the input and handle its answer. HTTP 404 on a session starts a new
    /// session ([`Shared::renew`]) and sends the message once more.
    fn deliver(self: &Arc<Self>, line: &str, ids: Vec<Value>, initialize: bool) {
        let stale = self.session();
        let response = match self.send("POST", &self.url, Some(line), ACCEPT_ANY, None) {
            Ok(r) => r,
            Err(failure) => return self.fail(&ids, &failure),
        };
        let response = match stale {
            Some(stale) if response.status().as_u16() == 404 && !initialize => {
                if let Err(failure) = self.renew(&stale) {
                    return self.fail(&ids, &failure);
                }
                match self.send("POST", &self.url, Some(line), ACCEPT_ANY, None) {
                    Ok(r) => r,
                    Err(failure) => return self.fail(&ids, &failure),
                }
            }
            _ => response,
        };
        self.answer(response, ids);
    }

    /// Start a new session after the server forgot `stale`: send the kept `initialize` again,
    /// take its session and protocol version, and send the kept `notifications/initialized`.
    /// Their answers go nowhere: the harness has had its own.
    fn renew(&self, stale: &str) -> Result<(), Failure> {
        let _held = self.renewing.lock().expect("renew lock");
        if self.session().as_deref() != Some(stale) {
            // Another request started the new session while this one waited.
            return Ok(());
        }
        let expired = || Failure::Other("the session expired (HTTP 404)".into());
        let init = self
            .init_line
            .lock()
            .expect("init lock")
            .clone()
            .ok_or_else(expired)?;
        let init_id = self.init_id.lock().expect("init lock").clone();
        warn!(server = %self.id, "the session expired: a new session starts");
        *self.session.lock().expect("session lock") = None;
        *self.protocol.lock().expect("protocol lock") = None;
        let response = self.send("POST", &self.url, Some(&init), ACCEPT_ANY, None)?;
        if let Some(s) = header(&response, "mcp-session-id") {
            *self.session.lock().expect("session lock") = Some(s);
        }
        let version = quiet_answer(response, init_id.as_ref())
            .and_then(|m| {
                m.pointer("/result/protocolVersion")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .ok_or_else(|| Failure::Other("the server started no new session".into()))?;
        *self.protocol.lock().expect("protocol lock") = Some(version);
        let initialized = self.initialized_line.lock().expect("init lock").clone();
        if let Some(line) = initialized {
            self.send("POST", &self.url, Some(&line), ACCEPT_ANY, None)?;
        }
        Ok(())
    }

    /// Wait `delay`, or less when the bridge closes.
    fn pause(&self, delay: Duration) {
        let until = Instant::now() + delay;
        while Instant::now() < until && !self.closing.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50).min(delay));
        }
    }

    /// Keep the GET stream of the streamable HTTP transport open and emit its messages. When it
    /// ends, open it again after a backoff, with `Last-Event-ID` when its events had ids. HTTP
    /// 405 means the server offers none. The bridge stops after [`LISTEN_FAILURES`] failed opens
    /// in a row, after an auth failure, and at the end of input.
    fn listen(&self) {
        let mut cursor = Cursor::default();
        let mut delay = LISTEN_BACKOFF;
        let mut failures = 0;
        while !self.closing.load(Ordering::SeqCst) {
            match self.send(
                "GET",
                &self.url,
                None,
                ACCEPT_SSE,
                cursor.last_id.as_deref(),
            ) {
                Ok(r) if r.status().as_u16() == 405 => {
                    debug!(server = %self.id, "the server offers no GET stream");
                    return;
                }
                Ok(r) if r.status().is_success() && is_event_stream(&r) => {
                    failures = 0;
                    let body = r.into_body().into_reader();
                    if self.read_stream(body, &mut Vec::new(), &mut cursor, false) > 0 {
                        delay = LISTEN_BACKOFF;
                    }
                }
                Ok(r) => {
                    failures += 1;
                    debug!(server = %self.id, status = r.status().as_u16(), "no GET stream");
                }
                Err(Failure::Auth(why)) => {
                    debug!(server = %self.id, reason = %why, "no GET stream");
                    return;
                }
                Err(Failure::Other(why)) => {
                    failures += 1;
                    debug!(server = %self.id, reason = %why, "no GET stream");
                }
            }
            if failures >= LISTEN_FAILURES {
                debug!(server = %self.id, "the GET stream is not opened again");
                return;
            }
            self.pause(cursor.retry.unwrap_or(delay));
            delay = (delay * 2).min(LISTEN_BACKOFF_MAX);
        }
    }
}

/// The answer to the request `id` in `response`, read whole and written nowhere.
fn quiet_answer(response: Response, id: Option<&Value>) -> Option<Value> {
    if !response.status().is_success() {
        return None;
    }
    let matches = |m: &Value| m.get("id") == id && m.get("result").is_some();
    if is_event_stream(&response) {
        let mut reader = BufReader::new(response.into_body().into_reader());
        while let Some(event) = next_event(&mut reader) {
            if let Ok(m) = serde_json::from_str::<Value>(&event.data)
                && matches(&m)
            {
                return Some(m);
            }
        }
        return None;
    }
    let text = response
        .into_body()
        .with_config()
        .limit(16 << 20)
        .read_to_string()
        .ok()?;
    serde_json::from_str(&text).ok().filter(matches)
}

fn streamable_loop(shared: &Arc<Shared>, rx: &Receiver<Input>) -> Result<()> {
    let mut listening = false;
    loop {
        let line = match rx.recv() {
            Ok(Input::Line(line)) => line,
            Ok(Input::Closed(_)) => continue,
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
                "the input line is not JSON",
            );
            continue;
        };
        let ids = request_ids(&msg);
        match method(&msg) {
            // The session starts in order: `initialize` is answered before anything else goes.
            Some("initialize") => {
                *shared.init_id.lock().expect("init lock") = msg.get("id").cloned();
                *shared.init_line.lock().expect("init lock") = Some(line.clone());
                shared.deliver(&line, ids, true);
            }
            Some("notifications/initialized") => {
                *shared.initialized_line.lock().expect("init lock") = Some(line.clone());
                shared.deliver(&line, ids, false);
                if !listening {
                    listening = true;
                    let s = Arc::clone(shared);
                    std::thread::spawn(move || s.listen());
                }
            }
            // A request waits for its answer on its own thread.
            _ if !ids.is_empty() => {
                *shared.inflight.0.lock().expect("inflight lock") += 1;
                let s = Arc::clone(shared);
                std::thread::spawn(move || {
                    s.deliver(&line, ids, false);
                    *s.inflight.0.lock().expect("inflight lock") -= 1;
                    s.inflight.1.notify_all();
                });
            }
            // A notification or a reply to the server goes in order: the server takes it with 202.
            _ => shared.deliver(&line, ids, false),
        }
    }
    // The answers to the requests in flight still go out, for a short time.
    let (count, done) = &shared.inflight;
    let left = count.lock().expect("inflight lock");
    drop(
        done.wait_timeout_while(left, DRAIN_TIMEOUT, |n| *n > 0)
            .expect("inflight lock"),
    );
    shared.closing.store(true, Ordering::SeqCst);
    if shared.session().is_some() {
        match shared.send("DELETE", &shared.url, None, "application/json", None) {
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

/// Open a legacy SSE stream of a new generation. Its thread sends the resolved endpoint on the
/// returned channel, emits every later `message` event while its generation is the current one,
/// and sends [`Input::Closed`] with its generation when the stream ends.
fn connect_legacy(shared: &Arc<Shared>, tx: &Sender<Input>) -> Result<String, Failure> {
    let generation = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let response = shared.send("GET", &shared.url, None, ACCEPT_SSE, None)?;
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
            if s.generation.load(Ordering::SeqCst) != generation {
                // A newer stream replaced this one.
                return;
            }
            match event.kind.as_deref() {
                Some("endpoint") => {
                    if let Some(etx) = endpoint.take() {
                        let _ = etx
                            .send(resolve_endpoint(&s.url, &event.data).map_err(|e| e.to_string()));
                    }
                }
                None | Some("message") if !event.data.is_empty() => {
                    s.emit(&event.data);
                }
                _ => {}
            }
        }
        let _ = closed.send(Input::Closed(generation));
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
            Ok(Input::Closed(generation))
                if endpoint.is_some() && generation == shared.generation.load(Ordering::SeqCst) =>
            {
                bail!("the MCP server {} closed its event stream", shared.id)
            }
            // The stream of an older generation, or of a connection that never gave an endpoint.
            Ok(Input::Closed(_)) => continue,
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
                "the input line is not JSON",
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
        match shared.send("POST", &target, Some(&line), ACCEPT_ANY, None) {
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
    /// The `data` lines, joined with `\n`. Empty data is not dispatched.
    data: String,
    /// The `id` field, when the event has one. An empty value clears the last event id.
    id: Option<String>,
    /// The `retry` field in milliseconds, when the event has a valid one.
    retry: Option<u64>,
}

/// Read the next event of an SSE stream, or `None` at its end. An event is returned when it has
/// any of the fields `data`, `id` or `retry`.
fn next_event(reader: &mut impl BufRead) -> Option<Event> {
    let mut event = Event::default();
    let mut has_field = false;
    let mut has_data = false;
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return has_field.then_some(event),
            Ok(_) => {}
        }
        let text = line.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            if has_field {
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
                has_field = true;
            }
            // An id with a NUL is ignored (WHATWG HTML, server-sent events).
            "id" if !value.contains('\0') => {
                event.id = Some(value.to_string());
                has_field = true;
            }
            "retry" => {
                if let Ok(ms) = value.parse() {
                    event.retry = Some(ms);
                    has_field = true;
                }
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
        let text = ": hi\nevent: endpoint\ndata: /messages?s=1\n\ndata: {\"a\":\ndata: 1}\r\n\r\n\
                    id: 3\nretry: 20\ndata:\n\n";
        let mut r = BufReader::new(text.as_bytes());
        assert_eq!(
            next_event(&mut r),
            Some(Event {
                kind: Some("endpoint".into()),
                data: "/messages?s=1".into(),
                ..Event::default()
            })
        );
        assert_eq!(next_event(&mut r).unwrap().data, "{\"a\":\n1}");
        // A priming event: an id, a retry, and no data to dispatch.
        assert_eq!(
            next_event(&mut r),
            Some(Event {
                id: Some("3".into()),
                retry: Some(20),
                ..Event::default()
            })
        );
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

    #[test]
    fn a_batch_answer_answers_each_of_its_ids() {
        assert_eq!(
            answered_ids(&json!([
                {"jsonrpc":"2.0","id":1,"result":{}},
                {"jsonrpc":"2.0","id":2,"error":{"code":1,"message":"x"}},
                {"jsonrpc":"2.0","method":"n"}
            ])),
            [json!(1), json!(2)]
        );
        assert!(answered_ids(&json!({"jsonrpc":"2.0","id":3,"method":"x"})).is_empty());
    }
}
