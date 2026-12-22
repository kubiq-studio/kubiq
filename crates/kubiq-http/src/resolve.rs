//! `{{name}}` substitution, and the request that leaves.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use base64::Engine;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::model::{
    Auth, Body, Defaults, Environment, KeyPlace, ParamKind, PartValue, RawKind, Request, Variable,
};

/// Where a variable's value came from, nearest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Layer {
    Request,
    /// This machine's value for the environment.
    Machine,
    /// A sealed secret of the environment.
    Secret,
    Environment,
    Folder,
    Collection,
    BuiltIn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub text: String,
    pub secret: bool,
    pub layer: Layer,
}

/// Every variable in force, the first match already chosen. A value may name other variables:
/// they are expanded on use, and a cycle counts as unresolved. A sealed secret is literal text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    pub values: BTreeMap<String, Value>,
    /// Secrets that an environment declares and nobody has set.
    pub unset_secrets: Vec<String>,
}

/// What a scope is built from. `folders` is outermost first. `environments` is the chosen one, then
/// what it extends, nearest first.
#[derive(Clone, Copy, Debug, Default)]
pub struct Layers<'a> {
    pub request: &'a [Variable],
    pub machine: Option<&'a BTreeMap<String, String>>,
    pub secrets: Option<&'a BTreeMap<String, String>>,
    pub environments: &'a [Environment],
    pub folders: &'a [Defaults],
    pub collection: Option<&'a Defaults>,
    /// `$uuid`, `$timestamp`, `$isoTimestamp`, `kubiq.branch` …, from the caller.
    pub built_in: Option<&'a BTreeMap<String, String>>,
}

impl Scope {
    pub fn build(layers: Layers<'_>) -> Scope {
        let lists = || {
            std::iter::once((Layer::Request, layers.request))
                .chain(
                    layers
                        .environments
                        .iter()
                        .map(|e| (Layer::Environment, e.variables.as_slice())),
                )
                .chain(
                    layers
                        .folders
                        .iter()
                        .rev()
                        .map(|d| (Layer::Folder, d.variables.as_slice())),
                )
                .chain(
                    layers
                        .collection
                        .map(|d| (Layer::Collection, d.variables.as_slice())),
                )
        };
        // A name declared secret anywhere stays secret, whichever layer gives its value.
        let declared: BTreeSet<&str> = lists()
            .flat_map(|(_, list)| list)
            .filter(|v| v.secret && !v.disabled)
            .map(|v| v.name.as_str())
            .collect();

        let mut values = BTreeMap::new();
        let mut add = |name: &str, value: &str, secret: bool, layer: Layer| {
            values.entry(name.to_string()).or_insert_with(|| Value {
                text: value.to_string(),
                secret: secret || declared.contains(name),
                layer,
            });
        };
        let file_layers = |from: Layer, to: Layer, add: &mut dyn FnMut(&str, &str, bool, Layer)| {
            for (layer, list) in lists().filter(|(layer, _)| (from..=to).contains(layer)) {
                for v in list.iter().filter(|v| !v.disabled && !v.secret) {
                    add(&v.name, &v.value, false, layer);
                }
            }
        };
        file_layers(Layer::Request, Layer::Request, &mut add);
        for (name, value) in layers.machine.into_iter().flatten() {
            add(name, value, false, Layer::Machine);
        }
        for (name, value) in layers.secrets.into_iter().flatten() {
            add(name, value, true, Layer::Secret);
        }
        file_layers(Layer::Environment, Layer::Collection, &mut add);
        for (name, value) in layers.built_in.into_iter().flatten() {
            add(name, value, false, Layer::BuiltIn);
        }

        let mut unset_secrets: Vec<String> = Vec::new();
        for v in layers.environments.iter().flat_map(|e| &e.variables) {
            if v.secret
                && !v.disabled
                && !values.contains_key(&v.name)
                && !unset_secrets.contains(&v.name)
            {
                unset_secrets.push(v.name.clone());
            }
        }
        Scope {
            values,
            unset_secrets,
        }
    }

