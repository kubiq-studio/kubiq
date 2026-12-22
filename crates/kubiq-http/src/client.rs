//! The blocking client, behind a trait so HTTP/2 can replace it.

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ureq::http::{HeaderValue, Method};
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use url::Url;

use crate::model::PartValue;
use crate::resolve::PreparedPart;

/// The most of a response body that is kept, 32 MiB. The rest is counted as truncated.
pub const MAX_BODY: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payload {
    Empty,
    Bytes(Vec<u8>),
    /// Files already read: a part's `Files` value is matched by index with `files`.
    #[allow(clippy::type_complexity)]
    Multipart(Vec<(PreparedPart, Vec<(String, Vec<u8>)>)>),
}

/// The certificate choices of an environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tls {
    /// PEM, trusted beside the system's roots.
    pub ca_pem: Option<Vec<u8>>,
    pub verify_off: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub payload: Payload,
    /// See `Prepared`: what a redirect to another origin must not carry.
    pub secret_headers: Vec<usize>,
    pub secret_body: bool,
    pub timeout_ms: u64,
    pub follow_redirects: bool,
    pub max_redirects: u32,
    pub tls: Tls,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Incoming {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub truncated: bool,
    /// The URL that answered, after redirects.
    pub url: String,
    pub redirects: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    #[error("The request was cancelled.")]
    Cancelled,
    #[error("No answer in {0} ms.")]
    Timeout(u64),
    #[error("Cannot connect: {0}")]
    Connect(String),
    #[error("The certificate is not trusted: {0}")]
    Certificate(String),
    #[error("More than {0} redirects.")]
    Redirects(u32),
    /// A 307 or 308 to another origin would send the secret body again.
    #[error(
        "The server redirects to {0}. The body holds a secret, so Kubiq does not send it there."
    )]
    SecretRedirect(String),
    #[error("{0}")]
    Other(String),
}

pub trait Transport: Send + Sync {
    /// Send, follow redirects, read the body. Checked against `cancel` between the stages.
    fn send(&self, request: &Outgoing, cancel: &AtomicBool) -> Result<Incoming, ClientError>;
}

/// `ureq` 3, HTTP/1.1. Redirects are followed here and not by `ureq`, so each hop is checked.
#[derive(Debug, Default)]
pub struct UreqTransport;

impl Transport for UreqTransport {
    fn send(&self, request: &Outgoing, cancel: &AtomicBool) -> Result<Incoming, ClientError> {
        let started = Instant::now();
        let clock = Clock {
            deadline: (request.timeout_ms > 0)
                .then(|| started.checked_add(Duration::from_millis(request.timeout_ms)))
                .flatten(),
            timeout_ms: request.timeout_ms,
            cancel,
        };
        let tls = tls_config(&request.tls)?;
        let mut hop = Hop::new(request)?;
        let mut redirects = Vec::new();
        loop {
            let mut response = hop.send(&tls, &clock)?;
            clock.check()?;
            let status = response.status().as_u16();
            let target = matches!(status, 301 | 302 | 303 | 307 | 308)
                .then(|| response.headers().get("location"))
                .flatten()
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
            if let Some(location) = target.filter(|_| request.follow_redirects) {
                if redirects.len() as u64 >= u64::from(request.max_redirects) {
                    return Err(ClientError::Redirects(request.max_redirects));
                }
                hop.follow(status, &location, request.secret_body)?;
                redirects.push(hop.url.to_string());
                continue;
            }
            let headers = response
                .headers()
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().to_string(),
                        String::from_utf8_lossy(v.as_bytes()).into_owned(),
                    )
                })
                .collect();
            let status_text = response
                .status()
                .canonical_reason()
                .unwrap_or_default()
                .to_string();
            let (body, truncated) = if hop.method == "HEAD" {
                (Vec::new(), false)
            } else {
                read_body(response.body_mut().as_reader(), &clock)?
            };
            return Ok(Incoming {
                status,
                status_text,
                headers,
                body,
                truncated,
                url: hop.url.to_string(),
                redirects,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
    }
}

struct Clock<'a> {
    deadline: Option<Instant>,
    timeout_ms: u64,
    cancel: &'a AtomicBool,
}

