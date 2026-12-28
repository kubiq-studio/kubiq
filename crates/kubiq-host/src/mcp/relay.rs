//! The stdio relay: the proxy route for an ACP agent that cannot speak MCP over HTTP (`D248`).
//!
//! An ACP agent that does not advertise `mcpCapabilities.http` takes only stdio servers. For it the
//! run is composed with [`relay_server`]: the Kubiq executable itself, run as
//! `kubiq mcp-relay <url>`. [`run`] reads newline-delimited JSON-RPC on standard input, posts each
//! message to the proxy route, and writes each answer on standard output as one line: a JSON body
//! as it is, an event stream one event at a time. A request that gets no answer of its own gets a
//! JSON-RPC error ([`serve`] says in which order messages are posted).
//!
//! The bearer comes in the environment variable [`TOKEN_VAR`], never on the command line, where
//! every process on the machine could read it.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use agent_manager::config::{McpServer, McpTransport};
use serde_json::{Value, json};

/// The hidden subcommand of the Kubiq executable that runs the relay.
pub const SUBCOMMAND: &str = "mcp-relay";

/// The environment variable that carries the agent's bearer to the relay.
pub const TOKEN_VAR: &str = "KUBIQ_MCP_RELAY_TOKEN";

/// The stdio server that relays `url`, a proxy route, for an agent whose bearer is `token`.
pub fn relay_server(id: &str, url: &str, token: &str) -> anyhow::Result<McpServer> {
    let exe = std::env::current_exe()?;
    Ok(McpServer {
        id: id.to_string(),
        transport: McpTransport::Stdio,
        command: Some(exe.to_string_lossy().into_owned()),
        args: vec![SUBCOMMAND.to_string(), url.to_string()],
        env: BTreeMap::from([(TOKEN_VAR.to_string(), token.to_string())]),
        url: None,
        headers: BTreeMap::new(),
        oauth: None,
    })
}

/// What the relay knows between two messages: the session the server gave, and the protocol
/// version it answered `initialize` with.
#[derive(Default)]
struct Session {
    id: Option<String>,
    version: Option<String>,
}

/// Where the relay writes its lines: standard output, or a buffer in a test.
type Out = Mutex<Box<dyn Write + Send>>;

/// Run the relay until standard input ends. Answers the exit code.
pub fn run(url: &str) -> i32 {
    let Ok(token) = std::env::var(TOKEN_VAR) else {
        eprintln!("kubiq: {TOKEN_VAR} is not set");
        return 2;
    };
    serve(
        url,
        &token,
        std::io::stdin().lock(),
        Box::new(std::io::stdout()),
    );
    0
}

/// Relay every line of `input` to the proxy route at `url`, and write each answer to `out`.
///
/// Every message is posted in order on this thread until `notifications/initialized` is posted,
/// so the handshake reaches the server in its order and every later message carries the session
/// the server gave. After that, a request is posted on a thread of its own, so a long tool call
/// does not hold back a `notifications/cancelled` behind it. A notification and an answer to the
/// server are still posted on this thread, in their order. One lock on `out` keeps every line
/// whole.
pub fn serve(url: &str, token: &str, input: impl BufRead, out: Box<dyn Write + Send>) {
    let token = Arc::new(token.to_string());
    let url = Arc::new(url.to_string());
    let session = Arc::new(Mutex::new(Session::default()));
    let out: Arc<Out> = Arc::new(Mutex::new(out));
    let mut serial = true;
    let mut workers = Vec::new();

    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let method = serde_json::from_str::<Value>(&line)
            .ok()
            .and_then(|message| {
                let request = message.get("id").is_some();
                message
                    .get("method")
                    .and_then(Value::as_str)
                    .map(|method| (method.to_string(), request))
            });
        let request = method.as_ref().is_some_and(|(_, request)| *request);
        if serial || !request {
            post(&url, &token, &line, &session, &out);
            if method.is_some_and(|(method, _)| method == "notifications/initialized") {
                serial = false;
            }
            continue;
        }
        let (url, token, session, out) = (
            Arc::clone(&url),
            Arc::clone(&token),
            Arc::clone(&session),
            Arc::clone(&out),
        );
        let worker = std::thread::spawn(move || post(&url, &token, &line, &session, &out));
        workers.push(worker);
        workers.retain(|worker| !worker.is_finished());
    }
    for worker in workers {
        let _ = worker.join();
    }
    // End the server's session, when it gave one.
    let id = session.lock().ok().and_then(|held| held.id.clone());
    if let Some(id) = id {
        let _ = agent()
            .delete(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Mcp-Session-Id", &id)
            .call();
    }
}