    /// The text with every name replaced. `Err` holds the names that have no value, each once.
    pub fn expand(&self, text: &str) -> Result<Expanded, Vec<String>> {
        let (node, _) = self.walk(text);
        if node.missing.is_empty() {
            Ok(Expanded {
                text: node.text,
                secrets: node.secrets,
            })
        } else {
            Err(node.missing)
        }
    }

    /// The text expanded, and whether it stopped at [`MAX_EXPANSION`].
    fn walk(&self, text: &str) -> (Node, bool) {
        let mut walk = Walk {
            scope: self,
            stack: Vec::new(),
            done: HashMap::new(),
            too_large: false,
        };
        let node = walk.text(text);
        (node, walk.too_large)
    }
}

/// The most that values can add to one text. Values that double each other stop here.
const MAX_EXPANSION: usize = 8 * 1024 * 1024;
const MAX_NESTING: usize = 64;

#[derive(Clone, Default)]
struct Node {
    text: String,
    secrets: Vec<String>,
    missing: Vec<String>,
}

fn union(into: &mut Vec<String>, from: &[String]) {
    for name in from {
        if !into.contains(name) {
            into.push(name.clone());
        }
    }
}

struct Walk<'a> {
    scope: &'a Scope,
    stack: Vec<String>,
    done: HashMap<String, Node>,
    too_large: bool,
}

impl Walk<'_> {
    fn text(&mut self, text: &str) -> Node {
        let mut out = Node::default();
        let mut at = 0;
        let mut added = 0;
        for (range, name) in references(text) {
            out.text.push_str(&text[at..range.start]);
            at = range.end;
            let node = self.name(name);
            union(&mut out.secrets, &node.secrets);
            union(&mut out.missing, &node.missing);
            added += node.text.len();
            if added > MAX_EXPANSION {
                self.too_large = true;
                union(&mut out.missing, &[name.to_string()]);
                return out;
            }
            out.text.push_str(&node.text);
        }
        out.text.push_str(&text[at..]);
        out
    }

    fn name(&mut self, name: &str) -> Node {
        if let Some(node) = self.done.get(name) {
            return node.clone();
        }
        let value = self.scope.values.get(name);
        let cycle = self.stack.iter().any(|n| n == name) || self.stack.len() >= MAX_NESTING;
        let Some(value) = value.filter(|_| !cycle) else {
            return Node {
                missing: vec![name.to_string()],
                ..Node::default()
            };
        };
        let mut node = if value.layer == Layer::Secret {
            // A password can hold braces.
            Node {
                text: value.text.clone(),
                ..Node::default()
            }
        } else {
            self.stack.push(name.to_string());
            let node = self.text(&value.text);
            self.stack.pop();
            node
        };
        if value.secret {
            union(&mut node.secrets, &[name.to_string()]);
        }
        self.done.insert(name.to_string(), node.clone());
        node
    }
}

