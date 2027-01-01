//! A kernel of a Jupyter Server: REST to start, interrupt and delete it, one WebSocket for its
//! channels. Blocking, as the rest of this host.
//!
//! **The address.** HTTPS, or HTTP when the host is this computer; a name that resolves elsewhere
//! is refused at the connection. An address with credentials, a query or a fragment is refused, so
//! that a token never gets into a URL. No redirect is followed.
//!
//! **The token** is in the `Authorization` header only. No error, log line or file holds it, and
//! an address that is refused is never repeated in the error.
//!
//! **A server with no token** checks each change for a request that another site made a browser
//! send: a cookie and a header must hold the same value. Kubiq is no browser and sends a random
//! value in both ([`Api::call`]). A server with a token does not make this check.
//!
//! **The connection.** One thread owns the WebSocket ([`pump`]): it waits for data for [`POLL`] at
//! most, then sends what waits. A wait that ends in the middle of a frame loses nothing, because
//! the WebSocket and TLS keep what they have read. A connection that ends, or that stays silent for
//! [`SILENCE`], ends the kernel for the notebook with the reason. There is no reconnection.
//!
//! **Only a kernel that this session made is deleted** ([`Link`]). The server gets the name of the
//! kernelspec and the code of the cells. It gets no path of this computer and no environment.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_notebook::json::Json;
use kubiq_notebook::server::{from_binary, from_text, to_text};
use kubiq_notebook::wire::JupyterMessage;
use kubiq_proto::messages::Secret;
use kubiq_proto::notebook::ServerKernel;
use serde_json::{Value, json};
use tungstenite::Message as Frame;
use tungstenite::handshake::{client::generate_key, derive_accept_key};
use tungstenite::protocol::{Role, WebSocketConfig};
use url::{Host, Url};

use super::kernel::{Channel, Kernel, KernelEvent, Tagged};
use crate::connectors::tls;

/// The longest one REST request may take. A start answers after the kernel's process exists.
const REQUEST: Duration = Duration::from_secs(30);
/// The longest a TCP connection may take.
const CONNECT: Duration = Duration::from_secs(10);
/// The longest the WebSocket handshake may take.
const HANDSHAKE: Duration = Duration::from_secs(20);
/// How long a new kernel may take to answer.
const READY: Duration = Duration::from_secs(60);
/// How long one read waits while the kernel is in use, and after [`QUIET`] without a message.
const POLL: Duration = Duration::from_millis(15);
const POLL_QUIET: Duration = Duration::from_millis(100);
const QUIET: Duration = Duration::from_secs(20);
/// How long one write may block before reads go on.
const WRITE: Duration = Duration::from_millis(250);
/// A ping after this long without a frame, and the end after [`SILENCE`].
const PING: Duration = Duration::from_secs(30);
const SILENCE: Duration = Duration::from_secs(90);
/// The largest message: a cell's images travel in one.
const MAX_MESSAGE: usize = 128 << 20;
/// The largest head of the answer to the WebSocket's upgrade.
const MAX_HEAD: usize = 16 << 10;
/// The largest REST answer.
const MAX_ANSWER: u64 = 8 << 20;

/// The address as every other function takes it: checked, with one `/` at its end.
pub fn normalise(address: &str) -> Result<String, String> {
    parse(address).map(String::from)
}

fn parse(address: &str) -> Result<Url, String> {
    let refuse = |why: &str| Err(format!("Server address not valid: {why}"));
    let Ok(mut url) = Url::parse(address.trim()) else {
        return refuse("a full address starts with https://");
    };
    if !url.username().is_empty() || url.password().is_some() {
        return refuse("remove the user name and the password");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return refuse("remove what follows `?` or `#`. The token has a field of its own");
    }
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => return refuse("it has no host"),
    };
    match url.scheme() {
        "https" => {}
        "http" if local => {}
        _ => return refuse("use https://, or http:// for a server on this computer"),
    }
    let path = format!("{}/", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url)
}

