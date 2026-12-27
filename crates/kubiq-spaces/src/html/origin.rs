//! The loopback origin of an HTML surface, and the bridge between its page and the script.
//!
//! **Each surface has its own server on its own port.** An origin is scheme, host and port, so the
//! browser itself keeps two pages apart: storage, `BroadcastChannel`, `fetch` and `window.opener`
//! all stop at the origin. One shared port with one token for each page would leave all of those
//! open, and the `sandbox` of a policy without `allow-same-origin` would close them but also
//! stops every module script, because a module load from an opaque origin needs a CORS header.
//!
//! Host to page is one stream (server-sent events). Page to host is `POST`, one at a time. Both
//! directions number their messages, and both keep a message until the other end has it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Method, Request, Response, Server};

use super::{HtmlHost, HtmlMessage, HtmlOpen, HtmlSink};
use crate::bundle::{self, Bundle};
use crate::grants::{hex, sha256_hex};
use crate::paths;
use crate::proto::{ConsoleLine, Event, InstanceId, Level};

/// The folders a page may load from, beside the top folder of the page itself.
pub const SHARED_ROOTS: [&str; 2] = ["vendor", "assets"];
/// The largest file a page may load. The limit of a file in a package.
pub const FILE_CAP: usize = 16 << 20;
/// The largest `POST` of a page: one message of 4 MiB with its envelope.
pub const BODY_CAP: usize = (4 << 20) + (64 << 10);
/// What a page may send: messages and bytes each second, and the burst of each.
pub const MESSAGES_PER_SECOND: f64 = 400.;
pub const MESSAGES_BURST: f64 = 800.;
pub const BYTES_PER_SECOND: f64 = (8 << 20) as f64;
pub const BYTES_BURST: f64 = (16 << 20) as f64;
pub const LINES_PER_SECOND: f64 = 100.;
pub const LINES_BURST: f64 = 200.;
/// Events that wait for a page that does not read them.
pub const UNREAD_CAP: usize = 4_096;
pub const UNREAD_BYTES_CAP: usize = 16 << 20;
/// Calls of a page that wait for the script.
pub const CALLS_CAP: usize = 256;
/// A comment on an idle stream. A write to a page that is gone fails, and that ends its thread.
const HEARTBEAT: Duration = Duration::from_secs(10);
const LINE_CAP: usize = 8 << 10;

/// Characters that stay as they are in the path of a URL.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'/');

fn url_path(path: &str) -> String {
    utf8_percent_encode(path, PATH).to_string()
}