/// Each `{{name}}` of a text: where it is and the name in it.
fn references(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find("{{").map(|i| at + i) {
        let inner = open + 2;
        let Some(close) = text[inner..].find("}}").map(|i| inner + i) else {
            break;
        };
        let name = text[inner..close].trim();
        if name.is_empty() || name.contains(['{', '}', '\n', '"']) {
            at = open + 1;
        } else {
            out.push((open..close + 2, name));
            at = close + 2;
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// The names of the secrets that went into it, through other variables too.
    pub secrets: Vec<String>,
}

/// The names a text uses, in order, each once.
pub fn names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (_, name) in references(text) {
        union(&mut out, &[name.to_string()]);
    }
    out
}

/// Every name a request uses, in the URL, enabled pairs, auth and body.
pub fn names_in(request: &Request) -> Vec<String> {
    let mut texts: Vec<&str> = Vec::new();
    // Query parameters replace the query of the URL, so its names are not used then.
    texts.push(if has_query_params(request) {
        split_url(&request.url).0
    } else {
        &request.url
    });
    for p in request.params.iter().filter(|p| !p.pair.disabled) {
        texts.extend([p.pair.name.as_str(), &p.pair.value]);
    }
    for h in request.headers.iter().filter(|h| !h.disabled) {
        texts.extend([h.name.as_str(), &h.value]);
    }
    match &request.auth {
        Auth::Basic { username, password } => texts.extend([username.as_str(), password]),
        Auth::Bearer { token } => texts.push(token),
        Auth::ApiKey { key, value, .. } => texts.extend([key.as_str(), value]),
        Auth::Inherit | Auth::None | Auth::Unsupported(_) => {}
    }
    match &request.body {
        Body::None => {}
        Body::Raw { text, .. } => texts.push(text),
        Body::Form(pairs) => {
            for p in pairs.iter().filter(|p| !p.disabled) {
                texts.extend([p.name.as_str(), &p.value]);
            }
        }
        Body::Multipart(parts) => {
            for part in parts.iter().filter(|p| !p.disabled) {
                texts.push(&part.name);
                match &part.value {
                    PartValue::Text(text) => texts.push(text),
                    PartValue::Files(files) => texts.extend(files.iter().map(String::as_str)),
                }
                texts.extend(part.content_type.as_deref());
            }
        }
        Body::File { path, content_type } => texts.extend([path.as_str(), content_type]),
    }
    let mut out = Vec::new();
    for text in texts {
        union(&mut out, &names(text));
    }
    out
}

fn has_query_params(request: &Request) -> bool {
    request.params.iter().any(|p| p.kind == ParamKind::Query)
}

/// A URL template as what stands before its query, and the query. The fragment is dropped.
fn split_url(url: &str) -> (&str, Option<&str>) {
    let url = url.split_once('#').map_or(url, |(before, _)| before);
    match url.split_once('?') {
        Some((before, query)) => (before, Some(query)),
        None => (url, None),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedBody {
    Empty,
    Text(String),
    /// Built by the client from files the host reads.
    Multipart(Vec<PreparedPart>),
    /// Relative to the collection's folder.
    File(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPart {
    pub name: String,
    pub value: crate::model::PartValue,
    pub content_type: Option<String>,
}

/// The request as it leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
    /// The secrets that went into any part of it.
    pub secrets: Vec<String>,
    /// The indexes into `headers` whose value holds a secret, or carries auth. A redirect to
    /// another origin drops them.
    pub secret_headers: Vec<usize>,
    /// The value of an API key that goes in the query.
    pub query_key: Option<String>,
    /// Whether the body holds a secret.
    pub secret_body: bool,
    pub timeout_ms: u64,
    pub follow_redirects: bool,
    pub max_redirects: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrepareError {
    #[error("No value for {}.", .0.join(", "))]
    Unresolved(Vec<String>),
    #[error("The values of the variables make the request too large.")]
    TooLarge,
    #[error("The URL is not valid: {0}")]
    Url(String),
    #[error("Kubiq does not send {0} authentication yet.")]
    Auth(String),
    #[error("{0}")]
    Header(String),
}

/// Expands the parts of one request, and keeps what was missing and which secrets went in.
struct Gather<'a> {
    scope: &'a Scope,
    secrets: Vec<String>,
    missing: Vec<String>,
    too_large: bool,
}

impl Gather<'_> {
    /// The text, and whether a secret went into it.
    fn expand(&mut self, text: &str) -> (String, bool) {
        let (node, too_large) = self.scope.walk(text);
        self.too_large |= too_large;
        if node.missing.is_empty() {
            union(&mut self.secrets, &node.secrets);
            (node.text, !node.secrets.is_empty())
        } else {
            union(&mut self.missing, &node.missing);
            (String::new(), false)
        }
    }
}

struct Header {
    name: String,
    value: String,
    secret: bool,
}

/// Headers that carry a credential whatever their value came from.
fn carries_auth(name: &str) -> bool {
    ["authorization", "proxy-authorization", "cookie"]
        .iter()
        .any(|h| name.eq_ignore_ascii_case(h))
}

fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn check_header(name: &str, value: &str) -> Result<(), PrepareError> {
    // The values stay out of the message: they can be secrets.
    if !is_token(name) {
        return Err(PrepareError::Header(
            "A header name has a character that HTTP does not allow.".to_string(),
        ));
    }
    if value.contains(['\r', '\n', '\0']) {
        return Err(PrepareError::Header(format!(
            "The value of the header {name} has a line break."
        )));
    }
    Ok(())
}

/// Percent-encodes every byte that is not a letter, a digit or in `keep`.
fn encode(text: &str, keep: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || keep.as_bytes().contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

const QUERY_KEEP: &str = "-._~!*'(),:@/?$;";
const PATH_KEEP: &str = "-._~!$&'()*+,;=:@";

fn has_scheme(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// The URL that leaves, and the userinfo that was in it.
fn build_url(
    request: &Request,
    api_key: Option<(&str, &str)>,
    gather: &mut Gather<'_>,
) -> Result<(String, Option<String>), PrepareError> {
    let encode_url = request.settings.encode_url.unwrap_or(true);
    let replaced = has_query_params(request);
    let template = if replaced {
        split_url(&request.url).0
    } else {
        &request.url
    };
    let (expanded, _) = gather.expand(template.trim());
    let (base, query) = split_url(&expanded);
    let mut base = if has_scheme(base) {
        base.to_string()
    } else {
        format!("http://{base}")
    };

    let authority = base.find("://").map_or(0, |i| i + 3);
    if let Some(slash) = base[authority..].find('/').map(|i| authority + i) {
        let mut segments = Vec::new();
        for segment in base[slash..].split('/') {
            let param = segment.strip_prefix(':').and_then(|name| {
                request
                    .params
                    .iter()
                    .find(|p| p.kind == ParamKind::Path && !p.pair.disabled && p.pair.name == name)
            });
            segments.push(match param {
                Some(param) => {
                    let (value, _) = gather.expand(&param.pair.value);
                    // `.` and `..` would walk out of the path, encoded or not.
                    if value == "." || value == ".." {
                        return Err(PrepareError::Url(format!(
                            "the path parameter {} cannot be a dot segment",
                            param.pair.name
                        )));
                    }
                    encode(&value, PATH_KEEP)
                }
                None => segment.to_string(),
            });
        }
        base.replace_range(slash.., &segments.join("/"));
    }

    let mut parts: Vec<String> = query
        .filter(|q| !q.is_empty())
        .map(str::to_string)
        .into_iter()
        .collect();
    let part = |name: &str, value: &str| {
        if encode_url {
            format!("{}={}", encode(name, QUERY_KEEP), encode(value, QUERY_KEEP))
        } else {
            format!("{name}={value}")
        }
    };
    for p in request
        .params
        .iter()
        .filter(|p| p.kind == ParamKind::Query && !p.pair.disabled)
    {
        let (name, _) = gather.expand(&p.pair.name);
        let (value, _) = gather.expand(&p.pair.value);
        if !name.is_empty() {
            parts.push(part(&name, &value));
        }
    }
    if let Some((key, value)) = api_key {
        parts.push(part(key, value));
    }

    if !gather.missing.is_empty() {
        return Ok((String::new(), None));
    }
    if !parts.is_empty() {
        base.push('?');
        base.push_str(&parts.join("&"));
    }
    // The message shows the template: the result can hold a secret.
    let bad = || PrepareError::Url(request.url.clone());
    let mut url = Url::parse(&base).map_err(|_| bad())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err(bad());
    }
    let mut userinfo = None;
    if !url.username().is_empty() || url.password().is_some() {
        userinfo = Some(format!(
            "{}:{}",
            percent_decode(url.username()),
            percent_decode(url.password().unwrap_or_default())
        ));
        let _ = url.set_username("");
        let _ = url.set_password(None);
    }
    Ok((url.to_string(), userinfo))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(Some(high)), Some(Some(low))) = (
                bytes.get(i + 1).map(|&b| hex(b)),
                bytes.get(i + 2).map(|&b| hex(b)),
            )
        {
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn basic(userinfo: &str) -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(userinfo)
    )
}

/// The request with its example laid over it, its defaults inherited and its variables replaced.
/// Headers and auth inherit from the nearest folder that has them, then the collection. The body's
/// type sets `Content-Type` when no header does.
pub fn prepare(
    request: &Request,
    folders: &[Defaults],
    collection: &Defaults,
    scope: &Scope,
) -> Result<Prepared, PrepareError> {
    let auth = std::iter::once(&request.auth)
        .chain(folders.iter().rev().map(|d| &d.auth))
        .chain(std::iter::once(&collection.auth))
        .find(|auth| **auth != Auth::Inherit)
        .unwrap_or(&Auth::None);
    if let Auth::Unsupported(kind) = auth {
        return Err(PrepareError::Auth(kind.clone()));
    }

    let mut gather = Gather {
        scope,
        secrets: Vec::new(),
        missing: Vec::new(),
        too_large: false,
    };

    // A later level replaces a name of an earlier one. A name can repeat within one level.
    let mut headers: Vec<Header> = Vec::new();
    let levels = std::iter::once(&collection.headers)
        .chain(folders.iter().map(|d| &d.headers))
        .chain(std::iter::once(&request.headers));
    for level in levels {
        let mut added = Vec::new();
        for pair in level.iter().filter(|p| !p.disabled) {
            let (name, a) = gather.expand(&pair.name);
            let (value, b) = gather.expand(&pair.value);
            if !name.is_empty() {
                added.push(Header {
                    secret: a || b || carries_auth(&name),
                    name,
                    value,
                });
            }
        }
        headers.retain(|h| !added.iter().any(|a| a.name.eq_ignore_ascii_case(&h.name)));
        headers.extend(added);
    }

    let mut auth_header = None;
    let mut api_key = None;
    match auth {
        Auth::Basic { username, password } => {
            let (user, _) = gather.expand(username);
            let (password, _) = gather.expand(password);
            auth_header = Some((
                "Authorization".to_string(),
                basic(&format!("{user}:{password}")),
            ));
        }
        Auth::Bearer { token } => {
            let (token, _) = gather.expand(token);
            let value = format!("Bearer {token}").trim_end().to_string();
            auth_header = Some(("Authorization".to_string(), value));
        }
        Auth::ApiKey { key, value, place } => {
            let (key, _) = gather.expand(key);
            let (value, _) = gather.expand(value);
            if !key.is_empty() {
                match place {
                    KeyPlace::Header => auth_header = Some((key, value)),
                    KeyPlace::Query => api_key = Some((key, value)),
                }
            }
        }
        Auth::Inherit | Auth::None | Auth::Unsupported(_) => {}
    }

    let mut defaults = folders
        .iter()
        .rev()
        .map(|d| &d.settings)
        .chain(std::iter::once(&collection.settings));
    let mut settings = request.settings.clone();
    for d in &mut defaults {
        settings.timeout_ms = settings.timeout_ms.or(d.timeout_ms);
        settings.follow_redirects = settings.follow_redirects.or(d.follow_redirects);
        settings.max_redirects = settings.max_redirects.or(d.max_redirects);
        settings.encode_url = settings.encode_url.or(d.encode_url);
    }
    let merged = Request {
        settings: settings.clone(),
        ..request.clone()
    };
    let (url, userinfo) = build_url(
        &merged,
        api_key.as_ref().map(|(k, v)| (k.as_str(), v.as_str())),
        &mut gather,
    )?;

    if let Some((name, value)) = auth_header {
        headers.retain(|h| !h.name.eq_ignore_ascii_case(&name));
        headers.push(Header {
            name,
            value,
            secret: true,
        });
    } else if let Some(userinfo) = userinfo
        && !headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    {
        headers.push(Header {
            name: "Authorization".to_string(),
            value: basic(&userinfo),
            secret: true,
        });
    }

    let mut secret_body = false;
    let mut expand_body = |gather: &mut Gather<'_>, text: &str| {
        let (text, secret) = gather.expand(text);
        secret_body |= secret;
        text
    };
    let mut content_type = None;
    let body = match &request.body {
        Body::None => PreparedBody::Empty,
        Body::Raw { kind, text } => {
            content_type = Some(
                match kind {
                    RawKind::Json => "application/json",
                    RawKind::Text => "text/plain",
                    RawKind::Xml => "application/xml",
                    RawKind::Sparql => "application/sparql-query",
                }
                .to_string(),
            );
            PreparedBody::Text(expand_body(&mut gather, text))
        }
        Body::Form(pairs) => {
            content_type = Some("application/x-www-form-urlencoded".to_string());
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            for pair in pairs.iter().filter(|p| !p.disabled) {
                let name = expand_body(&mut gather, &pair.name);
                let value = expand_body(&mut gather, &pair.value);
                form.append_pair(&name, &value);
            }
            PreparedBody::Text(form.finish())
        }
        Body::Multipart(parts) => {
            let mut out = Vec::new();
            for part in parts.iter().filter(|p| !p.disabled) {
                let name = expand_body(&mut gather, &part.name);
                let value = match &part.value {
                    PartValue::Text(text) => PartValue::Text(expand_body(&mut gather, text)),
                    PartValue::Files(files) => PartValue::Files(
                        files.iter().map(|f| expand_body(&mut gather, f)).collect(),
                    ),
                };
                let content_type = part
                    .content_type
                    .as_deref()
                    .map(|t| expand_body(&mut gather, t));
                out.push(PreparedPart {
                    name,
                    value,
                    content_type,
                });
            }
            PreparedBody::Multipart(out)
        }
        Body::File {
            path,
            content_type: kind,
        } => {
            let kind = expand_body(&mut gather, kind);
            content_type = Some(if kind.is_empty() {
                "application/octet-stream".to_string()
            } else {
                kind
            });
            PreparedBody::File(expand_body(&mut gather, path))
        }
    };

    if gather.too_large {
        return Err(PrepareError::TooLarge);
    }
    if !gather.missing.is_empty() {
        return Err(PrepareError::Unresolved(gather.missing));
    }
    if let Some(value) = content_type
        && !headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("content-type"))
    {
        headers.push(Header {
            name: "Content-Type".to_string(),
            value,
            secret: false,
        });
    }
    for h in &headers {
        check_header(&h.name, &h.value)?;
    }
    let method = request.method.trim().to_ascii_uppercase();
    let method = if method.is_empty() {
        "GET".to_string()
    } else {
        method
    };
    if !is_token(&method) {
        return Err(PrepareError::Header(
            "The method has a character that HTTP does not allow.".to_string(),
        ));
    }

    Ok(Prepared {
        method,
        url,
        secret_headers: headers
            .iter()
            .enumerate()
            .filter(|(_, h)| h.secret)
            .map(|(i, _)| i)
            .collect(),
        headers: headers.into_iter().map(|h| (h.name, h.value)).collect(),
        body,
        secrets: gather.secrets,
        query_key: api_key.map(|(_, value)| value),
        secret_body,
        timeout_ms: settings.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
        follow_redirects: settings.follow_redirects.unwrap_or(true),
        max_redirects: settings.max_redirects.unwrap_or(DEFAULT_MAX_REDIRECTS),
    })
}

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_MAX_REDIRECTS: u32 = 5;

/// `https://host:8443`: the scheme, the host and the port when it is not the scheme's own.
pub fn origin(url: &str) -> Option<String> {
    let url = Url::parse(url.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str().filter(|h| !h.is_empty())?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}
