//! The stdio relay: the proxy route for an ACP agent that cannot speak MCP over HTTP (`D248`).
//!
//! An ACP agent that does not advertise `mcpCapabilities.http` takes only stdio servers. For it the
//! run is composed with [`relay_server`]: the Kubiq executable itself, run as
//! `kubiq mcp-relay <url>`. [`run`] reads newline-delimited JSON-RPC on standard input, posts each
//! message to the proxy route, and writes each answer on standard output as one line: a JSON body
//! as it is, an event stream one event at a time.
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

/// Run the relay until standard input ends. Answers the exit code.
///
/// Each message is posted on a thread of its own, so a long tool call does not hold back a
/// `notifications/cancelled` behind it. One lock on standard output keeps every line whole.
pub fn run(url: &str) -> i32 {
    let Ok(token) = std::env::var(TOKEN_VAR) else {
        eprintln!("kubiq: {TOKEN_VAR} is not set");
        return 2;
    };
    let token = Arc::new(token);
    let url = Arc::new(url.to_string());
    let session = Arc::new(Mutex::new(Session::default()));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let mut workers = Vec::new();

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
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
    0
}

fn post(
    url: &str,
    token: &str,
    line: &str,
    session: &Mutex<Session>,
    out: &Mutex<std::io::Stdout>,
) {
    let id = serde_json::from_str::<Value>(line)
        .ok()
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
    let response = match call.send_string(line) {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => {
            if let Some(id) = id {
                let message = format!("the Kubiq MCP proxy did not answer: {error}");
                write_line(out, &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": message}}).to_string());
            }
            return;
        }
    };
    if let Some(session_id) = response.header("Mcp-Session-Id")
        && let Ok(mut held) = session.lock()
    {
        held.id = Some(session_id.to_string());
    }
    let events = response
        .header("Content-Type")
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"));
    if events {
        let mut data = Vec::new();
        for line in BufReader::new(response.into_reader()).lines() {
            let Ok(line) = line else { break };
            if let Some(value) = line.strip_prefix("data:") {
                data.push(value.strip_prefix(' ').unwrap_or(value).to_string());
            } else if line.is_empty() && !data.is_empty() {
                answer(&data.join("\n"), session, out);
                data.clear();
            }
        }
        if !data.is_empty() {
            answer(&data.join("\n"), session, out);
        }
        return;
    }
    let mut body = String::new();
    if response.into_reader().read_to_string(&mut body).is_ok() && !body.trim().is_empty() {
        answer(&body, session, out);
    }
}

/// Write one JSON-RPC message as one line, and keep the protocol version an `initialize` answer
/// names.
fn answer(text: &str, session: &Mutex<Session>, out: &Mutex<std::io::Stdout>) {
    let Ok(message) = serde_json::from_str::<Value>(text) else {
        return;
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
}

fn write_line(out: &Mutex<std::io::Stdout>, line: &str) {
    if let Ok(out) = out.lock() {
        let mut out = out.lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

/// The relay's HTTP client: loopback only, so no proxy and no redirect.
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(5))
            .build()
    })
}
