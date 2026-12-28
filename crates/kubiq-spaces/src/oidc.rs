//! `oidc.authorize`: a sign-in at a service, in the browser of the user (RFC 8252, RFC 7636).
//!
//! The host makes the state, the nonce and the PKCE pair, and holds an endpoint on this machine for
//! as long as one sign-in runs. The endpoint takes one answer, and only with the state of this
//! sign-in. The script gets the code and the verifier, and gets its tokens itself with `http.fetch`.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::dialogs::Way;
use crate::grants::{HostPattern, odd_number, oidc_key};
use crate::manifest::{Oidc, Redirect};
use crate::picks;
use crate::powers::{CallError, Code, Env, text};
use crate::proto::{PickAsk, PickWhat, Quoted};

/// How long the user has at the service.
pub const TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const TIMEOUT_MAX: Duration = Duration::from_secs(10 * 60);
/// The address of a sign-in page, with all that the script and the host add.
pub const URL_CAP: usize = 16 << 10;
/// The head of one request to the endpoint.
/// A browser sends the cookies of the host for each port, so it can be long.
const HEAD_CAP: usize = 64 << 10;
/// Connections that the endpoint reads at one time.
const READERS: usize = 16;
const READ_TIME: Duration = Duration::from_secs(2);
/// An older sign-in of the same space gives its port back in this time.
const PORT_WAIT: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_millis(50);
/// Characters of a text of the service in an error.
const WHY_CHARS: usize = 300;

/// All but the unreserved characters of RFC 3986.
const PLAIN: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The parameters that the host writes, or that would change where the answer goes.
const RESERVED: [&str; 11] = [
    "client_id",
    "code_challenge",
    "code_challenge_method",
    "nonce",
    "redirect_uri",
    "request",
    "request_uri",
    "response_mode",
    "response_type",
    "scope",
    "state",
];

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    match op {
        "oidc.authorize" => authorize(env, args),
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

fn authorize(env: &Env, args: &Value) -> Result<Value, CallError> {
    let row = row(env, &text(args, "name")?)?;
    let redirect = row
        .redirect()
        .ok_or_else(|| CallError::fail("oidc: `redirect` in the manifest is not valid."))?;
    let secrets = Secrets::new()?;
    let page = Page::new(row, args)?;
    let limit = args.get("timeoutMs").and_then(Value::as_u64);
    let limit = limit.map_or(TIMEOUT, |ms| Duration::from_millis(ms).min(TIMEOUT_MAX));

    // First the place on the screen: a call that gets none must not end the sign-in that runs.
    let turn = env.dialogs.claim("", Way::Asked)?;
    let number = env.live.sign_ins.fetch_add(1, Ordering::SeqCst) + 1;
    // Before the dialog, so a port that is not free is an error before the user signs in.
    let endpoint = Endpoint::open(&redirect)?;
    let ask = PickAsk {
        what: PickWhat::SignIn {
            origin: page.origin.clone(),
            url: Quoted(page.address(&secrets, &endpoint.address)?),
        },
        gives: format!(
            "The sign-in page opens in your browser. The answer comes to {} on this machine, and the script gets the sign-in code.",
            endpoint.address
        ),
        reason: picks::words(args, "reason"),
        candidates: Vec::new(),
    };
    let yes = turn.run(|turn| Ok(json!(turn.show(ask)?.is_some())))?;
    if yes != json!(true) {
        return Err(CallError::denied(
            "dialog",
            "Dialog cancelled. The sign-in page was not opened.",
        ));
    }
    let end = Instant::now() + limit;
    let answer = endpoint.wait(&secrets.state, || {
        if env.dialogs.closed() {
            Some(CallError::fail(
                "Closed before the end of the sign-in: the space is closed or started again.",
            ))
        } else if env.live.sign_ins.load(Ordering::SeqCst) != number {
            Some(CallError::fail(
                "A newer sign-in of this space took the place of this one.",
            ))
        } else if Instant::now() >= end {
            Some(CallError::new(
                Code::Timeout,
                "No answer of the sign-in service in time.",
            ))
        } else {
            None
        }
    })?;
    let mut params = answer;
    if let Some(error) = params.remove("error") {
        return Err(refused(&error, params.get("error_description")));
    }
    let code = params
        .remove("code")
        .filter(|code| !code.is_empty())
        .ok_or_else(|| CallError::fail("The answer of the sign-in service has no code."))?;
    Ok(json!({
        "code": code,
        "redirectUri": endpoint.address,
        "codeVerifier": secrets.verifier,
        "nonce": secrets.nonce,
        "params": params,
    }))
}

/// The row `name` of the manifest, when the user allowed it.
fn row<'a>(env: &'a Env, name: &str) -> Result<&'a Oidc, CallError> {
    let rows = &env.manifest.permissions.oidc;
    let Some(row) = rows.iter().find(|row| row.name == name) else {
        return Err(CallError::not_granted(
            "oidc",
            format!(
                "oidc: not in the manifest: the service `{name}`. Add it as `[[permissions.oidc]]` in space.toml."
            ),
        ));
    };
    match env.grants.allowed(&oidc_key(name)) {
        true => Ok(row),
        false => Err(CallError::denied(
            "oidc",
            format!("oidc: the service `{name}` was denied by the user."),
        )),
    }
}

