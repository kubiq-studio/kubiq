//! What the HTTP drivers share: the agent, the status-to-error mapping, a small XML tree, percent
//! encoding, digests and UTC dates.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use ureq::Body;
use ureq::http::{self, Response};

use crate::model::{Result, StoreError};
use crate::spec::Params;

/// The largest object a single PUT sends. The drivers read the source into memory first, so the
/// request carries a known length and a payload digest. Multipart and block uploads are not done.
pub(crate) const PUT_CAP: u64 = 256 * 1024 * 1024;

/// The most bytes of a listing or an error body the drivers read.
const BODY_CAP: u64 = 32 * 1024 * 1024;

pub(crate) type Resp = Response<Body>;

/// One agent for a connection. A status is an answer, not an error: the drivers map it. A
/// redirect is not followed, because a signed request does not survive one.
pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .user_agent("kubiq")
        .build()
        .into()
}

/// Sends one request. `body` is `None` for a request without a body.
pub(crate) fn send(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
) -> Result<Resp> {
    let mut b = http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        b = b.header(k.as_str(), v.as_str());
    }
    let bad = |e: http::Error| StoreError::Config(format!("bad request {url}: {e}"));
    let out = match body {
        Some(body) => agent.run(b.body(body).map_err(bad)?),
        None => agent.run(b.body(()).map_err(bad)?),
    };
    out.map_err(|e| StoreError::Connect(e.to_string()))
}

/// Passes a 2xx answer, and maps any other status to an error.
pub(crate) fn ok(mut resp: Resp, what: &str) -> Result<Resp> {
    if resp.status().is_success() {
        Ok(resp)
    } else {
        Err(status_error(&mut resp, what))
    }
}

/// 401 and 403 are `Denied`, 404 is `NotFound`, anything else is `Other`. The message carries the
/// server's `Code` and `Message` when the body has them.
pub(crate) fn status_error(resp: &mut Resp, what: &str) -> StoreError {
    let status = resp.status();
    let header_code = header(resp, "x-ms-error-code");
    let body = read_text(resp).unwrap_or_default();
    let (code, message) = error_text(&body);
    let code = code.or(header_code);
    let detail = match (code, message) {
        (Some(c), Some(m)) => format!("{c}: {m}"),
        (Some(c), None) => c,
        (None, Some(m)) => m,
        (None, None) => format!("HTTP {status}"),
    };
    let msg = format!("{what}: {detail}");
    match status.as_u16() {
        401 | 403 => StoreError::Denied(msg),
        404 => StoreError::NotFound(msg),
        _ => StoreError::Other(msg),
    }
}

/// The `Code` and `Message` of an S3 or Azure XML error body.
pub(crate) fn error_text(body: &str) -> (Option<String>, Option<String>) {
    let Ok(root) = parse_xml(body) else {
        return (None, None);
    };
    let pick = |tag: &str| {
        root.text_of(tag)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    (pick("Code"), pick("Message"))
}

pub(crate) fn read_text(resp: &mut Resp) -> Result<String> {
    resp.body_mut()
        .with_config()
        .limit(BODY_CAP)
        .read_to_string()
        .map_err(|e| StoreError::Connect(e.to_string()))
}

pub(crate) fn header(resp: &Resp, name: &str) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// Copies the answer's body into `sink`.
pub(crate) fn drain(resp: &mut Resp, sink: &mut dyn std::io::Write) -> Result<u64> {
    let mut reader = resp.body_mut().as_reader();
    std::io::copy(&mut reader, sink).map_err(|e| StoreError::Other(format!("read failed: {e}")))
}

/// Reads `src` into memory, up to [`PUT_CAP`].
pub(crate) fn slurp(src: &mut dyn std::io::Read) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(src, PUT_CAP + 1), &mut buf)
        .map_err(|e| StoreError::Other(format!("cannot read the source: {e}")))?;
    if buf.len() as u64 > PUT_CAP {
        return Err(StoreError::Unsupported(format!(
            "the object is larger than {} MiB, and this driver does not do multipart uploads",
            PUT_CAP / (1024 * 1024)
        )));
    }
    Ok(buf)
}

/// `bytes=a-b` for a half-open range, inclusive on the wire.
pub(crate) fn range_header(r: &std::ops::Range<u64>) -> String {
    format!("bytes={}-{}", r.start, r.end - 1)
}

// --- parameters ---

/// A parameter, trimmed, `None` when absent or empty.
pub(crate) fn param<'a>(params: &'a Params, key: &str) -> Option<&'a str> {
    params.get(key).map(|v| v.trim()).filter(|v| !v.is_empty())
}

pub(crate) fn flag(params: &Params, key: &str) -> bool {
    param(params, key)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on"))
}

/// A base URL: `scheme://host[:port][/path]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub scheme: String,
    /// The authority as the `Host` header carries it: the port only when it is not the default.
    pub host: String,
    /// Empty, or starts with `/` and has no trailing `/`.
    pub path: String,
}