/// The addresses of `target` (`host:port`), this computer's only when `local`.
fn resolve(target: impl ToSocketAddrs, local: bool) -> io::Result<Vec<SocketAddr>> {
    let found: Vec<SocketAddr> = target
        .to_socket_addrs()?
        .filter(|a| !local || a.ip().is_loopback())
        .collect();
    match found.is_empty() {
        true => Err(io::ErrorKind::AddrNotAvailable.into()),
        false => Ok(found),
    }
}

/// One server and the token for it.
pub struct Api {
    base: Url,
    token: Option<Secret>,
    agent: ureq::Agent,
}

impl Api {
    pub fn new(address: &str, token: Option<Secret>) -> Result<Api, String> {
        let base = parse(address)?;
        let token = token.filter(|t| !t.expose().is_empty());
        if let Some(token) = &token
            && !token.expose().bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("Token not valid: it holds a space or a special character".into());
        }
        let local = base.scheme() == "http";
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT)
            .timeout(REQUEST)
            .redirects(0)
            .resolver(move |target: &str| resolve(target, local))
            .tls_config(tls::client_config())
            .build();
        Ok(Api { base, token, agent })
    }

    /// The server's host, for a label.
    pub fn host(&self) -> String {
        let host = self.base.host_str().unwrap_or_default();
        match self.base.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }
    }

    pub fn url(&self) -> &str {
        self.base.as_str()
    }

    /// The address of `path` (no leading `/`).
    fn at(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn header(&self) -> Option<String> {
        self.token.as_ref().map(|t| format!("token {}", t.expose()))
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut request = self.agent.request(method, &self.at(path));
        if let Some(header) = self.header() {
            request = request.set("Authorization", &header);
        } else {
            let value = hex(&super::kernel::random_bytes(16));
            request = request
                .set("Cookie", &format!("_xsrf={value}"))
                .set("X-XSRFToken", &value);
        }
        let answer = match body {
            Some(body) => request.send_json(body),
            None => request.call(),
        };
        let response = match answer {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(error)) => return Err(plain(error.kind())),
        };
        if !(200..300).contains(&response.status()) {
            return Err(status(response.status(), self.token.is_some()));
        }
        let mut text = String::new();
        response
            .into_reader()
            .take(MAX_ANSWER)
            .read_to_string(&mut text)
            .map_err(|_| "the answer was not read".to_string())?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| "the answer is not JSON".to_string())
    }

    /// The server's kernelspecs, its default first.
    pub fn kernels(&self) -> Result<Vec<ServerKernel>, String> {
        let failed = |why: String| format!("Kernels not listed: {}: {why}", self.host());
        let answer = self.call("GET", "api/kernelspecs", None).map_err(failed)?;
        let specs = answer["kernelspecs"]
            .as_object()
            .ok_or_else(|| failed("the answer names no kernels".into()))?;
        let default = answer["default"].as_str().unwrap_or_default();
        let mut kernels: Vec<ServerKernel> = specs
            .iter()
            .map(|(name, spec)| {
                let text = |key: &str| spec["spec"][key].as_str().unwrap_or_default();
                ServerKernel {
                    name: name.clone(),
                    display_name: match text("display_name") {
                        "" => name.clone(),
                        shown => shown.to_string(),
                    },
                    language: text("language").to_lowercase(),
                }
            })
            .collect();
        kernels.sort_by_key(|k| (k.name != default, k.display_name.clone()));
        Ok(kernels)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What an answer that is no success means. `token`: the request had one.
fn status(code: u16, token: bool) -> String {
    match code {
        300..=399 => format!("the server redirects to another address ({code})"),
        401 | 403 if token => format!("the server refused the token ({code})"),
        401 | 403 => format!("the server requires a token ({code}). Enter the token of the server"),
        _ => format!("the server answered {code}"),
    }
}

/// What a failed request means. The error's own text is not used: it holds the address.
fn plain(kind: ureq::ErrorKind) -> String {
    match kind {
        ureq::ErrorKind::Dns => "the host was not found",
        ureq::ErrorKind::ConnectionFailed => "no connection",
        ureq::ErrorKind::Io => "the connection failed or took too long",
        _ => "the request failed",
    }
    .into()
}

// ── the connection ──────────────────────────────────────────────────────────────────────────────

/// A TCP stream whose timeouts read as "not yet" on every system: Windows says `TimedOut`, and the
/// WebSocket and TLS try again after `WouldBlock` only.
struct Polled(TcpStream);

fn not_yet<T>(result: io::Result<T>) -> io::Result<T> {
    result.map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => io::ErrorKind::WouldBlock.into(),
        _ => e,
    })
}