/// 256 random bits as hex.
pub(super) fn secret() -> String {
    let mut bytes = [0u8; 32];
    #[cfg(unix)]
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok()
    {
        return hex(&bytes);
    }
    // The keys of `RandomState` come from the system. Without them its hashes tell nothing.
    use std::hash::{BuildHasher, Hasher};
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(i);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    hex(&bytes)
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// A bucket that fills at a rate. `take` is false when it holds too little.
struct Bucket {
    level: f64,
    rate: f64,
    burst: f64,
    at: Instant,
}

impl Bucket {
    fn new(rate: f64, burst: f64) -> Bucket {
        Bucket {
            level: burst,
            rate,
            burst,
            at: Instant::now(),
        }
    }
    fn fill(&mut self) {
        let now = Instant::now();
        let more = now.duration_since(self.at).as_secs_f64() * self.rate;
        self.level = (self.level + more).min(self.burst);
        self.at = now;
    }
    fn has(&mut self, n: f64) -> bool {
        self.fill();
        self.level >= n
    }
    fn take(&mut self, n: f64) -> bool {
        let ok = self.has(n);
        if ok {
            self.level -= n;
        }
        ok
    }
}

struct Bridge {
    /// Counts the documents this surface has loaded. A message names its load, so what a page
    /// left behind before `location.reload()` does not mix with the new one.
    load: u64,
    /// Counts the streams of this load. A new one replaces the last.
    stream: u64,
    /// This load has read from a stream.
    connected: bool,
    next: u64,
    out: VecDeque<(u64, Arc<str>)>,
    out_bytes: usize,
    /// The number of the last message of the page.
    seq: u64,
    /// The host's number of a call to the page's own.
    calls: HashMap<u64, u64>,
    messages: Bucket,
    bytes: Bucket,
    lines: Bucket,
    lost_lines: u64,
    slow_said: bool,
    unread_said: bool,
    closed: bool,
}

struct Page {
    open: HtmlOpen,
    token: String,
    port: u16,
    origin: String,
    /// The first folder of the page's path.
    root: String,
    import_map: String,
    server: Server,
    bridge: Mutex<Bridge>,
    wake: Condvar,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    sink: OnceLock<HtmlSink>,
    theme: Mutex<(bool, BTreeMap<String, String>)>,
    live: Mutex<HashMap<InstanceId, u64>>,
    next_call: AtomicU64,
}

type Key = (InstanceId, u64, String);

/// `HtmlMode::Origin`: a server for each page, for a web view of the interface.
#[derive(Default)]
pub struct Origin {
    shared: Arc<Shared>,
    pages: Mutex<HashMap<Key, Arc<Page>>>,
}

impl Origin {
    pub fn new() -> Origin {
        Origin::default()
    }

    fn page(&self, instance: InstanceId, generation: u64, surface: &str) -> Option<Arc<Page>> {
        let key = (instance, generation, surface.to_string());
        self.pages.lock().unwrap().get(&key).cloned()
    }
}

impl HtmlHost for Origin {
    fn attach(&self, sink: HtmlSink) {
        let _ = self.shared.sink.set(sink);
    }

    fn open(&self, open: HtmlOpen) -> Result<String, String> {
        let key = (open.instance, open.generation, open.surface.clone());
        let page = Page::start(open, self.shared.clone())?;
        let url = page.url();
        if let Some(old) = self.pages.lock().unwrap().insert(key, page) {
            old.close();
        }
        Ok(url)
    }

    fn live(&self, instance: InstanceId, generation: u64) {
        self.shared
            .live
            .lock()
            .unwrap()
            .insert(instance, generation);
    }

    fn emit(&self, instance: InstanceId, generation: u64, surface: &str, name: &str, data: &Value) {
        if let Some(page) = self.page(instance, generation, surface) {
            page.push(json!({"t": "event", "name": name, "data": data}));
        }
    }

    fn answer(
        &self,
        instance: InstanceId,
        generation: u64,
        surface: &str,
        call: u64,
        result: Result<Value, String>,
    ) {
        let Some(page) = self.page(instance, generation, surface) else {
            return;
        };
        let Some(id) = page.bridge.lock().unwrap().calls.remove(&call) else {
            return;
        };
        page.push(match result {
            Ok(value) => json!({"t": "answer", "id": id, "ok": true, "value": value}),
            Err(error) => json!({"t": "answer", "id": id, "ok": false, "error": error}),
        });
    }

    fn close(&self, instance: InstanceId, generation: u64, surface: &str) {
        let key = (instance, generation, surface.to_string());
        let page = self.pages.lock().unwrap().remove(&key);
        if let Some(page) = page {
            page.close();
        }
    }

    fn theme(&self, dark: bool, tokens: &BTreeMap<String, String>) {
        *self.shared.theme.lock().unwrap() = (dark, tokens.clone());
        let pages: Vec<Arc<Page>> = self.pages.lock().unwrap().values().cloned().collect();
        for page in pages {
            // A page that has not loaded gets the theme with its document.
            if page.bridge.lock().unwrap().load > 0 {
                page.push(json!({"t": "theme", "dark": dark, "tokens": theme_tokens(tokens)}));
            }
        }
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        for (_, page) in self.pages.lock().unwrap().drain() {
            page.close();
        }
    }
}

/// Only names that can be a part of a CSS variable.
fn theme_tokens(tokens: &BTreeMap<String, String>) -> BTreeMap<&str, &str> {
    tokens
        .iter()
        .filter(|(k, _)| {
            !k.is_empty()
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

/// The source of the policy that lets exactly this inline text through.
///
/// A nonce would let any text through, because a script of the page can read it from the element.
fn hash_source(text: &str) -> String {
    use base64::Engine;
    let digest = Sha256::digest(text.as_bytes());
    let digest = base64::engine::general_purpose::STANDARD.encode(digest);
    format!("'sha256-{digest}'")
}

/// The policy of every response. Nothing is allowed that is not named here. `inline` is the source
/// of the import map, the one script that stands in a document.
pub fn policy(connect: &[String], resource: &[String], inline: Option<&str>) -> String {
    let more = |list: &[String]| list.iter().map(|o| format!(" {o}")).collect::<String>();
    let (connect, resource) = (more(connect), more(resource));
    let inline = inline.map(|s| format!(" {s}")).unwrap_or_default();
    [
        "default-src 'none'".to_string(),
        format!("script-src 'self'{inline}"),
        // A style cannot run code, and what it loads falls under the lines below.
        "style-src 'self' 'unsafe-inline'".into(),
        format!("img-src 'self' data: blob:{resource}"),
        format!("font-src 'self' data:{resource}"),
        format!("media-src 'self' blob:{resource}"),
        format!("connect-src 'self'{connect}"),
        "worker-src 'self'".into(),
        "frame-src 'none'".into(),
        "object-src 'none'".into(),
        "base-uri 'none'".into(),
        "form-action 'none'".into(),
        "frame-ancestors 'none'".into(),
        // No popup, no download, no dialog, in any browser. The page keeps its own origin, which
        // no other page shares. `allow-forms` only lets the `submit` event reach the page.
        "sandbox allow-scripts allow-same-origin allow-forms".into(),
    ]
    .join("; ")
}

fn mime(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" | "geojson" => "application/json; charset=utf-8",
        "txt" | "md" | "csv" | "tsv" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Where the bridge goes: after `<head>`, or after what may stand before it. The parser then runs
/// the bridge before anything the author wrote.
fn insert_at(html: &str) -> usize {
    let mut at = if html.starts_with('\u{feff}') { 3 } else { 0 };
    loop {
        let rest = &html[at..];
        let skip = rest.len() - rest.trim_start().len();
        let tag = &rest[skip..];
        let is = |name: &str| {
            tag.get(..name.len())
                .is_some_and(|t| t.eq_ignore_ascii_case(name))
                && !tag[name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
        };
        let end = if tag.starts_with("<!--") {
            tag.find("-->").map(|i| i + 3)
        } else if is("<!doctype") || is("<html") || is("<head") {
            tag_end(tag)
        } else {
            None
        };
        match end {
            Some(end) => {
                let head = is("<head");
                at += skip + end;
                if head {
                    return at;
                }
            }
            None => return at,
        }
    }
}

/// The end of the tag at the start of `text`. A `>` inside a quoted attribute does not end it.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// JSON that can stand inside a script element.
fn in_script(value: &Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

#[derive(Deserialize)]
struct Batch {
    load: u64,
    ack: u64,
    messages: Vec<(u64, Said)>,
}

#[derive(Deserialize)]
#[serde(tag = "k", rename_all = "camelCase")]
enum Said {
    Emit {
        name: String,
        #[serde(default)]
        data: Value,
    },
    Call {
        id: u64,
        name: String,
        #[serde(default)]
        args: Vec<Value>,
    },
    Log {
        level: String,
        text: String,
        #[serde(default)]
        place: Option<String>,
        #[serde(default)]
        stack: Option<String>,
    },
}

fn header<'a>(request: &'a Request, name: &str) -> Vec<&'a str> {
    request
        .headers()
        .iter()
        .filter(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
        .collect()
}

impl Page {
    fn start(open: HtmlOpen, shared: Arc<Shared>) -> Result<Arc<Page>, String> {
        let root = match open.page.split_once('/') {
            Some((root, _)) if root != "src" && !bundle::ignored_path(open.page.as_ref()) => {
                root.to_string()
            }
            // At the top of the space the page's folder would be the whole space.
            _ => {
                return Err(format!(
                    "The page `{}` must be in a folder of its own, for example `web/index.html`. The page may load every file of that folder.",
                    open.page
                ));
            }
        };
        let fail = |e: &dyn std::fmt::Display| format!("Cannot start the origin of a page: {e}");
        let server = Server::http("127.0.0.1:0").map_err(|e| fail(&e))?;
        let port = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| fail(&"it has no port"))?
            .port();
        let token = secret();
        let origin = format!("http://127.0.0.1:{port}");
        let imports: BTreeMap<&str, String> = open
            .libs
            .iter()
            .filter_map(|(name, lib)| {
                let path = paths::normalize(&lib.path)?;
                allowed(&root, &path).then(|| {
                    let url = format!("/{token}/{}", url_path(&path));
                    (name.as_str(), url)
                })
            })
            .collect();
        let import_map = in_script(&json!({ "imports": imports }));
        let page = Arc::new(Page {
            token,
            port,
            origin,
            root,
            import_map,
            server,
            bridge: Mutex::new(Bridge {
                load: 0,
                stream: 0,
                connected: false,
                next: 1,
                out: VecDeque::new(),
                out_bytes: 0,
                seq: 0,
                calls: HashMap::new(),
                messages: Bucket::new(MESSAGES_PER_SECOND, MESSAGES_BURST),
                bytes: Bucket::new(BYTES_PER_SECOND, BYTES_BURST),
                lines: Bucket::new(LINES_PER_SECOND, LINES_BURST),
                lost_lines: 0,
                slow_said: false,
                unread_said: false,
                closed: false,
            }),
            wake: Condvar::new(),
            shared,
            open,
        });
        let serving = page.clone();
        std::thread::Builder::new()
            .name("spaces-page".into())
            .spawn(move || {
                for request in serving.server.incoming_requests() {
                    if serving.bridge.lock().unwrap().closed {
                        break;
                    }
                    serving.handle(request);
                }
            })
            .map_err(|e| fail(&e))?;
        Ok(page)
    }

    fn url(&self) -> String {
        format!(
            "{}/{}/{}",
            self.origin,
            self.token,
            url_path(&self.open.page)
        )
    }

    fn close(&self) {
        let mut b = self.bridge.lock().unwrap();
        b.closed = true;
        b.calls.clear();
        self.wake.notify_all();
        drop(b);
        self.server.unblock();
    }

    fn say(&self, level: Level, text: String, origin: Option<String>, stack: Option<String>) {
        let Some(sink) = self.shared.sink.get() else {
            return;
        };
        // The address of a page is a secret. It has no place in a console that people copy from.
        let clean = |t: String, cap: usize| {
            let mut t = t.replace(&format!("{}/{}/", self.origin, self.token), "");
            t = t.replace(&self.token, "…");
            if t.len() > cap {
                let mut cut = cap;
                while !t.is_char_boundary(cut) {
                    cut -= 1;
                }
                t.truncate(cut);
                t.push_str(" … [cut]");
            }
            t
        };
        sink.event(Event::Console {
            instance: self.open.instance,
            line: ConsoleLine {
                level,
                text: clean(text, LINE_CAP),
                at: self.open.opened.elapsed().as_millis() as u64,
                origin: origin.map(|o| clean(o, 512)),
                stack: stack.map(|s| clean(s, LINE_CAP)),
            },
        });
    }

    /// Queue one event for the page.
    fn push(&self, message: Value) {
        let text: Arc<str> = message.to_string().into();
        let mut b = self.bridge.lock().unwrap();
        if b.closed {
            return;
        }
        if b.out.len() >= UNREAD_CAP || b.out_bytes + text.len() > UNREAD_BYTES_CAP {
            let said = std::mem::replace(&mut b.unread_said, true);
            drop(b);
            if !said {
                self.say(
                    Level::Error,
                    format!(
                        "The events of the page of `{}` are not read. New events are dropped until the page reads again.",
                        self.open.surface
                    ),
                    None,
                    None,
                );
            }
            return;
        }
        let id = b.next;
        b.next += 1;
        b.out_bytes += text.len();
        b.out.push_back((id, text));
        self.wake.notify_all();
    }

    // ── requests ────────────────────────────────────────────────────────────

    /// The status of a refusal, or the path after the token.
    fn check(&self, request: &Request) -> Result<String, u16> {
        // A name that somebody points at 127.0.0.1 arrives with that name in `Host`.
        if header(request, "host") != [format!("127.0.0.1:{}", self.port).as_str()] {
            return Err(403);
        }
        let origins = header(request, "origin");
        if origins.iter().any(|o| *o != self.origin) {
            return Err(403);
        }
        let dest = header(request, "sec-fetch-dest");
        if header(request, "sec-fetch-site")
            .iter()
            .any(|s| *s != "same-origin" && !(*s == "none" && dest == ["document"]))
        {
            return Err(403);
        }
        // A service worker outlives its page, and the port is somebody else's tomorrow.
        if !header(request, "service-worker").is_empty()
            || dest.iter().any(|d| {
                matches!(
                    *d,
                    "serviceworker" | "iframe" | "frame" | "embed" | "object"
                )
            })
        {
            return Err(403);
        }
        let path = request.url().split(['?', '#']).next().unwrap_or("");
        let rest = path.strip_prefix('/').ok_or(404u16)?;
        let (token, rest) = rest.split_once('/').ok_or(404u16)?;
        if !same(token, &self.token) {
            return Err(404);
        }
        let rest = percent_decode_str(rest).decode_utf8().map_err(|_| 404u16)?;
        Ok(rest.into_owned())
    }

    fn handle(self: &Arc<Self>, request: Request) {
        let path = match self.check(&request) {
            Ok(path) => path,
            Err(status) => return self.respond(request, status, "text/plain", Vec::new(), None),
        };
        let get = matches!(request.method(), Method::Get | Method::Head);
        match path.as_str() {
            "_kubiq/send" if *request.method() == Method::Post => self.receive(request),
            "_kubiq/events" if *request.method() == Method::Get => self.stream(request),
            "_kubiq/send" | "_kubiq/events" => {
                self.respond(request, 405, "text/plain", Vec::new(), None)
            }
            _ if !get => self.respond(request, 405, "text/plain", Vec::new(), None),
            "_kubiq/page.js" => {
                self.respond(
                    request,
                    200,
                    mime("page.js"),
                    self.open.line.page_js.into(),
                    None,
                );
            }
            "_kubiq/page.css" => {
                self.respond(
                    request,
                    200,
                    mime("page.css"),
                    self.open.line.page_css.into(),
                    None,
                );
            }
            path => match self.file(path) {
                Ok(bytes) if mime(path).starts_with("text/html") => {
                    self.document(request, bytes);
                }
                Ok(bytes) => self.respond(request, 200, mime(path), bytes, None),
                Err(status) => self.respond(request, status, "text/plain", Vec::new(), None),
            },
        }
    }

    fn respond(
        &self,
        request: Request,
        status: u16,
        mime: &str,
        body: Vec<u8>,
        inline: Option<&str>,
    ) {
        let mut response = Response::from_data(body).with_status_code(status);
        for (name, value) in self.headers(mime, inline) {
            if let Ok(h) = Header::from_bytes(name, value) {
                response.add_header(h);
            }
        }
        let _ = request.respond(response);
    }

    fn headers(&self, mime: &str, inline: Option<&str>) -> Vec<(&'static str, String)> {
        let web = &self.open.web;
        vec![
            ("Content-Type", mime.into()),
            ("Cache-Control", "no-store".into()),
            ("X-Content-Type-Options", "nosniff".into()),
            ("Referrer-Policy", "no-referrer".into()),
            ("Cross-Origin-Resource-Policy", "same-origin".into()),
            ("Cross-Origin-Opener-Policy", "same-origin".into()),
            (
                "Permissions-Policy",
                "camera=(), microphone=(), geolocation=(), display-capture=(), usb=(), serial=(), hid=(), bluetooth=(), midi=(), payment=(), clipboard-read=()".into(),
            ),
            ("Content-Security-Policy", policy(&web.connect, &web.resource, inline)),
        ]
    }

    /// A file of the bundle that this page may see.
    fn file(&self, path: &str) -> Result<Vec<u8>, u16> {
        let path = paths::normalize(path).ok_or(404u16)?;
        let bundle = &self.open.bundle;
        // The name is checked, and the name behind it: a link in `web/` can point at `src/`.
        let real = bundle.real(&path).ok_or(404u16)?;
        if !allowed(&self.root, &path) || !allowed(&self.root, &real) {
            return Err(404);
        }
        if let Bundle::Folder { root } = &**bundle
            && std::fs::metadata(root.join(&real)).is_ok_and(|m| m.len() > FILE_CAP as u64)
        {
            return Err(413);
        }
        let bytes = bundle.read(&path).map_err(|_| 404u16)?;
        for (name, lib) in &self.open.libs {
            if paths::normalize(&lib.path).as_deref() == Some(&path)
                && let Some(want) = &lib.sha256
                && !sha256_hex(&bytes).eq_ignore_ascii_case(want)
            {
                self.say(
                    Level::Error,
                    format!("The library `{name}` ({path}) does not match its sha256 in space.toml. Not sent to the page."),
                    None,
                    None,
                );
                return Err(403);
            }
        }
        Ok(bytes)
    }

    /// An HTML file, with the bridge in front of everything it holds.
    fn document(&self, request: Request, bytes: Vec<u8>) {
        let dest = header(&request, "sec-fetch-dest");
        // `fetch("part.html")` reads a file. Only a navigation starts a page.
        if !dest.is_empty() && dest != ["document"] || *request.method() == Method::Head {
            return self.respond(request, 200, mime("x.html"), bytes, None);
        }
        let Ok(html) = String::from_utf8(bytes) else {
            self.say(Level::Error, "The page is not UTF-8.".into(), None, None);
            return self.respond(request, 415, "text/plain", Vec::new(), None);
        };
        let load = {
            let mut b = self.bridge.lock().unwrap();
            b.load += 1;
            b.stream += 1;
            // What the script said before the first load belongs to that load. After it, the
            // events were for a document that is gone.
            if std::mem::take(&mut b.connected) {
                b.out.clear();
                b.out_bytes = 0;
            }
            b.seq = 0;
            b.calls.clear();
            self.wake.notify_all();
            b.load
        };
        let boot = {
            let theme = self.shared.theme.lock().unwrap();
            in_script(&json!({
                "base": format!("/{}/", self.token),
                "load": load,
                "data": self.open.data,
                "theme": {"dark": theme.0, "tokens": theme_tokens(&theme.1)},
            }))
        };
        let map = hash_source(&self.import_map);
        let token = &self.token;
        // On one line, so a position in the author's file stays what it is.
        let inject = format!(
            "<link rel=\"stylesheet\" href=\"/{token}/_kubiq/page.css\">\
             <script type=\"application/json\">{boot}</script>\
             <script src=\"/{token}/_kubiq/page.js\"></script>\
             <script type=\"importmap\">{}</script>",
            self.import_map
        );
        let at = insert_at(&html);
        let html = format!("{}{inject}{}", &html[..at], &html[at..]);
        self.respond(request, 200, mime("x.html"), html.into(), Some(&map));
    }

    /// The stream to the page. It gets a thread, because it lasts as long as the page.
    fn stream(self: &Arc<Self>, request: Request) {
        let query = |name: &str| {
            let (_, query) = request.url().split_once('?')?;
            query
                .split('&')
                .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
                .and_then(|v| v.parse::<u64>().ok())
        };
        let load = query("load").unwrap_or(0);
        let last = header(&request, "last-event-id")
            .first()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let me = {
            let mut b = self.bridge.lock().unwrap();
            if load != b.load {
                drop(b);
                // 204 tells an `EventSource` to stop.
                return self.respond(request, 204, "text/plain", Vec::new(), None);
            }
            b.connected = true;
            b.stream += 1;
            b.read(last);
            self.wake.notify_all();
            b.stream
        };
        let mut head = String::from("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n");
        for (name, value) in self.headers("text/event-stream", None) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let page = self.clone();
        // `into_writer` gives the socket. A `Response` would collect 8 KiB before it sends.
        let mut out = request.into_writer();
        let _ = std::thread::Builder::new()
            .name("spaces-stream".into())
            .spawn(move || {
                let _ = (|| -> std::io::Result<()> {
                    out.write_all(head.as_bytes())?;
                    chunk(&mut out, "retry: 250\n\n")?;
                    let mut sent = last;
                    while let Some(text) = page.next(me, load, &mut sent) {
                        chunk(&mut out, &text)?;
                    }
                    if page.bridge.lock().unwrap().closed {
                        chunk(&mut out, "event: bye\ndata: 0\n\n")?;
                    }
                    out.write_all(b"0\r\n\r\n")?;
                    out.flush()
                })();
            });
    }

    /// Wait for the next events of stream `me`. `None` when the stream has ended.
    fn next(&self, me: u64, load: u64, sent: &mut u64) -> Option<String> {
        let mut b = self.bridge.lock().unwrap();
        let until = Instant::now() + HEARTBEAT;
        loop {
            if b.closed || b.stream != me || b.load != load {
                return None;
            }
            let mut text = String::new();
            let from = *sent;
            for (id, message) in b.out.iter().filter(|(id, _)| *id > from) {
                text.push_str(&format!("id: {id}\ndata: {message}\n\n"));
                *sent = *id;
                if text.len() > 256 << 10 {
                    break;
                }
            }
            if !text.is_empty() {
                return Some(text);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Some(": \n\n".into());
            }
            b = self.wake.wait_timeout(b, left).unwrap().0;
        }
    }

    /// Messages of the page.
    fn receive(&self, mut request: Request) {
        // Every `POST` of a browser has an `Origin`. The type makes a foreign page ask first.
        let json = header(&request, "content-type")
            .first()
            .is_some_and(|t| t.starts_with("application/json"));
        if header(&request, "origin").is_empty() || !json {
            return self.respond(request, 403, "text/plain", Vec::new(), None);
        }
        let Some(length) = request.body_length() else {
            return self.respond(request, 411, "text/plain", Vec::new(), None);
        };
        if length > BODY_CAP {
            return self.respond(request, 413, "text/plain", Vec::new(), None);
        }
        let mut body = Vec::with_capacity(length);
        let read = request
            .as_reader()
            .take(BODY_CAP as u64)
            .read_to_end(&mut body);
        let batch = read
            .ok()
            .and_then(|_| serde_json::from_slice::<Batch>(&body).ok());
        let Some(batch) = batch else {
            return self.respond(request, 400, "text/plain", Vec::new(), None);
        };
        let Some(sink) = self.shared.sink.get() else {
            return self.respond(request, 410, "text/plain", Vec::new(), None);
        };
        let instance = self.open.instance;
        // Before the runtime of this page is the one in use, nobody would hear it. After a script
        // falls behind, the page waits too, and its messages wait in the page.
        let live = self.shared.live.lock().unwrap().get(&instance).copied();
        let hold = live != Some(self.open.generation) || sink.busy(instance);

        let mut wait = 0;
        let mut slow = false;
        let mut messages = Vec::new();
        let mut lines = Vec::new();
        let mut refused = Vec::new();
        let accepted = {
            let mut b = self.bridge.lock().unwrap();
            if batch.load != b.load || b.closed {
                drop(b);
                return self.respond(request, 410, "text/plain", Vec::new(), None);
            }
            b.read(batch.ack);
            let count = batch.messages.len().max(1) as f64;
            let share = length as f64 / count;
            for (seq, said) in batch.messages {
                if seq <= b.seq {
                    continue;
                }
                if hold {
                    wait = 50;
                    break;
                }
                if !b.bytes.has(share) || !b.messages.take(1.) {
                    wait = 50;
                    slow = !std::mem::replace(&mut b.slow_said, true);
                    break;
                }
                b.bytes.take(share);
                b.seq = seq;
                let surface = self.open.surface.clone();
                match said {
                    Said::Emit { name, data } => messages.push(HtmlMessage::Emit {
                        instance,
                        surface,
                        name,
                        data,
                    }),
                    Said::Call { id, .. } if b.calls.len() >= CALLS_CAP => refused.push(id),
                    Said::Call { id, name, args } => {
                        let call = self.shared.next_call.fetch_add(1, Ordering::Relaxed) + 1;
                        b.calls.insert(call, id);
                        messages.push(HtmlMessage::Call {
                            instance,
                            surface,
                            call,
                            name,
                            args,
                        });
                    }
                    Said::Log {
                        level,
                        text,
                        place,
                        stack,
                    } => {
                        if !b.lines.take(1.) {
                            b.lost_lines += 1;
                            continue;
                        }
                        let lost = std::mem::take(&mut b.lost_lines);
                        if lost > 0 {
                            let text = format!("{lost} console lines of the page were dropped.");
                            lines.push((Level::System, text, None, None));
                        }
                        let level = match level.as_str() {
                            "debug" => Level::Debug,
                            "warn" => Level::Warn,
                            "error" => Level::Error,
                            _ => Level::Info,
                        };
                        lines.push((level, text, place, stack));
                    }
                }
            }
            b.seq
        };
        if slow {
            lines.push((
                Level::System,
                format!(
                    "More than {MESSAGES_PER_SECOND} messages in one second from the page of `{}`. The messages are slowed down.",
                    self.open.surface
                ),
                None,
                None,
            ));
        }
        for (level, text, place, stack) in lines {
            self.say(level, text, place, stack);
        }
        for message in messages {
            sink.message(message);
        }
        for id in refused {
            let error = format!("{CALLS_CAP} calls wait for the script.");
            self.push(json!({"t": "answer", "id": id, "ok": false, "error": error}));
        }
        let body = json!({"accepted": accepted, "wait": wait}).to_string();
        self.respond(request, 200, mime("x.json"), body.into(), None);
    }
}

impl Bridge {
    /// The page has read every event up to `id`.
    fn read(&mut self, id: u64) {
        while self.out.front().is_some_and(|(i, _)| *i <= id) {
            if let Some((_, text)) = self.out.pop_front() {
                self.out_bytes -= text.len();
            }
        }
        if self.out.len() < UNREAD_CAP / 2 {
            self.unread_said = false;
        }
    }
}

fn chunk(out: &mut impl Write, text: &str) -> std::io::Result<()> {
    write!(out, "{:x}\r\n{text}\r\n", text.len())?;
    out.flush()
}

/// May a page whose top folder is `root` load `path`? The list says what may, not what may not,
/// so `space.toml`, `src/` and every new file at the top of a space stay out of reach.
fn allowed(root: &str, path: &str) -> bool {
    let Some((top, _)) = path.split_once('/') else {
        return false;
    };
    top != "src"
        && (top == root || SHARED_ROOTS.contains(&top))
        && !bundle::ignored_path(path.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bridge_goes_first() {
        let cut = |html: &str| {
            let at = insert_at(html);
            (html[..at].to_string(), html[at..].to_string())
        };
        assert_eq!(cut("<h1>x").0, "");
        assert_eq!(cut("<!doctype html>\n<meta>").0, "<!doctype html>");
        assert_eq!(
            cut("\u{feff}<!-- a > b --><!DOCTYPE html><html lang='a>b'>\n<HEAD data-x=1><script>")
                .0,
            "\u{feff}<!-- a > b --><!DOCTYPE html><html lang='a>b'>\n<HEAD data-x=1>"
        );
        // `<header>` is not `<head>`, and a script before the head still comes second.
        assert_eq!(cut("<header>").0, "");
        assert_eq!(cut("<html><script></script><head>").0, "<html>");
        assert_eq!(cut("<!-- never ends").0, "");
    }

    #[test]
    fn what_a_page_may_load() {
        for yes in ["web/a.js", "web/deep/a.js", "vendor/d3.mjs", "assets/x.png"] {
            assert!(allowed("web", yes), "{yes}");
        }
        for no in [
            "space.toml",
            "src/main.ts",
            "web",
            "web/.env",
            "web/.git/config",
            "other/a.js",
            "Web/a.js",
            "web/node_modules/a.js",
        ] {
            assert!(!allowed("web", no), "{no}");
        }
        assert!(!allowed("src", "src/main.ts"));
    }

    #[test]
    fn secrets_differ() {
        let (a, b) = (secret(), secret());
        assert!(a.len() == 64 && a != b);
        assert!(same(&a, &a.clone()) && !same(&a, &b) && !same(&a, &a[1..]));
    }
}