/// The error of the service. Its texts come from outside, so they are short and plain here.
fn refused(error: &str, more: Option<&String>) -> CallError {
    let clean = |text: &str| -> String {
        let text = text.chars().filter(|c| !crate::manifest::hidden(*c));
        text.take(WHY_CHARS).collect()
    };
    let more = more.map(|m| format!(" Description: {}", clean(m)));
    let message = format!(
        "The sign-in did not complete. Error of the service: {}.{}",
        clean(error),
        more.unwrap_or_default()
    );
    match error {
        "access_denied" => CallError::denied("oidc", message),
        _ => CallError::fail(message),
    }
}

/// What only this sign-in knows.
struct Secrets {
    state: String,
    nonce: String,
    verifier: String,
}

impl Secrets {
    fn new() -> Result<Secrets, CallError> {
        let random = || {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes)
                .map_err(|e| CallError::fail(format!("oidc: no random numbers: {e}")))?;
            Ok::<_, CallError>(BASE64_URL_SAFE_NO_PAD.encode(bytes))
        };
        Ok(Secrets {
            state: random()?,
            nonce: random()?,
            verifier: random()?,
        })
    }

    fn challenge(&self) -> String {
        BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }
}

/// The sign-in page, after its checks.
struct Page {
    /// With its own query, when it has one.
    url: String,
    origin: String,
    params: Vec<(String, String)>,
}

impl Page {
    fn new(row: &Oidc, args: &Value) -> Result<Page, CallError> {
        let url = text(args, "url")?;
        let origin = origin(row, &url)?;
        let client = text(args, "clientId")?;
        if client.is_empty() {
            return Err(CallError::fail("oidc: `clientId` is empty."));
        }
        let scope = match args.get("scope") {
            None | Some(Value::Null) => "openid".to_string(),
            Some(_) => text(args, "scope")?,
        };
        let mut params = vec![("client_id".to_string(), client)];
        if !scope.is_empty() {
            params.push(("scope".into(), scope));
        }
        let none = Map::new();
        let more = match args.get("params") {
            None | Some(Value::Null) => &none,
            Some(more) => more
                .as_object()
                .ok_or_else(|| CallError::fail("oidc: `params` must be an object of strings."))?,
        };
        let query = url.split_once('?').map_or("", |(_, query)| query);
        let own = query.split('&').filter_map(pair).map(|(name, _)| name);
        if let Some(name) = own
            .chain(more.keys().cloned())
            .find(|name| RESERVED.contains(&name.as_str()))
        {
            return Err(CallError::fail(format!(
                "oidc: Kubiq writes the parameter `{name}`. Remove it from `url` and `params`."
            )));
        }
        for (name, value) in more {
            let value = value
                .as_str()
                .ok_or_else(|| CallError::fail("oidc: `params` must be an object of strings."))?;
            params.push((name.clone(), value.into()));
        }
        Ok(Page {
            url,
            origin,
            params,
        })
    }

