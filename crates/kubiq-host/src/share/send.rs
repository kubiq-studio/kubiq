//! A Send v3 client: the protocol of Firefox Send and of `timvisee/send`, the server
//! `send.vis.ee` runs. Upload and delete only.
//!
//! **The keys.** A share has one random 16-byte secret. It never reaches the server: it rides the
//! link's fragment, and every key comes from it through HKDF-SHA256.
//!
//! - The metadata key: no salt, info `metadata`, 16 bytes. It seals the JSON metadata with
//!   AES-128-GCM under an all-zero nonce, once per secret.
//! - The auth key: no salt, info `authentication`, 64 bytes (WebCrypto's HMAC-SHA256 key length).
//!   The server keeps it and checks a download's signature against it.
//! - The content: RFC 8188 `aes128gcm` in 64 KiB records. A random 16-byte salt, then the key
//!   (info `Content-Encoding: aes128gcm\0`, 16 bytes) and the nonce base (info
//!   `Content-Encoding: nonce\0`, 12 bytes). A record's nonce is the base with its sequence
//!   number XOR-ed into the last four bytes. A record that is not the last is padded to the full
//!   record size with `0x01` and zeros. The last ends in `0x02`.
//!
//! **The upload** is one WebSocket at `/api/ws`. The client sends the sealed metadata, the auth
//! key, the expiry and the download limit as JSON. The server answers the share's id, its URL and
//! the owner token. The ciphertext follows as binary messages, then one `0x00` byte that ends it,
//! and the server answers `{"ok":true}`. A connection that closes before the end makes the
//! server discard what it has.
//!
//! **Delete** is `POST /api/delete/<id>` with the owner token.
//!
//! **TLS** is the connector family's rustls, its `ring` provider and its root store
//! (`crate::connectors::tls`), under both the WebSocket and the HTTP client. Plain `http` is
//! accepted for a loopback server only, a test server on this machine.
//!
//! **What the server says is checked.** The share id must be letters and digits, and the link is
//! built here from the base URL and that id, never taken from the server. An answer from the
//! server is at most [`MAX_ANSWER`] bytes and must come within a deadline. A refusal's text is
//! cut short. Delete follows no redirect.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};
use tungstenite::Message as Frame;

/// The record size of the encrypted stream, the one every Send client uses.
pub const RECORD_SIZE: usize = 64 * 1024;
/// The GCM tag after every record.
const TAG_LEN: usize = 16;
/// The plaintext in a full record: the record less its tag and its delimiter byte.
const CHUNK: usize = RECORD_SIZE - TAG_LEN - 1;
/// The stream header: the salt, the record size, and a zero key-id length.
pub const HEADER_LEN: usize = 16 + 4 + 1;

/// How long a connection may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the WebSocket handshake, TLS included, may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the server may take to accept an upload's opening message.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the server may take to confirm the end of an upload. It answers only once it has
/// stored the file, so this is generous.
const STORE_TIMEOUT: Duration = Duration::from_secs(120);
/// How long one write may stall.
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a wait on the server looks at the deadline and at a cancel.
const POLL: Duration = Duration::from_millis(250);
/// The largest message or frame the server may send. Its answers are a few hundred bytes.
pub const MAX_ANSWER: usize = 64 * 1024;
/// The longest part of a server's refusal that reaches the user.
const MAX_REFUSAL: usize = 40;
/// The longest share id the server may answer.
const MAX_ID: usize = 64;

/// Where the server is: a base URL taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    /// The base URL, with no trailing slash.
    pub base: String,
    tls: bool,
    host: String,
    port: u16,
}

