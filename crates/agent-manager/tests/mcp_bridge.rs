//! End to end: `mcp::oauth::bridge` between stdio and a mock remote MCP server on loopback.
//! A JSON answer, an SSE answer, the session and protocol headers, a refresh after HTTP 401, the
//! sign-in error when there is no grant, and the legacy SSE transport.
#![cfg(feature = "mcp-auth")]

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_manager::config::{McpServer, McpTransport};
use agent_manager::credentials::MemorySecretStore;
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