    /// The whole address for the browser.
    fn address(&self, secrets: &Secrets, redirect: &str) -> Result<String, CallError> {
        let challenge = secrets.challenge();
        let own = [
            ("response_type", "code"),
            ("redirect_uri", redirect),
            ("state", &secrets.state),
            ("nonce", &secrets.nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        let all = (self.params.iter())
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .chain(own);
        let mut out = self.url.trim_end_matches(['?', '&']).to_string();
        for (name, value) in all {
            out.push(if out.contains('?') { '&' } else { '?' });
            out.extend(utf8_percent_encode(name, PLAIN));
            out.push('=');
            out.extend(utf8_percent_encode(value, PLAIN));
        }
        match out.len() > URL_CAP {
            true => Err(CallError::new(
                Code::TooLarge,
                format!(
                    "oidc: the address of the sign-in page is larger than {} KiB.",
                    URL_CAP >> 10
                ),
            )),
            false => Ok(out),
        }
    }
}

/// Check the address of a sign-in page. The answer is its origin, as the dialog shows it.
fn origin(row: &Oidc, url: &str) -> Result<String, CallError> {
    let bad = |why: &str| CallError::fail(format!("oidc: the `url` of the sign-in page {why}"));
    // The browser reads the text by itself, so it holds only what each reader takes the same way.
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~:/?[]@!$&'()*+,;=%".contains(&b);
    if url.contains('#') {
        return Err(bad("has a fragment. Remove the text from `#` on."));
    }
    if url.len() > URL_CAP || !url.bytes().all(plain) {
        return Err(bad(
            "is too long or holds a character that must be percent-encoded.",
        ));
    }
    let uri: ureq::http::Uri = url.parse().map_err(|_| bad("is not a URL."))?;
    let (scheme, usual) = match uri.scheme_str() {
        Some("https") => ("https", 443),
        Some("http") => ("http", 80),
        _ => return Err(bad("must start with https://.")),
    };
    let authority = uri.authority().ok_or_else(|| bad("has no host."))?;
    if authority.as_str().contains('@') {
        return Err(bad("holds a user name or a password."));
    }
    let host = authority.host().to_ascii_lowercase();
    if odd_number(host.trim_matches(['[', ']'])) {
        return Err(bad("has a host that is a number and not a plain address."));
    }
    let port = authority.port_u16().unwrap_or(usual);
    let shown = match port == usual {
        true => host.clone(),
        false => format!("{host}:{port}"),
    };
    let mut patterns = row.hosts.iter().filter_map(|h| HostPattern::parse(h));
    let Some(pattern) = patterns.find(|p| p.matches(&host, port, usual)) else {
        return Err(CallError::not_granted(
            "oidc",
            format!(
                "oidc: not allowed in the manifest: the host `{shown}` for `{}`. Add it to `hosts` of this row in space.toml.",
                row.name
            ),
        ));
    };
    if scheme == "http" && !pattern.local() {
        return Err(bad("must start with https://."));
    }
    Ok(format!("{scheme}://{shown}"))
}

/// One `name=value` of a query, decoded.
fn pair(text: &str) -> Option<(String, String)> {
    let (name, value) = text.split_once('=').unwrap_or((text, ""));
    let decoded = |text: &str| {
        let text = text.replace('+', " ");
        let text = percent_decode_str(&text).decode_utf8_lossy();
        text.into_owned()
    };
    (!name.is_empty()).then(|| (decoded(name), decoded(value)))
}

/// The place on this machine where the answer comes. It goes away with the call.
struct Endpoint {
    listeners: Vec<TcpListener>,
    path: String,
    /// The `redirect_uri`.
    address: String,
}

impl Endpoint {
    fn open(redirect: &Redirect) -> Result<Endpoint, CallError> {
        let end = Instant::now() + PORT_WAIT;
        let (port, listeners) = loop {
            match listen(redirect) {
                Ok(open) => break open,
                Err(e) if e.kind() == ErrorKind::AddrInUse && Instant::now() < end => {
                    std::thread::sleep(LOOK);
                }
                Err(e) => {
                    let port = redirect.port.map(|p| format!(" {p}")).unwrap_or_default();
                    return Err(CallError::fail(format!(
                        "oidc: the port{port} for the answer of the sign-in is not available: {e}"
                    )));
                }
            }
        };
        Ok(Endpoint {
            listeners,
            path: redirect.path.clone(),
            address: format!("http://{}:{port}{}", redirect.host, redirect.path),
        })
    }

    /// Wait for the answer with `state`. `over` says when to stop.
    fn wait(
        &self,
        state: &str,
        over: impl Fn() -> Option<CallError>,
    ) -> Result<BTreeMap<String, String>, CallError> {
        let (tx, rx) = flume::bounded(READERS);
        let readers = Arc::new(AtomicUsize::new(0));
        loop {
            for listener in &self.listeners {
                // What comes past the limit waits in the queue of the listener.
                while readers.load(Ordering::SeqCst) < READERS {
                    let Ok((stream, _)) = listener.accept() else {
                        break;
                    };
                    readers.fetch_add(1, Ordering::SeqCst);
                    let (tx, readers) = (tx.clone(), readers.clone());
                    let (path, state) = (self.path.clone(), state.to_string());
                    // A browser opens connections that it does not use, so none may hold the others.
                    std::thread::spawn(move || {
                        if let Some(answer) = serve(stream, &path, &state) {
                            let _ = tx.try_send(answer);
                        }
                        readers.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            }
            if let Ok(answer) = rx.recv_timeout(LOOK) {
                return Ok(answer);
            }
            if let Some(why) = over() {
                return Err(why);
            }
        }
    }
}

fn listen(redirect: &Redirect) -> std::io::Result<(u16, Vec<TcpListener>)> {
    let first = TcpListener::bind((Ipv4Addr::LOCALHOST, redirect.port.unwrap_or(0)))?;
    let port = first.local_addr()?.port();
    let mut out = vec![first];
    if redirect.host == "localhost" {
        // The browser can go to either address. Another program must not have the second one.
        match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
            Ok(second) => out.push(second),
            Err(e) if e.kind() == ErrorKind::AddrInUse => return Err(e),
            // This machine has no IPv6.
            Err(_) => {}
        }
    }
    for listener in &out {
        listener.set_nonblocking(true)?;
    }
    Ok((port, out))
}

/// Read one request and answer it. The result is the parameters of the answer of the service.
fn serve(mut stream: TcpStream, path: &str, state: &str) -> Option<BTreeMap<String, String>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(READ_TIME)).ok()?;
    stream.set_write_timeout(Some(READ_TIME)).ok()?;
    let head = head(&mut stream)?;
    let (status, words, found) = match read(&head, path, state) {
        Ok(params) if params.contains_key("error") => (
            "200 OK",
            "The sign-in did not complete. Close this page and return to Kubiq.",
            Some(params),
        ),
        Ok(params) => (
            "200 OK",
            "Sign-in complete. Close this page and return to Kubiq.",
            Some(params),
        ),
        Err("404 Not Found") => ("404 Not Found", "Not found.", None),
        Err(status) => (status, "This is not the answer of an open sign-in.", None),
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Kubiq</title><p>{words}</p></html>"
    );
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n\r\n{body}",
        body.len()
    );
    // The answer counts also when the browser does not wait for the page.
    let _ = stream.write_all(answer.as_bytes());
    let _ = stream.shutdown(std::net::Shutdown::Write);
    found
}

/// The head of a request, up to its empty line.
fn head(stream: &mut TcpStream) -> Option<String> {
    let end = Instant::now() + READ_TIME;
    let (mut out, mut part) = (Vec::new(), [0u8; 2048]);
    while !out.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut part).ok()?;
        if n == 0 || out.len() + n > HEAD_CAP || Instant::now() > end {
            return None;
        }
        out.extend_from_slice(&part[..n]);
    }
    String::from_utf8(out).ok()
}