impl Server {
    /// Read a base URL: `https://host[:port]` with an optional path prefix, or `http://` for a
    /// loopback host. Anything else is an error that names the URL.
    pub fn parse(base: &str) -> Result<Self, String> {
        let base = base.trim().trim_end_matches('/');
        let bad = |what: &str| format!("the share server {base} {what}");
        let (tls, rest) = if let Some(rest) = base.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = base.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err(bad("is not an https URL"));
        };
        if rest.contains(['?', '#', '@']) {
            return Err(bad("must not have a query, a fragment or a user name"));
        }
        let authority = rest.split('/').next().unwrap_or_default();
        // An IPv6 literal is bracketed, and its colons are not a port.
        let (host, port) = match authority.strip_prefix('[') {
            Some(literal) => match literal.split_once(']') {
                Some((host, port)) => (host, port.strip_prefix(':')),
                None => return Err(bad("has a bad host")),
            },
            None => match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        let port = match port {
            Some(port) => port.parse::<u16>().map_err(|_| bad("has a bad port"))?,
            None if tls => 443,
            None => 80,
        };
        if host.is_empty() {
            return Err(bad("names no host"));
        }
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !tls && !loopback {
            return Err(bad(
                "must use https: plain http is for a server on this machine only",
            ));
        }
        Ok(Self {
            base: base.to_string(),
            tls,
            host: host.to_string(),
            port,
        })
    }

    /// The WebSocket the upload goes to.
    fn upload_url(&self) -> String {
        let rest = self
            .base
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or_default();
        format!("{}://{rest}/api/ws", if self.tls { "wss" } else { "ws" })
    }
}

/// HKDF-SHA256: `len` bytes from `ikm`, `salt` and `info`. An empty salt is RFC 5869's zero salt.
pub fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    struct Len(usize);
    impl hkdf::KeyType for Len {
        fn len(&self) -> usize {
            self.0
        }
    }
    let info = [info];
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    let okm = prk
        .expand(&info, Len(len))
        .expect("an HKDF length within 255 SHA-256 blocks");
    let mut out = vec![0; len];
    okm.fill(&mut out)
        .expect("an output buffer of the asked length");
    out
}

/// AES-128-GCM over `data`, with the tag appended.
fn seal(key: &[u8], nonce: [u8; 12], mut data: Vec<u8>) -> Vec<u8> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, key).expect("a 16-byte AES key"));
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data)
        .expect("a record within the GCM length limit");
    data
}

/// The inverse of [`seal`]. `None` when the tag does not match.
fn open(key: &[u8], nonce: [u8; 12], mut data: Vec<u8>) -> Option<Vec<u8>> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, key).ok()?);
    let len = key
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data)
        .ok()?
        .len();
    data.truncate(len);
    Some(data)
}

/// Random bytes from the system's generator.
fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0; N];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| "the system random generator failed".to_string())?;
    Ok(out)
}

/// The secret of one share, and the keys that come from it.
pub struct Keys {
    secret: [u8; 16],
}

impl Keys {
    /// A fresh random secret.
    pub fn generate() -> Result<Self, String> {
        Ok(Self { secret: random()? })
    }

    /// A known secret: for a test, and for reading back a share.
    pub fn from_secret(secret: [u8; 16]) -> Self {
        Self { secret }
    }

    /// The secret as the link's fragment carries it: URL-safe base64, no padding.
    pub fn secret_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.secret)
    }

    /// The auth key the server keeps, 64 bytes.
    pub fn auth_key(&self) -> Vec<u8> {
        hkdf_sha256(&self.secret, &[], b"authentication", 64)
    }

    fn meta_key(&self) -> Vec<u8> {
        hkdf_sha256(&self.secret, &[], b"metadata", 16)
    }

    /// Seal the metadata JSON.
    pub fn encrypt_metadata(&self, json: &[u8]) -> Vec<u8> {
        seal(&self.meta_key(), [0; 12], json.to_vec())
    }

    /// Open sealed metadata. `None` when it was not sealed with this secret.
    pub fn decrypt_metadata(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        open(&self.meta_key(), [0; 12], sealed.to_vec())
    }

    /// The content key and the nonce base for one salt.
    fn content(&self, salt: &[u8]) -> (Vec<u8>, [u8; 12]) {
        let key = hkdf_sha256(&self.secret, salt, b"Content-Encoding: aes128gcm\0", 16);
        let base = hkdf_sha256(&self.secret, salt, b"Content-Encoding: nonce\0", 12);
        let mut nonce = [0; 12];
        nonce.copy_from_slice(&base);
        (key, nonce)
    }
}