impl Endpoint {
    pub fn parse(s: &str) -> Result<Endpoint> {
        let s = s.trim();
        let (scheme, rest) = s.split_once("://").ok_or_else(|| {
            StoreError::Config(format!("the endpoint {s} has no scheme (https://)"))
        })?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "https" && scheme != "http" {
            return Err(StoreError::Config(format!(
                "the endpoint {s} is not http or https"
            )));
        }
        let (auth, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if auth.is_empty() {
            return Err(StoreError::Config(format!("the endpoint {s} has no host")));
        }
        let default = if scheme == "https" { ":443" } else { ":80" };
        let host = auth.strip_suffix(default).unwrap_or(auth).to_string();
        Ok(Endpoint {
            scheme,
            host,
            path: path.trim_end_matches('/').to_string(),
        })
    }
}

// --- encoding and digests ---

/// RFC 3986 percent encoding: every byte but the unreserved set, and `/` when `keep_slash`.
pub(crate) fn encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && b == b'/')
        {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The inverse of [`encode`]; `+` stays `+`.
#[cfg(test)]
pub(crate) fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(h) = std::str::from_utf8(&b[i + 1..i + 3])
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `k=v&k=v`, each part encoded.
pub(crate) fn query_string(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k, false), encode(v, false)))
        .collect::<Vec<_>>()
        .join("&")
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub(crate) fn hmac256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

// --- dates ---

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Year, month, day, hour, minute, second of a Unix time, in UTC.
fn civil(unix: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400) as u32;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, secs / 3600, secs / 60 % 60, secs % 60)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `20130524T000000Z`.
pub(crate) fn iso_basic(unix: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// `2013-05-24T00:00:00Z`.
pub(crate) fn iso_ext(unix: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// `2009-10-12T17:50:30.000Z`, and the same without fractions or with a space for `T`.
pub(crate) fn parse_iso(s: &str) -> Option<i64> {
    let s = s.trim();
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<u32>().ok();
    let y = s.get(0..4)?.parse::<i64>().ok()?;
    let (mo, d, h, mi, sec) = (
        num(5, 7)?,
        num(8, 10)?,
        num(11, 13)?,
        num(14, 16)?,
        num(17, 19)?,
    );
    Some(days_from_civil(y, mo, d) * 86_400 + i64::from(h * 3600 + mi * 60 + sec))
}

/// An RFC 1123 date (`Last-Modified`, `x-ms-date`).
pub(crate) fn http_date(unix: i64) -> String {
    httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(unix.max(0) as u64))
}

pub(crate) fn parse_http_date(s: &str) -> Option<i64> {
    let t = httpdate::parse_http_date(s.trim()).ok()?;
    t.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

// --- XML ---

/// One element: its local name, its text, its children.
#[derive(Debug, Default)]
pub(crate) struct Node {
    pub tag: String,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    pub fn child(&self, tag: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.tag == tag)
    }

    pub fn all<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.tag == tag)
    }

    pub fn text_of(&self, tag: &str) -> Option<&str> {
        self.child(tag).map(|c| c.text.as_str())
    }
}

/// The document's root element.
pub(crate) fn parse_xml(doc: &str) -> Result<Node> {
    use quick_xml::events::Event;
    let bad =
        |e: &dyn std::fmt::Display| StoreError::Other(format!("the server answered bad XML: {e}"));
    let mut reader = quick_xml::Reader::from_str(doc.trim_start_matches('\u{feff}').trim());
    let mut stack: Vec<Node> = vec![Node::default()];
    loop {
        match reader.read_event().map_err(|e| bad(&e))? {
            Event::Start(s) => {
                let tag = AsRef::<str>::as_ref(&s.local_name()).to_string();
                stack.push(Node {
                    tag,
                    ..Node::default()
                });
            }
            Event::Empty(s) => {
                let tag = AsRef::<str>::as_ref(&s.local_name()).to_string();
                if let Some(top) = stack.last_mut() {
                    top.children.push(Node {
                        tag,
                        ..Node::default()
                    });
                }
            }
            Event::End(_) => {
                let done = stack.pop().ok_or_else(|| bad(&"unbalanced tags"))?;
                let parent = stack.last_mut().ok_or_else(|| bad(&"unbalanced tags"))?;
                parent.children.push(done);
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                let entity = format!("&{};", &*r.xml10_content());
                let text = quick_xml::escape::unescape(&entity).map_err(|e| bad(&e))?;
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut doc = stack
        .pop()
        .filter(|_| stack.is_empty())
        .ok_or_else(|| bad(&"unclosed tags"))?;
    doc.children.pop().ok_or_else(|| bad(&"no root element"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        let t = parse_iso("2013-05-24T00:00:00.000Z").unwrap();
        assert_eq!(t, 1_369_353_600);
        assert_eq!(iso_basic(t), "20130524T000000Z");
        assert_eq!(iso_ext(t), "2013-05-24T00:00:00Z");
        assert_eq!(parse_http_date(&http_date(t)), Some(t));
        assert_eq!(http_date(t), "Fri, 24 May 2013 00:00:00 GMT");
    }

    #[test]
    fn encoding() {
        assert_eq!(encode("a b/c~d+é", true), "a%20b/c~d%2B%C3%A9");
        assert_eq!(encode("a/b", false), "a%2Fb");
        assert_eq!(decode("a%20b%2Fc+"), "a b/c+");
    }

    #[test]
    fn endpoint() {
        let e = Endpoint::parse("https://minio.local:443/base/").unwrap();
        assert_eq!(
            (e.scheme.as_str(), e.host.as_str(), e.path.as_str()),
            ("https", "minio.local", "/base")
        );
        let e = Endpoint::parse("http://127.0.0.1:9000").unwrap();
        assert_eq!((e.host.as_str(), e.path.as_str()), ("127.0.0.1:9000", ""));
        assert!(Endpoint::parse("minio.local").is_err());
    }

    #[test]
    fn xml_error_text() {
        let body = "<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code><Message>The key &amp; more</Message></Error>";
        assert_eq!(
            error_text(body),
            (Some("NoSuchKey".into()), Some("The key & more".into()))
        );
    }
}
