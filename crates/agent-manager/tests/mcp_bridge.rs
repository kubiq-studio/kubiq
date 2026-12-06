//! End to end: `mcp::oauth::bridge` between stdio and a mock remote MCP server on loopback.
//! A JSON answer, an SSE answer, the session and protocol headers, a refresh after HTTP 401, the
//! sign-in error when there is no grant, the legacy SSE transport, a new session after HTTP 404,
//! a resumed SSE stream, requests that do not wait for each other, a batch answer on SSE, the
//! relay to a bridge in another process, and a log that never reaches stdout.
#![cfg(feature = "mcp-auth")]

use std::collections::HashMap;
use std::io::{BufReader, Cursor, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_manager::config::{McpServer, McpTransport};
use agent_manager::credentials::MemorySecretStore;
use agent_manager::mcp::oauth::relay::{RelayHost, relay};
use agent_manager::mcp::oauth::{Grant, GrantStore, SecretGrantStore, bridge};
use serde_json::{Value, json};

/// One request the mock saw.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// What the mock does with one request.
enum Reply {
    Plain(tiny_http::Response<Cursor<Vec<u8>>>),
    /// Keep the connection as an open SSE stream: write the first events, then each string the
    /// channel gives.
    Stream(String, mpsc::Receiver<String>),
}

fn json_reply(status: u16, v: &Value) -> Reply {
    Reply::Plain(
        tiny_http::Response::from_string(v.to_string())
            .with_status_code(status)
            .with_header(
                tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
            ),
    )
}

fn sse_reply(events: &str) -> Reply {
    Reply::Plain(
        tiny_http::Response::from_string(events).with_header(
            tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
        ),
    )
}

fn status(code: u16) -> Reply {
    Reply::Plain(tiny_http::Response::from_string("").with_status_code(code))
}

/// Start a mock on a random port, with `handle` answering each request on its own thread.
fn mock(handle: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> (String, Log) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let log: Log = Arc::default();
    let handle = Arc::new(handle);
    let l = log.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let handle = handle.clone();
            let log = l.clone();
            std::thread::spawn(move || {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let seen = Seen {
                    method: request.method().as_str().to_string(),
                    path: request.url().to_string(),
                    headers: request
                        .headers()
                        .iter()
                        .map(|h| {
                            (
                                h.field.as_str().as_str().to_ascii_lowercase(),
                                h.value.as_str().to_string(),
                            )
                        })
                        .collect(),
                    body,
                };
                log.lock().unwrap().push(seen.clone());
                match handle(&seen) {
                    Reply::Plain(r) => {
                        let _ = request.respond(r);
                    }
                    Reply::Stream(first, more) => {
                        let mut w = request.into_writer();
                        let chunk = |w: &mut Box<dyn Write + Send>, s: &str| {
                            write!(w, "{:x}\r\n{s}\r\n", s.len())
                                .and_then(|()| w.flush())
                                .is_ok()
                        };
                        let _ = write!(
                            w,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                             Transfer-Encoding: chunked\r\n\r\n"
                        );
                        if !chunk(&mut w, &first) {
                            return;
                        }
                        for event in more {
                            if !chunk(&mut w, &event) {
                                return;
                            }
                        }
                        // The channel is closed: end the stream.
                        let _ = write!(w, "0\r\n\r\n").and_then(|()| w.flush());
                    }
                }
            });
        }
    });
    (base, log)
}