/// The nonce of record `seq`: the base, with `seq` XOR-ed into its last four bytes.
fn record_nonce(base: [u8; 12], seq: u32) -> [u8; 12] {
    let mut nonce = base;
    let tail = u32::from_be_bytes([base[8], base[9], base[10], base[11]]) ^ seq;
    nonce[8..].copy_from_slice(&tail.to_be_bytes());
    nonce
}

/// How many bytes `plain` bytes of plaintext encrypt to, header included.
pub fn encrypted_len(plain: u64) -> u64 {
    let meta = (TAG_LEN + 1) as u64;
    HEADER_LEN as u64 + plain + meta * plain.div_ceil(CHUNK as u64)
}

/// Read up to one record's plaintext. Short only at the end of `input`.
fn fill(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut chunk = vec![0; CHUNK];
    let mut len = 0;
    while len < CHUNK {
        match input.read(&mut chunk[len..]) {
            Ok(0) => break,
            Ok(read) => len += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    chunk.truncate(len);
    Ok(chunk)
}

/// Encrypt `input` with a fresh salt. `emit` receives the header, then each record with the
/// plaintext bytes done so far, and stops the stream by answering `false`. An empty input is the
/// header alone, as in every Send client.
pub fn encrypt_stream(
    keys: &Keys,
    mut input: impl Read,
    mut emit: impl FnMut(Vec<u8>, u64) -> Result<(), String>,
) -> Result<(), String> {
    let salt: [u8; 16] = random()?;
    encrypt_stream_with(keys, salt, &mut input, &mut emit)
}

/// [`encrypt_stream`] with a known salt.
pub fn encrypt_stream_with(
    keys: &Keys,
    salt: [u8; 16],
    input: &mut impl Read,
    emit: &mut impl FnMut(Vec<u8>, u64) -> Result<(), String>,
) -> Result<(), String> {
    let (key, base) = keys.content(&salt);
    let mut header = salt.to_vec();
    header.extend_from_slice(&(RECORD_SIZE as u32).to_be_bytes());
    header.push(0);
    emit(header, 0)?;
    let read = |input: &mut _| fill(input).map_err(|_| "the payload could not be read".to_string());
    let mut current = read(input)?;
    let mut done = 0u64;
    let mut seq = 0u32;
    while !current.is_empty() {
        let next = read(input)?;
        let last = next.is_empty();
        done += current.len() as u64;
        let mut padded = current;
        if last {
            padded.push(2);
        } else {
            padded.push(1);
            padded.resize(RECORD_SIZE - TAG_LEN, 0);
        }
        emit(seal(&key, record_nonce(base, seq), padded), done)?;
        seq = seq
            .checked_add(1)
            .ok_or_else(|| "the payload has too many records".to_string())?;
        current = next;
    }
    Ok(())
}

/// Decrypt a whole encrypted stream. The inverse of [`encrypt_stream`], for reading a share back.
pub fn decrypt(keys: &Keys, data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < HEADER_LEN {
        return Err("the stream is shorter than its header".to_string());
    }
    let salt = &data[..16];
    let rs = u32::from_be_bytes([data[16], data[17], data[18], data[19]]) as usize;
    let start = HEADER_LEN + data[20] as usize;
    if rs <= TAG_LEN + 1 || data.len() < start {
        return Err("the stream header is malformed".to_string());
    }
    let (key, base) = keys.content(salt);
    let records: Vec<&[u8]> = data[start..].chunks(rs).collect();
    let mut out = Vec::new();
    for (seq, record) in records.iter().enumerate() {
        let last = seq + 1 == records.len();
        let mut plain = open(&key, record_nonce(base, seq as u32), record.to_vec())
            .ok_or_else(|| format!("record {seq} does not decrypt"))?;
        let end = plain
            .iter()
            .rposition(|&byte| byte != 0)
            .ok_or_else(|| format!("record {seq} has no delimiter"))?;
        if plain[end] != if last { 2 } else { 1 } {
            return Err(format!("record {seq} has the wrong delimiter"));
        }
        plain.truncate(end);
        out.extend_from_slice(&plain);
    }
    Ok(out)
}

/// What the server says about an upload it accepted: what deletes it and what reaches it.
/// `Debug` hides the owner token.
#[derive(Clone)]
pub struct Remote {
    /// Letters and digits only ([`valid_id`]).
    pub id: String,
    pub owner_token: String,
    /// The download URL, with no fragment: the base URL, `/download/`, the id and `/`.
    pub url: String,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote")
            .field("id", &self.id)
            .field("owner_token", &"***")
            .field("url", &self.url)
            .finish()
    }
}

/// Why an upload did not complete.
#[derive(Debug)]
pub struct UploadError {
    pub reason: String,
    /// The progress callback stopped it.
    pub cancelled: bool,
    /// The share the server accepted before the upload broke, if it got that far. It may hold a
    /// copy, and the owner token is what deletes it.
    pub remote: Option<Remote>,
}

impl UploadError {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            cancelled: false,
            remote: None,
        }
    }
}