/// Post one message and write what comes back. A request that gets no answer of its own, from a
/// failed connection, an empty or unreadable body, or a stream that ends without it, gets a
/// JSON-RPC error, so the agent never waits for an answer that will not come.
fn post(url: &str, token: &str, line: &str, session: &Mutex<Session>, out: &Out) {
    // The id of a request: a message with a method and an id. An answer to the server has an id
    // and no method, and nothing comes back for it.
    let id = serde_json::from_str::<Value>(line)
        .ok()
        .filter(|message| message.get("method").is_some())
        .and_then(|message| message.get("id").cloned());
    let mut call = agent()
        .post(url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Accept", "application/json, text/event-stream")
        .set("Content-Type", "application/json");
    if let Ok(held) = session.lock() {
        if let Some(session_id) = &held.id {
            call = call.set("Mcp-Session-Id", session_id);
        }
        if let Some(version) = &held.version {
            call = call.set("MCP-Protocol-Version", version);
        }
    }
    let fail = |why: String| {
        if let Some(id) = &id {
            let error =
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": why}});
            write_line(out, &error.to_string());
        }
    };
    let response = match call.send_string(line) {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => {
            return fail(format!("the Kubiq MCP proxy did not answer: {error}"));
        }
    };
    let status = response.status();
    if let Some(session_id) = response.header("Mcp-Session-Id")
        && let Ok(mut held) = session.lock()
    {
        held.id = Some(session_id.to_string());
    }
    let events = response
        .header("Content-Type")
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"));
    let mut answered = false;
    if events {
        let mut data = Vec::new();
        for line in BufReader::new(response.into_reader()).lines() {
            let Ok(line) = line else { break };
            if let Some(value) = line.strip_prefix("data:") {
                data.push(value.strip_prefix(' ').unwrap_or(value).to_string());
            } else if line.is_empty() && !data.is_empty() {
                answered |= answer(&data.join("\n"), id.as_ref(), session, out);
                data.clear();
            }
        }
        if !data.is_empty() {
            answered |= answer(&data.join("\n"), id.as_ref(), session, out);
        }
    } else {
        let mut body = String::new();
        if response.into_reader().read_to_string(&mut body).is_ok() && !body.trim().is_empty() {
            answered = answer(&body, id.as_ref(), session, out);
        }
    }
    if !answered {
        fail(format!(
            "the Kubiq MCP proxy gave no answer to the request (HTTP {status})"
        ));
    }
}

/// Write one JSON-RPC message as one line, and keep the protocol version an `initialize` answer
/// names. Answers whether the message is the answer to the request `id`.
fn answer(text: &str, id: Option<&Value>, session: &Mutex<Session>, out: &Out) -> bool {
    let Ok(message) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    if let Some(version) = message
        .get("result")
        .and_then(|result| result.get("protocolVersion"))
        .and_then(Value::as_str)
        && let Ok(mut held) = session.lock()
    {
        held.version = Some(version.to_string());
    }
    write_line(out, &message.to_string());
    id.is_some_and(|id| message.get("id") == Some(id) && message.get("method").is_none())
}

fn write_line(out: &Out, line: &str) {
    if let Ok(mut out) = out.lock() {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

/// The relay's HTTP client: loopback only, so no proxy and no redirect.
pub(super) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .tls_config(crate::connectors::tls::client_config())
            .redirects(0)
            .timeout_connect(Duration::from_secs(5))
            .build()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the relay wrote, shared with the test.
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Lines {
        fn messages(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    /// Every `(method, session)` a mock route got, in order.
    type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

    /// A mock proxy route: `answer` gives the status, the body and the session of each message.
    /// Answers its URL and what it got.
    fn route(
        answer: impl Fn(&Value) -> (u16, String, Option<&'static str>) + Send + Sync + 'static,
    ) -> (String, Seen) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/proxy/k/s",
            server.server_addr().to_ip().unwrap().port()
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let held = Arc::clone(&seen);
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let session = request
                    .headers()
                    .iter()
                    .find(|header| header.field.equiv("Mcp-Session-Id"))
                    .map(|header| header.value.to_string());
                let method = message["method"].as_str().unwrap_or("").to_string();
                held.lock().unwrap().push((method, session));
                let (status, text, session) = answer(&message);
                let mut response = tiny_http::Response::from_string(text).with_status_code(status);
                if let Some(session) = session {
                    response.add_header(
                        tiny_http::Header::from_bytes("Mcp-Session-Id", session).unwrap(),
                    );
                }
                let _ = request.respond(response);
            }
        });
        (url, seen)
    }

    #[test]
    fn a_request_answered_with_an_empty_error_status_gets_a_json_rpc_error() {
        let (url, _) = route(|message| match message["method"].as_str() {
            Some("tools/call") => (500, String::new(), None),
            _ => (202, String::new(), None),
        });
        let out = Lines::default();
        let input = concat!(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call"}"#,
            "\n",
        );
        serve(&url, "t", input.as_bytes(), Box::new(out.clone()));
        let messages = out.messages();
        // The notification gets nothing back; the request gets an error with its id.
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(messages[0]["id"], 7);
        assert_eq!(messages[0]["error"]["code"], -32603);
    }

    #[test]
    fn the_handshake_is_posted_in_order_and_later_messages_carry_the_session() {
        let (url, seen) = route(|message| match message["method"].as_str() {
            Some("initialize") => {
                // Slow, so a relay that does not wait would post the next message first.
                std::thread::sleep(Duration::from_millis(200));
                let answer = json!({"jsonrpc": "2.0", "id": message["id"],
                                    "result": {"protocolVersion": "2025-06-18"}});
                (200, answer.to_string(), Some("s1"))
            }
            Some("tools/list") => {
                let answer = json!({"jsonrpc": "2.0", "id": message["id"], "result": {}});
                (200, answer.to_string(), None)
            }
            _ => (202, String::new(), None),
        });
        let out = Lines::default();
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
        );
        serve(&url, "t", input.as_bytes(), Box::new(out.clone()));
        let seen = seen.lock().unwrap().clone();
        let s1 = Some("s1".to_string());
        assert_eq!(
            seen[..3],
            [
                ("initialize".to_string(), None),
                ("notifications/initialized".to_string(), s1.clone()),
                ("tools/list".to_string(), s1.clone()),
            ]
        );
        // The session ends with a `DELETE`, which the mock records with no method.
        assert_eq!(seen.get(3), Some(&(String::new(), s1)));
        let ids: Vec<Value> = out.messages().iter().map(|m| m["id"].clone()).collect();
        assert_eq!(ids, [json!(1), json!(2)]);
    }
}