impl Clock<'_> {
    fn check(&self) -> Result<(), ClientError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ClientError::Cancelled);
        }
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(ClientError::Timeout(self.timeout_ms));
        }
        Ok(())
    }

    fn left(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    fn error(&self, error: ureq::Error) -> ClientError {
        if let Err(error) = self.check() {
            return error;
        }
        // The message of ureq can hold the URL, so only the causes that cannot are quoted.
        match error {
            ureq::Error::Timeout(_) => ClientError::Timeout(self.timeout_ms),
            ureq::Error::HostNotFound => ClientError::Connect("the host is not known".into()),
            ureq::Error::ConnectionFailed => ClientError::Connect("the connection failed".into()),
            ureq::Error::Io(error) => self.io(error),
            ureq::Error::Rustls(error) => tls_error(error.to_string()),
            ureq::Error::Tls(message) => tls_error(message.to_string()),
            ureq::Error::BadUri(_) => ClientError::Other("The URL is not valid.".into()),
            ureq::Error::Http(_) => ClientError::Other("The request is not valid HTTP.".into()),
            other => ClientError::Other(other.to_string()),
        }
    }

    fn io(&self, error: io::Error) -> ClientError {
        if let Err(error) = self.check() {
            return error;
        }
        let message = error.to_string();
        if message.contains("certificate") {
            return ClientError::Certificate(message);
        }
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                ClientError::Timeout(self.timeout_ms)
            }
            io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::AddrNotAvailable => ClientError::Connect(message),
            _ if message.starts_with("timeout:") => ClientError::Timeout(self.timeout_ms),
            _ => ClientError::Other(message),
        }
    }
}

fn tls_error(message: String) -> ClientError {
    if message.contains("certificate") {
        ClientError::Certificate(message)
    } else {
        ClientError::Connect(message)
    }
}

fn tls_config(tls: &Tls) -> Result<TlsConfig, ClientError> {
    let mut config = TlsConfig::builder().disable_verification(tls.verify_off);
    if let Some(pem) = &tls.ca_pem
        && !tls.verify_off
    {
        let bad = || ClientError::Certificate("the CA file holds no certificate".into());
        let mut roots: Vec<Certificate<'static>> = Vec::new();
        for item in ureq::tls::parse_pem(pem) {
            if let ureq::tls::PemItem::Certificate(cert) = item.map_err(|_| bad())? {
                roots.push(cert);
            }
        }
        if roots.is_empty() {
            return Err(bad());
        }
        for cert in rustls_native_certs::load_native_certs().certs {
            roots.push(Certificate::from_der(&cert).to_owned());
        }
        config = config.root_certs(RootCerts::Specific(Arc::new(roots)));
    }
    Ok(config.build())
}

/// The request of one hop.
struct Hop {
    method: String,
    url: Url,
    headers: Vec<(String, String)>,
    secret_headers: Vec<usize>,
    body: Option<Vec<u8>>,
}

fn http_url(url: Url) -> Result<Url, ClientError> {
    if matches!(url.scheme(), "http" | "https") {
        Ok(url)
    } else {
        Err(ClientError::Other(format!(
            "Kubiq does not open a {} URL.",
            url.scheme()
        )))
    }
}

impl Hop {
    fn new(request: &Outgoing) -> Result<Hop, ClientError> {
        let url = Url::parse(&request.url)
            .map_err(|_| ClientError::Other("The URL is not valid.".into()))?;
        let mut hop = Hop {
            method: request.method.clone(),
            url: http_url(url)?,
            headers: request.headers.clone(),
            secret_headers: request.secret_headers.clone(),
            body: None,
        };
        // ureq says the length itself, and a wrong one would break the message.
        hop.drop_headers(|name, _| {
            name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("transfer-encoding")
        });
        hop.body = match &request.payload {
            Payload::Empty => None,
            Payload::Bytes(bytes) => Some(bytes.clone()),
            Payload::Multipart(parts) => {
                let (body, boundary) = multipart(parts)?;
                let kind = hop
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                    .map(|(_, v)| v.clone())
                    .filter(|v| v.starts_with("multipart/") && !v.contains("boundary="))
                    .unwrap_or_else(|| "multipart/form-data".to_string());
                hop.drop_headers(|name, _| name.eq_ignore_ascii_case("content-type"));
                hop.headers.push((
                    "Content-Type".to_string(),
                    format!("{kind}; boundary={boundary}"),
                ));
                Some(body)
            }
        };
        Ok(hop)
    }

    /// Remove headers, and keep `secret_headers` pointing at the ones that stay.
    fn drop_headers(&mut self, gone: impl Fn(&str, bool) -> bool) {
        let mut secret = Vec::new();
        let mut kept = Vec::new();
        for (i, (name, value)) in std::mem::take(&mut self.headers).into_iter().enumerate() {
            let is_secret = self.secret_headers.contains(&i);
            if !gone(&name, is_secret) {
                if is_secret {
                    secret.push(kept.len());
                }
                kept.push((name, value));
            }
        }
        self.headers = kept;
        self.secret_headers = secret;
    }