/// The parameters of a request that has the right path and the right state, or the status.
fn read(head: &str, path: &str, state: &str) -> Result<BTreeMap<String, String>, &'static str> {
    const BAD: &str = "400 Bad Request";
    let mut first = head.lines().next().unwrap_or_default().split(' ');
    let (Some(method), Some(target)) = (first.next(), first.next()) else {
        return Err(BAD);
    };
    let (at, query) = target.split_once('?').unwrap_or((target, ""));
    if at != path {
        return Err("404 Not Found");
    }
    if method != "GET" {
        return Err("405 Method Not Allowed");
    }
    let mut out = BTreeMap::new();
    for (name, value) in query.split('&').filter_map(pair) {
        // A parameter that is there twice can mean two things.
        if out.insert(name, value).is_some() {
            return Err(BAD);
        }
    }
    match out.remove("state").is_some_and(|s| s == state) {
        true => Ok(out),
        false => Err(BAD),
    }
}

/// What a browser does at the end of a sign-in at `url`, for a test: send the state of `url` and
/// `answer` to its `redirect_uri`.
pub(crate) fn redirect(url: &str, answer: &BTreeMap<String, String>) -> Result<(), String> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let sent: BTreeMap<_, _> = query.split('&').filter_map(pair).collect();
    let of = |name: &str| sent.get(name).ok_or(format!("the address has no `{name}`"));
    let (to, state) = (of("redirect_uri")?, of("state")?);
    let rest = to.strip_prefix("http://").unwrap_or(to);
    let (place, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut target = format!("{path}?");
    for (name, value) in answer.iter().chain([(&"state".to_string(), state)]) {
        target.extend(utf8_percent_encode(name, PLAIN));
        target.push('=');
        target.extend(utf8_percent_encode(value, PLAIN));
        target.push('&');
    }
    let sent = TcpStream::connect(place).and_then(|mut stream| {
        stream.set_read_timeout(Some(READ_TIME * 2))?;
        write!(
            stream,
            "GET {} HTTP/1.1\r\nHost: {place}\r\nConnection: close\r\n\r\n",
            target.trim_end_matches('&')
        )?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        Ok(answer)
    });
    match sent {
        Ok(answer) if answer.starts_with("HTTP/1.1 200") => Ok(()),
        Ok(answer) => Err(format!(
            "the sign-in did not take the answer: {}",
            answer.lines().next().unwrap_or_default()
        )),
        Err(e) => Err(format!("the sign-in did not take the answer: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idp(hosts: &[&str]) -> Oidc {
        Oidc {
            name: "idp".into(),
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            redirect: None,
        }
    }

    #[test]
    fn a_sign_in_page_is_on_a_named_host_and_has_no_trick_in_its_address() {
        let row = idp(&["login.a.com", "*.b.com", "localhost:9000"]);
        for (url, want) in [
            ("https://login.a.com/authorize", "https://login.a.com"),
            ("https://LOGIN.a.com:443/x?p=1", "https://login.a.com"),
            ("https://x.b.com/a", "https://x.b.com"),
            ("http://localhost:9000/a", "http://localhost:9000"),
        ] {
            assert_eq!(origin(&row, url).unwrap(), want, "{url}");
        }
        for url in [
            "http://login.a.com/a",
            "https://login.a.com:8443/a",
            "https://a.com/a",
            "https://login.a.com@evil.com/a",
            "https://evil.com\\@login.a.com/a",
            "https://login.a.com/a#b",
            "https://login.a.com/a b",
            "https://2130706433/a",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "/authorize",
        ] {
            assert!(origin(&row, url).is_err(), "{url}");
        }
    }

    #[test]
    fn the_host_writes_the_parameters_that_protect_the_sign_in() {
        let row = idp(&["login.a.com"]);
        let page = |url: &str, params: Value| {
            let args = json!({ "url": url, "clientId": "me & co", "params": params });
            Page::new(&row, &args)
        };
        let secrets = Secrets::new().unwrap();
        let good = page("https://login.a.com/a?p=one", json!({ "prompt": "login" })).unwrap();
        let url = good.address(&secrets, "http://127.0.0.1:1234/callback");
        let url = url.unwrap();
        assert!(url.starts_with("https://login.a.com/a?p=one&client_id=me%20%26%20co&"));
        let query = url.split_once('?').unwrap().1;
        let all: BTreeMap<_, _> = query.split('&').filter_map(pair).collect();
        assert_eq!(all["redirect_uri"], "http://127.0.0.1:1234/callback");
        assert_eq!(all["state"], secrets.state);
        assert_eq!(all["scope"], "openid");
        assert_eq!(all["prompt"], "login");
        assert_eq!(all["code_challenge"], secrets.challenge());
        for name in RESERVED {
            let why = page("https://login.a.com/a", json!({ name: "x" }));
            assert!(why.is_err_and(|e| e.message.contains(name)), "{name}");
            let why = page(&format!("https://login.a.com/a?{name}=x"), json!({}));
            assert!(why.is_err(), "{name}");
        }
        assert!(page("https://login.a.com/a?%73tate=x", json!({})).is_err());
        assert!(page("https://login.a.com/a", json!({ "a": 1 })).is_err());
    }

    #[test]
    fn the_challenge_is_the_one_of_rfc_7636() {
        let secrets = Secrets {
            state: String::new(),
            nonce: String::new(),
            verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
        };
        assert_eq!(
            secrets.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn only_a_get_with_the_right_path_and_state_is_an_answer() {
        let of = |first: &str| read(&format!("{first} HTTP/1.1\r\n\r\n"), "/callback", "s1");
        let good = of("GET /callback?code=a%2Bb+c&state=s1&iss=x").unwrap();
        assert_eq!(good["code"], "a+b c");
        assert_eq!(good["iss"], "x");
        assert!(!good.contains_key("state"));
        for (first, status) in [
            ("GET /favicon.ico", "404 Not Found"),
            ("POST /callback?code=a&state=s1", "405 Method Not Allowed"),
            ("GET /callback?code=a", "400 Bad Request"),
            ("GET /callback?code=a&state=s2", "400 Bad Request"),
            ("GET /callback?code=a&code=b&state=s1", "400 Bad Request"),
            ("GET /callback?state=s2&state=s1&code=a", "400 Bad Request"),
        ] {
            assert_eq!(of(first).unwrap_err(), status, "{first}");
        }
    }
}