#[derive(Clone, Default)]
struct Out(Arc<Mutex<Vec<u8>>>);

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Out {
    /// The output lines as JSON, once there are `n` of them (5 s at most).
    fn lines(&self, n: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
            let lines: Vec<Value> = text
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            if lines.len() >= n || Instant::now() > deadline {
                return lines;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn server(id: &str, url: &str, transport: McpTransport) -> McpServer {
    McpServer {
        id: id.into(),
        transport,
        command: None,
        args: vec![],
        env: Default::default(),
        url: Some(url.into()),
        headers: [("X-Team".to_string(), "t1".to_string())].into(),
        oauth: None,
    }
}

fn store_with(base: &str, resource: &str, access: &str) -> Arc<SecretGrantStore> {
    let dir = tempfile::TempDir::new().unwrap().keep();
    let store = SecretGrantStore::new(Box::new(MemorySecretStore::new()), dir);
    store
        .save(&Grant {
            resource: resource.into(),
            server_url: Some(resource.into()),
            issuer: format!("{base}/as"),
            token_endpoint: format!("{base}/token"),
            client_id: "c1".into(),
            client_secret: None,
            secret_in_body: false,
            redirect_uri: "http://127.0.0.1:1/callback".into(),
            access_token: access.into(),
            refresh_token: Some("rt-1".into()),
            expires_at_ms: Some(agent_manager::mcp::oauth::now_ms() + 3_600_000),
            scope: None,
        })
        .unwrap();
    Arc::new(store)
}

fn stdin(lines: &[Value]) -> Cursor<Vec<u8>> {
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    Cursor::new(text.into_bytes())
}

fn method_of(seen: &Seen) -> String {
    serde_json::from_str::<Value>(&seen.body)
        .ok()
        .and_then(|v| v["method"].as_str().map(str::to_string))
        .unwrap_or_default()
}

#[test]
fn json_and_sse_answers_with_the_session_and_protocol_headers() {
    let (base, log) = mock(
        |seen| match (seen.method.as_str(), method_of(seen).as_str()) {
            ("POST", "initialize") => match json_reply(
                200,
                &json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}),
            ) {
                Reply::Plain(r) => Reply::Plain(
                    r.with_header(tiny_http::Header::from_bytes("Mcp-Session-Id", "s-1").unwrap()),
                ),
                other => other,
            },
            ("POST", "notifications/initialized") => status(202),
            ("POST", "tools/list") => sse_reply(
                "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n\
             data: {\"jsonrpc\":\"2.0\",\"id\":2,\n\
             data: \"result\":{\"tools\":[]}}\n\n",
            ),
            ("GET", _) => status(405),
            ("DELETE", _) => status(200),
            _ => status(500),
        },
    );
    let url = format!("{base}/mcp");
    let store = store_with(&base, &url, "at-1");
    let out = Out::default();
    bridge::run(
        &server("gh", &url, McpTransport::Http),
        store,
        stdin(&[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        ]),
        out.clone(),
    )
    .unwrap();

    let lines = out.lines(3);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(lines[1]["method"], "notifications/progress");
    assert_eq!(lines[2]["id"], 2);
    assert_eq!(lines.len(), 3);

    let seen = log.lock().unwrap().clone();
    let init = &seen[0];
    assert_eq!(init.header("authorization"), Some("Bearer at-1"));
    assert_eq!(init.header("x-team"), Some("t1"));
    assert!(init.header("accept").unwrap().contains("text/event-stream"));
    assert_eq!(init.header("mcp-session-id"), None);
    let list = seen.iter().find(|s| method_of(s) == "tools/list").unwrap();
    assert_eq!(list.header("mcp-session-id"), Some("s-1"));
    assert_eq!(list.header("mcp-protocol-version"), Some("2025-06-18"));
    let delete = seen.iter().find(|s| s.method == "DELETE").unwrap();
    assert_eq!(delete.header("mcp-session-id"), Some("s-1"));
}

#[test]
fn a_401_refreshes_once_and_sends_again() {
    let (base, log) = mock(|seen| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/token") => {
            assert!(seen.body.contains("grant_type=refresh_token"));
            json_reply(
                200,
                &json!({"access_token":"at-2","token_type":"Bearer","expires_in":3600}),
            )
        }
        ("POST", "/mcp") if seen.header("authorization") == Some("Bearer at-2") => {
            json_reply(200, &json!({"jsonrpc":"2.0","id":7,"result":{}}))
        }
        ("POST", "/mcp") => status(401),
        _ => status(404),
    });
    let url = format!("{base}/mcp");
    let store = store_with(&base, &url, "at-1");
    let out = Out::default();
    bridge::run(
        &server("gh", &url, McpTransport::Http),
        store.clone(),
        stdin(&[json!({"jsonrpc":"2.0","id":7,"method":"ping"})]),
        out.clone(),
    )
    .unwrap();
    assert_eq!(out.lines(1)[0]["id"], 7);
    assert!(out.lines(1)[0].get("result").is_some());
    assert_eq!(store.load(&url).unwrap().unwrap().access_token, "at-2");
    let paths: Vec<_> = log.lock().unwrap().iter().map(|s| s.path.clone()).collect();
    assert_eq!(paths, ["/mcp", "/token", "/mcp"]);
}

