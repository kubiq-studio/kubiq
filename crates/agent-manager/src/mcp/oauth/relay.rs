//! The bridge engine hosted by the parent process, and the thin relay a harness starts
//! (`am mcp relay`, `D247`).
//!
//! A confined run cannot run the [`bridge`](super::bridge) itself: the sandbox clears the
//! environment, and a grant store inside it would put the refresh token in the agent's reach. So
//! the process that launches the harness keeps the grant store and hosts one [`RelayHost`] for
//! the run: a loopback TCP listener that runs [`bridge::run`](super::bridge::run) for each
//! connection. Inside the run, the harness starts [`relay`] as its stdio MCP server. The relay
//! connects to the listener, sends one handshake line with the run's token and the server id,
//! and then copies bytes both ways. It holds no grant, reads no store and makes no HTTP request.
//!
//! The token is random for each host and lives only as long as the host. It reaches the relay
//! through [`RELAY_TOKEN_ENV`], never on a command line.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde_json::{Value, json};
use tracing::{debug, warn};

use super::GrantStore;
use super::bridge;
use crate::Result;
use crate::config::McpServer;
use crate::mcp::security::{constant_time_eq, new_token};

/// The environment variable that gives [`relay`] the token of its [`RelayHost`].
pub const RELAY_TOKEN_ENV: &str = "AM_MCP_RELAY_TOKEN";

/// The time limit for the handshake line of a new connection.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// A loopback listener that runs the bridge for each relay that connects with its token.
///
/// It serves until the process ends. The servers it bridges and the grant store stay in this
/// process.
pub struct RelayHost {
    port: u16,
    token: String,
}

impl std::fmt::Debug for RelayHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayHost")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl RelayHost {
    /// Listen on `127.0.0.1` on a random port, for the remote MCP servers `servers` with the
    /// grants of `store`.
    pub fn start(servers: Vec<McpServer>, store: Arc<dyn GrantStore>) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .context("listening on 127.0.0.1 for the MCP relay")?;
        let port = listener.local_addr()?.port();
        let token = new_token();
        let servers: Arc<HashMap<String, McpServer>> =
            Arc::new(servers.into_iter().map(|s| (s.id.clone(), s)).collect());
        let expected = token.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let servers = Arc::clone(&servers);
                let store = Arc::clone(&store);
                let expected = expected.clone();
                std::thread::spawn(move || {
                    if let Err(e) = serve(stream, &servers, store, &expected) {
                        warn!(reason = %format!("{e:#}"), "an MCP relay connection ended");
                    }
                });
            }
        });
        Ok(Self { port, token })
    }

    /// The loopback port the relays connect to.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The token a relay must present. Give it to the relay in [`RELAY_TOKEN_ENV`].
    pub fn token(&self) -> &str {
        &self.token
    }
}

/// Serve one relay connection: check its handshake, then bridge it.
fn serve(
    stream: TcpStream,
    servers: &HashMap<String, McpServer>,
    store: Arc<dyn GrantStore>,
    expected: &str,
) -> Result<()> {
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .context("reading the relay handshake")?;
    let hello: Value = serde_json::from_str(&line).context("the relay handshake is not JSON")?;
    let token = hello.get("token").and_then(Value::as_str).unwrap_or("");
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        let _ = stream.shutdown(Shutdown::Both);
        bail!("a relay presented a wrong token");
    }
    let id = hello.get("server").and_then(Value::as_str).unwrap_or("");
    let Some(server) = servers.get(id) else {
        let _ = stream.shutdown(Shutdown::Both);
        bail!("a relay asked for the MCP server '{id}', which this run does not bridge");
    };
    stream.set_read_timeout(None)?;
    debug!(server = %id, "an MCP relay is connected");
    let output = stream.try_clone()?;
    let result = bridge::run(server, store, reader, output);
    let _ = stream.shutdown(Shutdown::Both);
    result
}

/// Relay `input` and `output` to the [`RelayHost`] on `127.0.0.1:port`, for the MCP server
/// `server`, with `token`. Returns when the host closes the connection.
///
/// At the end of `input` the relay closes its half of the connection, so the host deletes the
/// upstream session and closes the other half.
pub fn relay<R, W>(port: u16, server: &str, token: &str, input: R, mut output: W) -> Result<()>
where
    R: Read + Send + 'static,
    W: Write,
{
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .with_context(|| format!("connecting to the MCP relay host on 127.0.0.1:{port}"))?;
    let hello = json!({"token": token, "server": server});
    writeln!(stream, "{hello}").context("sending the relay handshake")?;
    let mut upstream = stream.try_clone()?;
    std::thread::spawn(move || {
        let mut input = input;
        let _ = std::io::copy(&mut input, &mut upstream);
        let _ = upstream.shutdown(Shutdown::Write);
    });
    let mut buf = [0u8; 8192];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(anyhow!("reading from the MCP relay host: {e}")),
        };
        output.write_all(&buf[..n])?;
        output.flush()?;
    }
    Ok(())
}