impl Read for Polled {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        not_yet(self.0.read(buf))
    }
}

impl Write for Polled {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        not_yet(self.0.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

trait Duplex: Read + Write + Send {}
impl<T: Read + Write + Send> Duplex for T {}

struct Socket {
    ws: tungstenite::WebSocket<Box<dyn Duplex>>,
    /// The same TCP stream, to change how long a read waits.
    tcp: TcpStream,
}

fn waits(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(e) if e.kind() == io::ErrorKind::WouldBlock)
}

fn lost(error: &tungstenite::Error) -> String {
    match error {
        tungstenite::Error::Capacity(_) => "a message was too large".into(),
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            "the server closed the connection".into()
        }
        tungstenite::Error::Io(_) => "the connection was lost".into(),
        _ => "the connection failed".into(),
    }
}

/// Run `step` until it is done, for as long as it says "not yet" before `until`.
fn ready<T>(until: Instant, mut step: impl FnMut() -> io::Result<T>) -> Result<T, String> {
    loop {
        match step() {
            Ok(done) => return Ok(done),
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => {
                return Err(match e.kind() {
                    io::ErrorKind::InvalidData => "the secure connection failed".into(),
                    _ => "the connection was lost".into(),
                });
            }
            Err(_) if Instant::now() >= until => {
                return Err("the server did not answer in time".into());
            }
            Err(_) => {}
        }
    }
}