impl UploadError {
    fn cancelled() -> Self {
        Self {
            reason: "the share was deleted".to_string(),
            cancelled: true,
            remote: None,
        }
    }
}

/// Whether `id` is a share id this client will put in a URL: letters and digits only.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// What a failed connection means, in words for the user.
fn plain_io(error: &io::Error) -> &'static str {
    use io::ErrorKind::*;
    match error.kind() {
        ConnectionRefused => "the share server refused the connection",
        ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof => {
            "the connection to the share server was lost"
        }
        TimedOut | WouldBlock => "the share server did not answer in time",
        InvalidData => "the secure connection to the share server failed",
        _ => "the connection to the share server failed",
    }
}

/// What a failed WebSocket means, in words for the user.
fn plain_ws(error: &tungstenite::Error) -> String {
    match error {
        tungstenite::Error::Io(error) => plain_io(error).to_string(),
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            "the share server closed the connection".to_string()
        }
        tungstenite::Error::Capacity(_) => {
            "the share server sent an answer that is too large".to_string()
        }
        tungstenite::Error::Http(response) => format!(
            "the share server refused the upload connection ({})",
            response.status().as_u16()
        ),
        _ => "the connection to the share server failed".to_string(),
    }
}

/// A byte stream the WebSocket can run on: plain TCP or TLS over it.
trait Duplex: Read + Write + Send {}
impl<T: Read + Write + Send> Duplex for T {}

/// A TCP stream whose read timeout reads as "not yet". Unix reports a read timeout as
/// `WouldBlock` and Windows as `TimedOut`, and TLS and the WebSocket retry only the first, so one
/// word for both makes every wait poll the same way on every platform.
struct Polled(TcpStream);

impl Read for Polled {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                Err(io::ErrorKind::WouldBlock.into())
            }
            other => other,
        }
    }
}

impl Write for Polled {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// The rustls client configuration: the connector family's provider and roots.
fn tls_config() -> Arc<rustls::ClientConfig> {
    Arc::new(
        rustls::ClientConfig::builder_with_provider(crate::connectors::tls::provider())
            .with_safe_default_protocol_versions()
            // The provider names both TLS versions; a set it cannot serve would be a build error.
            .expect("the tls versions ring supports")
            .with_root_certificates(crate::connectors::tls::roots())
            .with_no_client_auth(),
    )
}

/// A blocking HTTP client with `timeout` for the connection and for each read. It follows no
/// redirect: a delete that the server sends elsewhere is a failure, not a request repeated to
/// another host with the owner token in it.
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .redirects(0)
        .tls_config(tls_config())
        .build()
}

type Socket = tungstenite::WebSocket<Box<dyn Duplex>>;