#[test]
fn no_grant_answers_initialize_with_the_sign_in_error() {
    let dir = tempfile::TempDir::new().unwrap();
    let store = Arc::new(SecretGrantStore::new(
        Box::new(MemorySecretStore::new()),
        dir.path(),
    ));
    let out = Out::default();
    // Port 9 (discard): the bridge must not even try it.
    bridge::run(
        &server("gh", "http://127.0.0.1:9/mcp", McpTransport::Http),
        store,
        stdin(&[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        ]),
        out.clone(),
    )
    .unwrap();
    let lines = out.lines(1);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["error"]["code"], bridge::NEEDS_SIGN_IN);
    let message = lines[0]["error"]["message"].as_str().unwrap();
    assert!(message.contains("am mcp login gh"), "{message}");
}

#[test]
fn insufficient_scope_is_a_sign_in_error() {
    let (base, _log) = mock(|_| match status(403) {
        Reply::Plain(r) => Reply::Plain(
            r.with_header(
                tiny_http::Header::from_bytes(
                    "WWW-Authenticate",
                    "Bearer error=\"insufficient_scope\", scope=\"admin\"",
                )
                .unwrap(),
            ),
        ),
        other => other,
    });
    let url = format!("{base}/mcp");
    let out = Out::default();
    bridge::run(
        &server("gh", &url, McpTransport::Http),
        store_with(&base, &url, "at-1"),
        stdin(&[json!({"jsonrpc":"2.0","id":"a","method":"tools/call"})]),
        out.clone(),
    )
    .unwrap();
    assert_eq!(out.lines(1)[0]["error"]["code"], bridge::NEEDS_SIGN_IN);
}

#[test]
fn the_legacy_sse_transport_posts_to_the_endpoint_and_reads_the_stream() {
    let pushes: Arc<Mutex<Option<mpsc::Sender<String>>>> = Arc::default();
    let p = pushes.clone();
    let (base, log) = mock(
        move |seen| match (seen.method.as_str(), seen.path.as_str()) {
            ("GET", "/sse") => {
                let (tx, rx) = mpsc::channel();
                *p.lock().unwrap() = Some(tx);
                Reply::Stream("event: endpoint\ndata: /messages?session=x\n\n".into(), rx)
            }
            ("POST", "/messages?session=x") => {
                let msg: Value = serde_json::from_str(&seen.body).unwrap();
                let answer = json!({"jsonrpc":"2.0","id":msg["id"],"result":{"ok":true}});
                if let Some(tx) = p.lock().unwrap().as_ref() {
                    tx.send(format!("event: message\ndata: {answer}\n\n"))
                        .unwrap();
                }
                status(202)
            }
            _ => status(404),
        },
    );
    let url = format!("{base}/sse");
    let out = Out::default();
    bridge::run(
        &server("old", &url, McpTransport::Sse),
        store_with(&base, &url, "at-1"),
        stdin(&[json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})]),
        out.clone(),
    )
    .unwrap();
    let lines = out.lines(1);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["ok"], true);
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen[0].header("authorization"), Some("Bearer at-1"));
    assert_eq!(seen[1].path, "/messages?session=x");
    assert_eq!(seen[1].header("authorization"), Some("Bearer at-1"));
    drop(pushes);
}

/// An input that stays open until its sender is dropped.
struct Feed {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
}

impl Read for Feed {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.buf.is_empty() {
            match self.rx.recv() {
                Ok(bytes) => self.buf = bytes,
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len());
        out[..n].copy_from_slice(&self.buf[..n]);
        self.buf.drain(..n);
        Ok(n)
    }
}

/// An open input, and the sender that writes its lines.
fn feed() -> (mpsc::Sender<Vec<u8>>, BufReader<Feed>) {
    let (tx, rx) = mpsc::channel();
    (
        tx,
        BufReader::new(Feed {
            rx,
            buf: Vec::new(),
        }),
    )
}

fn send(tx: &mpsc::Sender<Vec<u8>>, line: Value) {
    tx.send(format!("{line}\n").into_bytes()).unwrap();
}

fn with_session(reply: Reply, session: &str) -> Reply {
    match reply {
        Reply::Plain(r) => Reply::Plain(
            r.with_header(tiny_http::Header::from_bytes("Mcp-Session-Id", session).unwrap()),
        ),
        other => other,
    }
}

fn init_answer() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25"}})
}