/// The WebSocket's HTTP upgrade. Kubiq writes the request itself: `tungstenite` logs a request it
/// writes, with every header, at the trace level, and the token is in a header.
fn upgrade(stream: &mut dyn Duplex, url: &Url, token: Option<String>) -> Result<(), String> {
    let until = Instant::now() + HANDSHAKE;
    let key = generate_key();
    let has_token = token.is_some();
    let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
    let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let token = token.map_or(String::new(), |t| format!("Authorization: {t}\r\n"));
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n{token}\r\n"
    );
    let mut rest = request.as_bytes();
    while !rest.is_empty() {
        let n = ready(until, || stream.write(rest))?;
        rest = &rest[n..];
    }
    ready(until, || stream.flush())?;
    // One byte at a time: what follows the head belongs to the WebSocket.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8];
        if ready(until, || stream.read(&mut byte))? == 0 || head.len() > MAX_HEAD {
            return Err("the server closed the connection".into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let code = lines.next().and_then(|line| line.split(' ').nth(1));
    match code.and_then(|code| code.parse::<u16>().ok()) {
        Some(101) => {}
        Some(code) => return Err(status(code, has_token)),
        None => return Err("the answer is not HTTP".into()),
    }
    let accepted = lines.filter_map(|line| line.split_once(':')).any(|(k, v)| {
        k.eq_ignore_ascii_case("sec-websocket-accept")
            && v.trim() == derive_accept_key(key.as_bytes())
    });
    match accepted {
        true => Ok(()),
        false => Err("the server opened no WebSocket".into()),
    }
}

/// Open the channels of kernel `id`.
fn open(api: &Api, id: &str, session: &str) -> Result<Socket, String> {
    let io = |_: io::Error| "no connection".to_string();
    let local = api.base.scheme() == "http";
    let url = api
        .base
        .join(&format!("api/kernels/{id}/channels?session_id={session}"))
        .map_err(|_| "the address is not valid".to_string())?;
    let port = url.port_or_known_default().unwrap_or(443);
    let host = api.base.host_str().unwrap_or_default();
    let name = host.trim_matches(['[', ']']).to_string();

    let mut tcp = Err("the host was not found".to_string());
    for address in resolve((name.as_str(), port), local).unwrap_or_default() {
        tcp = TcpStream::connect_timeout(&address, CONNECT).map_err(io);
        if tcp.is_ok() {
            break;
        }
    }
    let tcp = tcp?;
    tcp.set_read_timeout(Some(POLL)).map_err(io)?;
    tcp.set_write_timeout(Some(WRITE)).map_err(io)?;
    tcp.set_nodelay(true).map_err(io)?;
    let polled = Polled(tcp.try_clone().map_err(io)?);
    let mut stream: Box<dyn Duplex> = if local {
        Box::new(polled)
    } else {
        let name = rustls::pki_types::ServerName::try_from(name)
            .map_err(|_| "the host is not a valid server name".to_string())?;
        let client = rustls::ClientConnection::new(tls::client_config(), name)
            .map_err(|_| "the secure connection failed".to_string())?;
        Box::new(rustls::StreamOwned::new(client, polled))
    };

    upgrade(stream.as_mut(), &url, api.header())?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let ws = tungstenite::WebSocket::from_raw_socket(stream, Role::Client, Some(config));
    Ok(Socket { ws, tcp })
}

/// What one turn of the connection gave.
enum Got {
    Message(Channel, JupyterMessage),
    /// A frame that holds no message for the notebook (a pong, a channel it does not know).
    Other,
    Nothing,
}

impl Socket {
    fn send(&mut self, text: String) -> Result<(), String> {
        match self.ws.write(Frame::text(text)) {
            // Kept in the buffer; the next flush sends the rest.
            Err(e) if waits(&e) => Ok(()),
            other => other.map_err(|e| lost(&e)),
        }
    }

    /// Send what is buffered; `false` while the server takes nothing.
    fn flush(&mut self) -> Result<bool, String> {
        match self.ws.flush() {
            Ok(()) => Ok(true),
            Err(e) if waits(&e) => Ok(false),
            Err(e) => Err(lost(&e)),
        }
    }

    fn read(&mut self) -> Result<Got, String> {
        let decoded = match self.ws.read() {
            Ok(Frame::Text(text)) => from_text(text.as_str()),
            Ok(Frame::Binary(bytes)) => from_binary(&bytes),
            Ok(Frame::Close(_)) => return Err("the server closed the connection".into()),
            Ok(_) => return Ok(Got::Other),
            Err(e) if waits(&e) => return Ok(Got::Nothing),
            Err(e) => return Err(lost(&e)),
        };
        let (channel, msg) = match decoded {
            Ok(decoded) => decoded,
            Err(error) => {
                tracing::warn!("a message of a Jupyter Server was dropped: {error}");
                return Ok(Got::Other);
            }
        };
        let channel = match channel.as_str() {
            "shell" => Channel::Shell,
            "iopub" => Channel::Iopub,
            "stdin" => Channel::Stdin,
            "control" => Channel::Control,
            _ => return Ok(Got::Other),
        };
        Ok(Got::Message(channel, msg))
    }
}

/// The server restarts a kernel that died by itself. The memory is gone, so for the notebook the
/// kernel ended.
fn died(channel: Channel, msg: &JupyterMessage) -> bool {
    let state = msg.content.get("execution_state").and_then(Json::as_str);
    channel == Channel::Iopub
        && msg.msg_type() == "status"
        && matches!(state, Some("restarting" | "autorestarting" | "dead"))
}

/// Own the connection until it ends (the reason), or until the link closes (`None`).
fn pump(
    socket: &mut Socket,
    out: &flume::Receiver<String>,
    tag: u64,
    events: &flume::Sender<Tagged>,
) -> Option<String> {
    let (mut heard, mut used, mut pinged) = (Instant::now(), Instant::now(), Instant::now());
    let mut blocked: Option<Instant> = None;
    let mut quiet = false;
    loop {
        loop {
            match out.try_recv() {
                Ok(text) => {
                    used = Instant::now();
                    if let Err(why) = socket.send(text) {
                        return Some(why);
                    }
                }
                Err(flume::TryRecvError::Empty) => break,
                Err(flume::TryRecvError::Disconnected) => {
                    let _ = socket.ws.close(None);
                    let _ = socket.flush();
                    return None;
                }
            }
        }
        match socket.flush() {
            Ok(true) => blocked = None,
            Ok(false) => {
                if blocked.get_or_insert_with(Instant::now).elapsed() > SILENCE {
                    return Some("the server takes no data".into());
                }
            }
            Err(why) => return Some(why),
        }
        match socket.read() {
            Ok(Got::Message(channel, msg)) => {
                heard = Instant::now();
                used = heard;
                if died(channel, &msg) {
                    return Some("the kernel died on the server".into());
                }
                let event = KernelEvent::Message(channel, msg);
                if events.send((tag, event)).is_err() {
                    return None;
                }
            }
            Ok(Got::Other) => heard = Instant::now(),
            Ok(Got::Nothing) => {
                if heard.elapsed() > SILENCE {
                    return Some("the server does not answer".into());
                }
                if heard.elapsed() > PING && pinged.elapsed() > PING {
                    pinged = Instant::now();
                    match socket.ws.write(Frame::Ping(Default::default())) {
                        Err(e) if !waits(&e) => return Some(lost(&e)),
                        _ => {}
                    }
                }
            }
            Err(why) => return Some(why),
        }
        if quiet != (used.elapsed() > QUIET) {
            quiet = !quiet;
            let wait = if quiet { POLL_QUIET } else { POLL };
            let _ = socket.tcp.set_read_timeout(Some(wait));
        }
    }
}

// ── the kernel ──────────────────────────────────────────────────────────────────────────────────

/// A kernel this session made on the server. Dropping it deletes the kernel, which blocks, so the
/// worker drops one on a thread of its own.
struct Lease {
    api: Arc<Api>,
    id: String,
}

impl Lease {
    fn path(&self) -> String {
        format!("api/kernels/{}", self.id)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Err(why) = self.api.call("DELETE", &self.path(), None) {
            let host = self.api.host();
            tracing::warn!("a kernel was not deleted on the Jupyter Server {host}: {why}");
        }
    }
}

/// The notebook's end of a server's kernel.
pub struct Link {
    /// First, so that the connection closes before the kernel is deleted.
    out: flume::Sender<String>,
    lease: Arc<Lease>,
    tag: u64,
    events: flume::Sender<Tagged>,
}

impl Link {
    pub fn send(&self, channel: Channel, msg: &JupyterMessage) -> Result<(), String> {
        let channel = match channel {
            Channel::Control => "control",
            Channel::Stdin => "stdin",
            _ => "shell",
        };
        self.out
            .send(to_text(msg, channel))
            .map_err(|_| "the connection to the Jupyter Server ended".to_string())
    }

    /// Interrupt over REST, on a thread: the worker never waits for a server.
    pub fn interrupt(&self) {
        let (lease, events, tag) = (self.lease.clone(), self.events.clone(), self.tag);
        std::thread::spawn(move || {
            let path = format!("{}/interrupt", lease.path());
            if let Err(why) = lease.api.call("POST", &path, None) {
                let error = format!("Kernel not interrupted: {why}");
                let _ = events.send((tag, KernelEvent::Failed(error)));
            }
        });
    }
}

/// An id that is safe in a path.
fn safe(id: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    !id.is_empty() && id.len() <= 128 && id.bytes().all(plain)
}

/// Start kernel `name` on the server and wait until it answers. Blocks for up to [`READY`].
pub fn start(
    api: Arc<Api>,
    name: &str,
    tag: u64,
    events: flume::Sender<Tagged>,
) -> Result<Kernel, String> {
    let host = api.host();
    let failed = |why: String| format!("Kernel not started: {host}: {why}");
    let made = api
        .call("POST", "api/kernels", Some(json!({ "name": name })))
        .map_err(failed)?;
    let id = made["id"].as_str().filter(|id| safe(id));
    let id = id.ok_or_else(|| failed("the answer names no kernel".into()))?;
    let lease = Arc::new(Lease {
        api: api.clone(),
        id: id.to_string(),
    });
    let session = hex(&super::kernel::random_bytes(16));
    let mut socket = open(&api, id, &session).map_err(failed)?;
    let (out, waiting) = flume::unbounded();
    let mut kernel = Kernel::on_server(
        session,
        Link {
            lease,
            out,
            tag,
            events: events.clone(),
        },
    );

    let ask = kernel.message("kernel_info_request", Json::Obj(Vec::new()));
    socket.send(to_text(&ask, "shell")).map_err(failed)?;
    let until = Instant::now() + READY;
    loop {
        if Instant::now() >= until {
            return Err(failed("the kernel did not answer in time".into()));
        }
        socket.flush().map_err(failed)?;
        match socket.read().map_err(failed)? {
            Got::Message(channel, msg) if died(channel, &msg) => {
                return Err(failed("the kernel died on the server".into()));
            }
            Got::Message(_, msg)
                if msg.parent_id() == ask.msg_id() && msg.msg_type() == "kernel_info_reply" =>
            {
                kernel.language = super::kernel::language(&msg);
                break;
            }
            _ => {}
        }
    }

    std::thread::Builder::new()
        .name("kubiq-kernel-server".into())
        .spawn(move || {
            if let Some(why) = pump(&mut socket, &waiting, tag, &events) {
                let tail = format!("Jupyter Server {host}: {why}");
                let _ = events.send((tag, KernelEvent::Exited { code: None, tail }));
            }
        })
        .map_err(|e| format!("Kernel not started: {e}"))?;
    Ok(kernel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn an_address_is_https_or_this_computer_and_holds_no_secret() {
        for bad in [
            "http://example.org",
            "http://10.0.0.1:8888",
            "http://localhost.example.org",
            "https://host/?token=S3CRET",
            "https://host/#S3CRET",
            "https://user:S3CRET@host",
            "https://S3CRET@host",
            "file:///S3CRET",
            "S3CRET",
        ] {
            let error = normalise(bad).unwrap_err();
            assert!(!error.contains("S3CRET"), "{error}");
        }
        for (given, want) in [
            (" https://Example.org/base ", "https://example.org/base/"),
            ("http://127.0.0.1:8888", "http://127.0.0.1:8888/"),
            ("http://localhost:8888//", "http://localhost:8888/"),
            ("http://[::1]:1/a/", "http://[::1]:1/a/"),
        ] {
            assert_eq!(normalise(given).unwrap(), want);
        }
        assert!(resolve("192.0.2.1:80", true).is_err());
    }

    #[test]
    fn a_token_is_one_word() {
        let api = |t: &str| Api::new("https://h", Some(Secret::new(t)));
        assert!(api("a\r\nX: b").is_err() && api("a b").is_err());
        assert_eq!(api("abc").unwrap().header().unwrap(), "token abc");
        assert!(api("").unwrap().header().is_none());
    }

    /// Answer each request with the next of `answers`; gives back the request heads.
    fn serve(answers: Vec<String>) -> (String, flume::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, heads) = flume::unbounded();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = String::new();
                let mut lines = BufReader::new(stream.try_clone().unwrap());
                while !head.ends_with("\r\n\r\n") && lines.read_line(&mut head).unwrap() > 0 {}
                tx.send(head).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        (url, heads)
    }

    fn answer(status: &str, more: &str, body: &str) -> String {
        let len = body.len();
        format!(
            "HTTP/1.1 {status}\r\n{more}Content-Length: {len}\r\nConnection: close\r\n\r\n{body}"
        )
    }

    #[test]
    fn the_kernels_are_listed_with_the_token_in_the_header_only() {
        let specs = r#"{"default":"python3","kernelspecs":{"ir":{"spec":{"display_name":"A R","language":"R"}},"python3":{"spec":{"display_name":"Python 3","language":"python"}}}}"#;
        let (url, heads) = serve(vec![answer("200 OK", "", specs)]);
        let api = Api::new(&url, Some(Secret::new("S3CRET"))).unwrap();
        let kernels = api.kernels().unwrap();
        assert_eq!(kernels[0].name, "python3");
        assert_eq!(kernels[1].language, "r");
        let head = heads.recv().unwrap();
        assert!(head.starts_with("GET /api/kernelspecs HTTP/1.1"), "{head}");
        assert!(head.contains("Authorization: token S3CRET\r\n"), "{head}");
        assert!(!head.to_lowercase().contains("xsrf"), "{head}");
    }

    #[test]
    fn without_a_token_a_request_passes_the_browser_check_and_a_refusal_names_the_action() {
        let (url, heads) = serve(vec![answer("403 Forbidden", "", "")]);
        let api = Api::new(&url, None).unwrap();
        let error = api.call("POST", "api/kernels", None).unwrap_err();
        assert!(error.contains("Enter the token of the server"), "{error}");
        let head = heads.recv().unwrap();
        let after = |name: &str| {
            let (_, rest) = head.split_once(name).unwrap_or_else(|| panic!("{head}"));
            rest.lines().next().unwrap().to_string()
        };
        assert_eq!(after("Cookie: _xsrf="), after("X-XSRFToken: "));
        assert_eq!(after("X-XSRFToken: ").len(), 32);
        assert!(!head.contains("Authorization"), "{head}");
    }

    #[test]
    fn a_redirect_is_not_followed_and_an_error_holds_no_token() {
        let (other, asked) = serve(vec![answer("200 OK", "", "{}")]);
        let to = format!("Location: {other}/login\r\n");
        let (url, _heads) = serve(vec![
            answer("302 Found", &to, ""),
            answer("403 Forbidden", "", "S3CRET"),
        ]);
        let api = Api::new(&url, Some(Secret::new("S3CRET"))).unwrap();
        let error = api.kernels().unwrap_err();
        assert!(error.contains("redirects"), "{error}");
        let error = api.kernels().unwrap_err();
        assert!(error.contains("refused the token (403)"), "{error}");
        assert!(!error.contains("S3CRET"));
        assert!(asked.try_recv().is_err(), "the other address got nothing");
    }

    #[test]
    fn a_wait_in_the_middle_of_a_frame_loses_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let msg = JupyterMessage::new("status", Json::Obj(Vec::new()), "m", "s", "d");
        let text = to_text(&msg, "iopub");
        let sent = text.clone();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            // The head of a text frame, then the text in three parts with waits between them.
            let mut bytes = vec![0x81u8, 126];
            bytes.extend((sent.len() as u16).to_be_bytes());
            bytes.extend(sent.as_bytes());
            let stream = ws.get_mut();
            for part in [&bytes[..3], &bytes[3..40], &bytes[40..]] {
                stream.write_all(part).unwrap();
                std::thread::sleep(POLL * 4);
            }
            // What this client sends arrives whole too.
            let echo = ws.read().unwrap();
            ws.send(echo).unwrap();
            let _ = ws.read();
        });
        let api = Api::new(&url, None).unwrap();
        let mut socket = open(&api, "k", "s").unwrap();
        let (out, waiting) = flume::unbounded();
        let (events, got) = flume::unbounded();
        out.send(text).unwrap();
        let pump = std::thread::spawn(move || pump(&mut socket, &waiting, 1, &events));
        for _ in 0..2 {
            let (_, event) = got.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(matches!(event, KernelEvent::Message(Channel::Iopub, m) if m == msg));
        }
        drop(out);
        assert_eq!(pump.join().unwrap(), None);
    }
}