/// Open the byte stream to the server: TCP, then TLS for `https`. A read waits [`POLL`] at
/// most, so every wait above it can look at the deadline and at `cancelled`.
fn connect(server: &Server, cancelled: &dyn Fn() -> bool) -> Result<Box<dyn Duplex>, UploadError> {
    let addrs = (server.host.as_str(), server.port)
        .to_socket_addrs()
        .map_err(|_| {
            UploadError::new(format!(
                "the share server {} could not be found",
                server.host
            ))
        })?;
    let mut last = "the share server has no address";
    let mut found = None;
    for addr in addrs {
        if cancelled() {
            return Err(UploadError::cancelled());
        }
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(tcp) => {
                found = Some(tcp);
                break;
            }
            Err(error) => last = plain_io(&error),
        }
    }
    let tcp = found.ok_or_else(|| UploadError::new(last))?;
    let failed = |error: io::Error| UploadError::new(plain_io(&error));
    tcp.set_read_timeout(Some(POLL)).map_err(failed)?;
    tcp.set_write_timeout(Some(WRITE_TIMEOUT)).map_err(failed)?;
    tcp.set_nodelay(true).map_err(failed)?;
    let tcp = Polled(tcp);
    if !server.tls {
        return Ok(Box::new(tcp));
    }
    let name = rustls::pki_types::ServerName::try_from(server.host.clone())
        .map_err(|_| UploadError::new(format!("{} is not a valid server name", server.host)))?;
    let tls = rustls::ClientConnection::new(tls_config(), name)
        .map_err(|_| UploadError::new("the secure connection to the share server failed"))?;
    Ok(Box::new(rustls::StreamOwned::new(tls, tcp)))
}

/// Open the upload WebSocket, TLS handshake included, within [`HANDSHAKE_TIMEOUT`]. The server
/// may send no message or frame larger than [`MAX_ANSWER`].
fn open_socket(server: &Server, cancelled: &dyn Fn() -> bool) -> Result<Socket, UploadError> {
    use tungstenite::handshake::HandshakeError;

    let stream = connect(server, cancelled)?;
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_ANSWER))
        .max_frame_size(Some(MAX_ANSWER));
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut attempt =
        tungstenite::client::client_with_config(server.upload_url(), stream, Some(config));
    loop {
        match attempt {
            Ok((socket, _)) => return Ok(socket),
            Err(HandshakeError::Interrupted(midway)) => {
                if cancelled() {
                    return Err(UploadError::cancelled());
                }
                if Instant::now() >= deadline {
                    return Err(UploadError::new("the share server did not answer in time"));
                }
                attempt = midway.handshake();
            }
            Err(HandshakeError::Failure(error)) => return Err(UploadError::new(plain_ws(&error))),
        }
    }
}