    fn follow(
        &mut self,
        status: u16,
        location: &str,
        secret_body: bool,
    ) -> Result<(), ClientError> {
        let mut next = self
            .url
            .join(location)
            .map_err(|_| ClientError::Other("The server redirects to a bad URL.".into()))
            .and_then(http_url)?;
        // A redirect does not get to choose a credential.
        let _ = next.set_username("");
        let _ = next.set_password(None);

        let to_get = match status {
            301 | 302 => self.method == "POST",
            303 => self.method != "HEAD",
            _ => false,
        };
        if to_get {
            if self.method != "HEAD" {
                self.method = "GET".to_string();
            }
            self.body = None;
            self.drop_headers(|name, _| name.to_ascii_lowercase().starts_with("content-"));
        }
        if next.origin() != self.url.origin() {
            if secret_body && self.body.is_some() {
                return Err(ClientError::SecretRedirect(
                    next.origin().ascii_serialization(),
                ));
            }
            self.drop_headers(|name, secret| {
                secret
                    || ["authorization", "proxy-authorization", "cookie", "host"]
                        .iter()
                        .any(|h| name.eq_ignore_ascii_case(h))
            });
        }
        self.url = next;
        Ok(())
    }

    fn send(
        &self,
        tls: &TlsConfig,
        clock: &Clock<'_>,
    ) -> Result<ureq::http::Response<ureq::Body>, ClientError> {
        clock.check()?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .allow_non_standard_methods(true)
            .timeout_global(clock.left())
            .tls_config(tls.clone())
            .user_agent("kubiq")
            .build()
            .into();
        let invalid = |_| ClientError::Other("The request is not valid HTTP.".into());
        let method = Method::from_bytes(self.method.as_bytes())
            .map_err(|_| ClientError::Other("The method is not valid HTTP.".into()))?;
        let mut builder = ureq::http::Request::builder()
            .method(method)
            .uri(self.url.as_str());
        for (name, value) in &self.headers {
            let value = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
                ClientError::Other(format!("The value of the header {name} is not valid."))
            })?;
            builder = builder.header(name.as_str(), value);
        }
        let response = match &self.body {
            Some(body) => agent.run(builder.body(body.as_slice()).map_err(invalid)?),
            // These say a length even with nothing to send.
            None if matches!(self.method.as_str(), "POST" | "PUT" | "PATCH") => {
                agent.run(builder.body(&[][..]).map_err(invalid)?)
            }
            None => agent.run(builder.body(()).map_err(invalid)?),
        };
        response.map_err(|e| clock.error(e))
    }
}

/// The body up to [`MAX_BODY`], and whether there was more.
fn read_body(mut reader: impl Read, clock: &Clock<'_>) -> Result<(Vec<u8>, bool), ClientError> {
    let mut body = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        clock.check()?;
        let read = match reader.read(&mut chunk) {
            Ok(0) => return Ok((body, false)),
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(clock.io(e)),
        };
        let room = MAX_BODY - body.len();
        if read > room {
            body.extend_from_slice(&chunk[..room]);
            return Ok((body, true));
        }
        body.extend_from_slice(&chunk[..read]);
    }
}

/// What a quoted name in a part header can hold.
fn part_name(name: &str) -> String {
    name.replace('"', "%22")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

type Parts = [(PreparedPart, Vec<(String, Vec<u8>)>)];

fn multipart(parts: &Parts) -> Result<(Vec<u8>, String), ClientError> {
    // One entry for each part on the wire: its header lines and its content.
    let mut entries: Vec<(String, &[u8])> = Vec::new();
    for (part, files) in parts {
        if part
            .content_type
            .as_deref()
            .is_some_and(|t| t.contains(['\r', '\n']))
        {
            return Err(ClientError::Other(
                "A content type of a form part has a line break.".into(),
            ));
        }
        let name = part_name(&part.name);
        let disposition = format!("Content-Disposition: form-data; name=\"{name}\"");
        match &part.value {
            PartValue::Text(text) => {
                let kind = part
                    .content_type
                    .as_ref()
                    .map(|t| format!("\r\nContent-Type: {t}"))
                    .unwrap_or_default();
                entries.push((format!("{disposition}{kind}"), text.as_bytes()));
            }
            PartValue::Files(_) => {
                for (file, bytes) in files {
                    let kind = part
                        .content_type
                        .as_deref()
                        .unwrap_or("application/octet-stream");
                    let header = format!(
                        "{disposition}; filename=\"{}\"\r\nContent-Type: {kind}",
                        part_name(file)
                    );
                    entries.push((header, bytes));
                }
            }
        }
    }

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // The boundary must not occur in any content.
    let boundary = (seed..)
        .map(|n| format!("kubiq-{n:032x}"))
        .find(|b| {
            !entries
                .iter()
                .any(|(_, c)| c.windows(b.len()).any(|w| w == b.as_bytes()))
        })
        .unwrap_or_default();

    let mut body = Vec::new();
    for (header, content) in entries {
        body.extend_from_slice(format!("--{boundary}\r\n{header}\r\n\r\n").as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((body, boundary))
}