#[test]
fn an_expired_session_starts_again_and_the_request_is_sent_again() {
    let sessions = Arc::new(Mutex::new(0));
    let n = sessions.clone();
    let (base, log) = mock(
        move |seen| match (seen.method.as_str(), method_of(seen).as_str()) {
            ("POST", "initialize") => {
                let mut n = n.lock().unwrap();
                *n += 1;
                with_session(json_reply(200, &init_answer()), &format!("s-{n}"))
            }
            ("POST", "notifications/initialized") => status(202),
            ("POST", "tools/list") if seen.header("mcp-session-id") == Some("s-1") => status(404),
            ("POST", "tools/list") => {
                json_reply(200, &json!({"jsonrpc":"2.0","id":2,"result":{"tools":[]}}))
            }
            _ => status(405),
        },
    );
    let url = format!("{base}/mcp");
    let (tx, input) = feed();
    let out = Out::default();
    let o = out.clone();
    let store = store_with(&base, &url, "at-1");
    let s = server("gh", &url, McpTransport::Http);
    let bridge = std::thread::spawn(move || bridge::run(&s, store, input, o));
    send(
        &tx,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    send(
        &tx,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
    send(&tx, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let lines = out.lines(2);
    drop(tx);
    bridge.join().unwrap().unwrap();

    // The harness sees one answer to `initialize`: the one sent again goes nowhere.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1]["id"], 2);
    assert!(lines[1].get("result").is_some(), "{lines:?}");
    let seen = log.lock().unwrap().clone();
    let count = |m: &str| seen.iter().filter(|s| method_of(s) == m).count();
    assert_eq!(count("initialize"), 2);
    assert_eq!(count("notifications/initialized"), 2);
    let last = seen
        .iter()
        .rev()
        .find(|s| method_of(s) == "tools/list")
        .unwrap();
    assert_eq!(last.header("mcp-session-id"), Some("s-2"));
    assert_eq!(last.header("mcp-protocol-version"), Some("2025-11-25"));
}

#[test]
fn a_stream_that_ends_before_its_answer_is_resumed_with_the_last_event_id() {
    let (base, log) = mock(
        |seen| match (seen.method.as_str(), method_of(seen).as_str()) {
            ("POST", "initialize") => json_reply(200, &init_answer()),
            ("POST", "tools/call") => {
                // A priming event, a progress event, then the stream ends with no answer.
                let (_, closed) = mpsc::channel();
                Reply::Stream(
                    "id: e1\nretry: 10\ndata:\n\n\
                 id: e2\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n"
                        .into(),
                    closed,
                )
            }
            ("GET", _) if seen.header("last-event-id") == Some("e2") => sse_reply(
                "id: e3\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}\n\n",
            ),
            _ => status(405),
        },
    );
    let url = format!("{base}/mcp");
    let out = Out::default();
    let (tx, input) = feed();
    let o = out.clone();
    let store = store_with(&base, &url, "at-1");
    let s = server("gh", &url, McpTransport::Http);
    let bridge = std::thread::spawn(move || bridge::run(&s, store, input, o));
    send(
        &tx,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    send(&tx, json!({"jsonrpc":"2.0","id":2,"method":"tools/call"}));
    let lines = out.lines(3);
    drop(tx);
    bridge.join().unwrap().unwrap();

    // The priming event has no data: nothing is written for it.
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[1]["method"], "notifications/progress");
    assert_eq!(lines[2]["id"], 2);
    assert_eq!(lines[2]["result"]["ok"], true);
    let seen = log.lock().unwrap().clone();
    let resume = seen.iter().find(|s| s.method == "GET").unwrap();
    assert_eq!(resume.header("last-event-id"), Some("e2"));
    assert_eq!(resume.header("authorization"), Some("Bearer at-1"));
}

#[test]
fn a_slow_request_does_not_hold_back_the_next_one() {
    let (release, slow) = mpsc::channel::<()>();
    let slow = Arc::new(Mutex::new(slow));
    let (base, _log) = mock(
        move |seen| match (seen.method.as_str(), method_of(seen).as_str()) {
            ("POST", "initialize") => json_reply(200, &init_answer()),
            ("POST", "notifications/initialized" | "notifications/cancelled") => status(202),
            ("POST", "tools/call") => {
                let _ = slow.lock().unwrap().recv_timeout(Duration::from_secs(10));
                json_reply(200, &json!({"jsonrpc":"2.0","id":2,"result":{}}))
            }
            ("POST", "ping") => json_reply(200, &json!({"jsonrpc":"2.0","id":3,"result":{}})),
            _ => status(405),
        },
    );
    let url = format!("{base}/mcp");
    let out = Out::default();
    let (tx, input) = feed();
    let o = out.clone();
    let store = store_with(&base, &url, "at-1");
    let s = server("gh", &url, McpTransport::Http);
    let bridge = std::thread::spawn(move || bridge::run(&s, store, input, o));
    send(
        &tx,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    send(
        &tx,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
    send(&tx, json!({"jsonrpc":"2.0","id":2,"method":"tools/call"}));
    send(
        &tx,
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}),
    );
    send(&tx, json!({"jsonrpc":"2.0","id":3,"method":"ping"}));
    let early = out.lines(2);
    assert_eq!(
        early.len(),
        2,
        "the ping waited for the slow call: {early:?}"
    );
    assert_eq!(early[1]["id"], 3);
    release.send(()).unwrap();
    let lines = out.lines(3);
    assert_eq!(lines[2]["id"], 2);
    drop(tx);
    bridge.join().unwrap().unwrap();
}

#[test]
fn a_batch_answer_on_sse_answers_every_request_of_the_batch() {
    let open: Arc<Mutex<Option<mpsc::Sender<String>>>> = Arc::default();
    let o = open.clone();
    let (base, _log) = mock(move |seen| match seen.method.as_str() {
        "POST" if method_of(seen) == "initialize" => json_reply(200, &init_answer()),
        "POST" => {
            // The answer to both requests in one event, and the stream stays open.
            let (tx, rx) = mpsc::channel();
            *o.lock().unwrap() = Some(tx);
            Reply::Stream(
                "data: [{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}},\
                 {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{}}]\n\n"
                    .into(),
                rx,
            )
        }
        _ => status(405),
    });
    let url = format!("{base}/mcp");
    let out = Out::default();
    let (tx, input) = feed();
    let w = out.clone();
    let store = store_with(&base, &url, "at-1");
    let s = server("gh", &url, McpTransport::Http);
    let bridge = std::thread::spawn(move || bridge::run(&s, store, input, w));
    send(
        &tx,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    send(
        &tx,
        json!([
            {"jsonrpc":"2.0","id":2,"method":"a"},
            {"jsonrpc":"2.0","id":3,"method":"b"}
        ]),
    );
    let lines = out.lines(2);
    assert_eq!(lines[1][1]["id"], 3);
    // The stream ends: no request of the batch is still pending, so no error follows.
    drop(open.lock().unwrap().take());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(out.lines(2).len(), 2, "{:?}", out.lines(3));
    drop(tx);
    bridge.join().unwrap().unwrap();
}

#[test]
fn a_relay_reaches_the_bridge_of_its_host_and_holds_no_grant() {
    let (base, log) = mock(
        |seen| match (seen.method.as_str(), method_of(seen).as_str()) {
            ("POST", "initialize") => json_reply(200, &init_answer()),
            ("POST", "tools/list") => {
                json_reply(200, &json!({"jsonrpc":"2.0","id":2,"result":{"tools":[]}}))
            }
            _ => status(405),
        },
    );
    let url = format!("{base}/mcp");
    let host = RelayHost::start(
        vec![server("gh", &url, McpTransport::Http)],
        store_with(&base, &url, "at-1"),
    )
    .unwrap();

    let out = Out::default();
    relay(
        host.port(),
        "gh",
        host.token(),
        stdin(&[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        ]),
        out.clone(),
    )
    .unwrap();
    let lines = out.lines(2);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(lines[1]["id"], 2);
    let seen = log.lock().unwrap().clone();
    assert!(
        seen.iter()
            .all(|s| s.header("authorization") == Some("Bearer at-1"))
    );
    assert!(seen.iter().all(|s| s.header("x-team") == Some("t1")));

    // A wrong token, or a server the host does not bridge: the host closes the connection.
    for (token, id) in [("wrong", "gh"), (host.token(), "other")] {
        let out = Out::default();
        relay(
            host.port(),
            id,
            token,
            stdin(&[json!({"jsonrpc":"2.0","id":1,"method":"ping"})]),
            out.clone(),
        )
        .unwrap();
        assert!(out.0.lock().unwrap().is_empty());
    }
}

#[cfg(feature = "cli")]
#[test]
fn the_bridge_binary_writes_only_json_rpc_to_stdout() {
    use std::process::{Command, Stdio};

    let home = tempfile::TempDir::new().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-manager"))
        .args(["mcp", "bridge", "gh"])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("AM_CREDENTIALS_ENGINE", "files")
        .env("AM_MCP_BRIDGE_URL", "http://127.0.0.1:9/mcp")
        .env("RUST_LOG", "debug")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let line = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    writeln!(child.stdin.take().unwrap(), "{line}").unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "stdout: {stdout}\nstderr: {stderr}");
    let answer: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(answer["error"]["code"], bridge::NEEDS_SIGN_IN);
    // The log of the failed request is on stderr.
    assert!(stderr.contains("not delivered"), "{stderr}");
}