/// The server's next JSON answer on the socket, within `timeout`. An `error` field is a refusal.
fn answer(
    socket: &mut Socket,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<serde_json::Value, UploadError> {
    let deadline = Instant::now() + timeout;
    loop {
        match socket.read() {
            Ok(Frame::Text(text)) => {
                let value: serde_json::Value =
                    serde_json::from_str(text.as_str()).map_err(|_| {
                        UploadError::new("the share server sent an answer that is not JSON")
                    })?;
                return match value.get("error") {
                    Some(code) => Err(UploadError::new(refusal(code))),
                    None => Ok(value),
                };
            }
            Ok(Frame::Close(_)) => {
                return Err(UploadError::new("the share server closed the connection"));
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                if cancelled() {
                    return Err(UploadError::cancelled());
                }
                if Instant::now() >= deadline {
                    return Err(UploadError::new("the share server did not answer in time"));
                }
            }
            Err(error) => return Err(UploadError::new(plain_ws(&error))),
        }
    }
}

/// What a server's error code means. An unknown one is cut short: it is the server's text.
fn refusal(code: &serde_json::Value) -> String {
    match code.as_u64() {
        Some(400) => "the share server refused the expiry or the download limit".to_string(),
        Some(401) => "the share server accepts uploads from signed-in users only".to_string(),
        Some(413) => "the payload is larger than the share server accepts".to_string(),
        _ => {
            let mut text: String = code.to_string().chars().take(MAX_REFUSAL).collect();
            if text.len() < code.to_string().len() {
                text.push('…');
            }
            format!("the share server refused the upload ({text})")
        }
    }
}

/// Upload `input`, `plain_len` bytes of plaintext, as one share. `metadata` is the JSON the
/// download page shows. `progress` receives the plaintext bytes sent so far. `cancelled` is
/// asked while connecting, between records and while waiting for the server, and stops the
/// upload when it answers `true`: the server then discards what it has.
#[allow(clippy::too_many_arguments)]
pub fn upload(
    server: &Server,
    keys: &Keys,
    metadata: &[u8],
    expiry_secs: u32,
    downloads: u32,
    input: impl Read,
    plain_len: u64,
    cancelled: &dyn Fn() -> bool,
    mut progress: impl FnMut(u64),
) -> Result<Remote, UploadError> {
    let mut socket = open_socket(server, cancelled)?;
    let hello = serde_json::json!({
        "fileMetadata": URL_SAFE_NO_PAD.encode(keys.encrypt_metadata(metadata)),
        "authorization": format!("send-v1 {}", URL_SAFE_NO_PAD.encode(keys.auth_key())),
        "timeLimit": expiry_secs,
        "dlimit": downloads,
    });
    socket
        .send(Frame::text(hello.to_string()))
        .map_err(|error| UploadError::new(plain_ws(&error)))?;
    let accepted = answer(&mut socket, ACCEPT_TIMEOUT, cancelled)?;
    let field = |name: &str| accepted.get(name).and_then(|value| value.as_str());
    let remote = match (field("id"), field("ownerToken")) {
        (Some(id), Some(owner_token))
            if valid_id(id) && !owner_token.is_empty() && owner_token.len() <= 256 =>
        {
            Remote {
                id: id.to_string(),
                owner_token: owner_token.to_string(),
                // Built here: a link the server names could point anywhere.
                url: format!("{}/download/{id}/", server.base),
            }
        }
        _ => {
            return Err(UploadError::new(
                "the share server sent an answer this client cannot use",
            ));
        }
    };
    // From here the server holds an id, so every failure carries it.
    let with_remote = |error: UploadError| UploadError {
        remote: Some(remote.clone()),
        ..error
    };
    let sent = encrypt_stream(keys, input.take(plain_len), |bytes, done| {
        socket
            .send(Frame::binary(bytes))
            .map_err(|error| plain_ws(&error))?;
        progress(done);
        match cancelled() {
            true => Err(UploadError::cancelled().reason),
            false => Ok(()),
        }
    });
    if let Err(reason) = sent {
        let error = match cancelled() {
            true => UploadError::cancelled(),
            false => UploadError::new(reason),
        };
        return Err(with_remote(error));
    }
    if let Err(error) = socket.send(Frame::binary(vec![0u8])) {
        return Err(with_remote(UploadError::new(plain_ws(&error))));
    }
    answer(&mut socket, STORE_TIMEOUT, cancelled).map_err(with_remote)?;
    let _ = socket.close(None);
    Ok(remote)
}

/// Delete a share on the server. A share the server no longer has is deleted already.
pub fn delete(server: &Server, remote: &Remote, timeout: Duration) -> Result<(), String> {
    if !valid_id(&remote.id) {
        return Err("the share id is not valid".to_string());
    }
    let url = format!("{}/api/delete/{}", server.base, remote.id);
    match agent(timeout)
        .post(&url)
        .send_json(serde_json::json!({ "owner_token": remote.owner_token }))
    {
        Ok(response) if (200..300).contains(&response.status()) => Ok(()),
        Err(ureq::Error::Status(404, _)) => Ok(()),
        Ok(response) => Err(format!("the share server answered {}", response.status())),
        Err(ureq::Error::Status(code, _)) => Err(format!("the share server answered {code}")),
        Err(ureq::Error::Transport(_)) => Err("the share server could not be reached".to_string()),
    }
}
