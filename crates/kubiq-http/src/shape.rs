//! The model as YAML values, in the key order Bruno writes. An existing value is updated in place,
//! so a key Kubiq does not know stays with the thing it belongs to.

use serde_yaml::{Mapping, Value};

use crate::model::{
    Auth, Body, Example, KeyPlace, Pair, Param, ParamKind, Part, PartValue, RawKind, Request,
    SavedResponse, Settings, Variable,
};
use crate::read;

pub(crate) const TOP: &[&str] = &[
    "opencollection",
    "info",
    "http",
    "runtime",
    "settings",
    "examples",
    "docs",
];
pub(crate) const HTTP: &[&str] = &["method", "url", "headers", "params", "body", "auth"];
const INFO: &[&str] = &["name", "description", "type", "seq", "tags"];
const PAIR: &[&str] = &["name", "value", "type", "description", "disabled"];
const PART: &[&str] = &[
    "name",
    "type",
    "value",
    "contentType",
    "description",
    "disabled",
];
const VARIABLE: &[&str] = &["secret", "name", "value", "description", "disabled"];
pub(crate) const ENVIRONMENT: &[&str] = &["name", "extends", "color", "variables"];
pub(crate) const EXAMPLE: &[&str] = &["name", "description", "request", "response"];
pub(crate) const EXAMPLE_REQUEST: &[&str] = &["url", "method", "headers", "params", "body"];

pub(crate) fn text(value: impl Into<String>) -> Value {
    Value::String(value.into())
}

/// Set a key. A new key goes where `order` puts it.
pub(crate) fn set(map: &mut Mapping, key: &str, value: Value, order: &[&str]) {
    if let Some(slot) = map.get_mut(key) {
        *slot = value;
        return;
    }
    let rank = |k: &Value| k.as_str().and_then(|k| order.iter().position(|o| *o == k));
    let mine = order.iter().position(|o| *o == key).unwrap_or(order.len());
    let entries: Vec<(Value, Value)> = std::mem::take(map).into_iter().collect();
    let at = entries
        .iter()
        .rposition(|(k, _)| rank(k).is_some_and(|r| r < mine))
        .map(|at| at + 1)
        .or_else(|| {
            entries
                .iter()
                .position(|(k, _)| rank(k).is_some_and(|r| r > mine))
        })
        .unwrap_or(entries.len());
    let mut new = Some((text(key), value));
    for (i, (k, v)) in entries.into_iter().enumerate() {
        if i == at
            && let Some((k, v)) = new.take()
        {
            map.insert(k, v);
        }
        map.insert(k, v);
    }
    if let Some((k, v)) = new {
        map.insert(k, v);
    }
}

pub(crate) fn remove(map: &mut Mapping, key: &str) {
    map.shift_remove(key);
}

pub(crate) fn set_or_remove(map: &mut Mapping, key: &str, value: Option<Value>, order: &[&str]) {
    match value {
        Some(value) => set(map, key, value, order),
        None => remove(map, key),
    }
}

/// The mapping under `key`, made when it is missing or is something else.
pub(crate) fn child<'a>(map: &'a mut Mapping, key: &str, order: &[&str]) -> &'a mut Mapping {
    if !map.get(key).is_some_and(Value::is_mapping) {
        set(map, key, Value::Mapping(Mapping::new()), order);
    }
    match map.get_mut(key) {
        Some(Value::Mapping(map)) => map,
        _ => unreachable!("the key was just set to a mapping"),
    }
}

/// Write a text, keeping the old node when it already reads as that text.
fn set_text(map: &mut Mapping, key: &str, value: &str, order: &[&str]) {
    match map.get_mut(key) {
        Some(old) if read::string(old) == value => {}
        // A typed value keeps its type, a variant list its variants.
        Some(Value::Mapping(typed)) if typed.contains_key("data") => {
            set(typed, "data", text(value), &[]);
        }
        Some(Value::Sequence(list)) if !list.is_empty() => {
            let at = list
                .iter()
                .position(|v| v.get("selected").and_then(Value::as_bool) == Some(true))
                .unwrap_or(0);
            if let Value::Mapping(variant) = &mut list[at] {
                set_text(variant, "value", value, &["title", "selected", "value"]);
            } else {
                // A plain list, as the paths of a file part.
                set(map, key, text(value), order);
            }
        }
        _ => set(map, key, text(value), order),
    }
}

fn set_flag(map: &mut Mapping, key: &str, on: bool, order: &[&str]) {
    let was = map.get(key).and_then(Value::as_bool).unwrap_or(false);
    if on && !was {
        set(map, key, Value::Bool(true), order);
    } else if !on && was {
        remove(map, key);
    }
}

/// The new list, each entry built on the old entry of the same identity. When one entry has no old
/// one and the count is the same, it is the renamed entry of that place. An old item that is no
/// mapping is not shown to the person, so it stays after the entry it followed.
fn merge<T>(
    old: Option<&Value>,
    new: &[T],
    same: impl Fn(&Value, &T) -> bool,
    write: impl Fn(&mut Mapping, &T),
) -> Value {
    let old = old
        .and_then(Value::as_sequence)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // The indexes into `old` of the entries that no new one has taken.
    let entries: Vec<usize> = (0..old.len()).filter(|&at| old[at].is_mapping()).collect();
    let mut free = entries.clone();
    let mut from: Vec<Option<usize>> = new
        .iter()
        .map(|item| {
            let found = free.iter().position(|&at| same(&old[at], item))?;
            Some(free.remove(found))
        })
        .collect();
    if let [renamed] = free[..]
        && entries.len() == new.len()
        && let Some(place) = from.iter().position(Option::is_none)
        && entries[place] == renamed
    {
        from[place] = Some(renamed);
    }

    let mut out: Vec<(Option<usize>, Value)> = Vec::new();
    for (item, from) in new.iter().zip(from) {
        let mut map = from
            .and_then(|at| old[at].as_mapping())
            .cloned()
            .unwrap_or_default();
        write(&mut map, item);
        out.push((from, Value::Mapping(map)));
    }
    for (at, item) in old.iter().enumerate().filter(|(_, v)| !v.is_mapping()) {
        let place = out
            .iter()
            .rposition(|(from, _)| from.is_some_and(|from| from < at))
            .map_or(0, |before| before + 1);
        out.insert(place, (Some(at), item.clone()));
    }
    Value::Sequence(out.into_iter().map(|(_, value)| value).collect())
}

/// `None` for an empty list: its key goes.
pub(crate) fn filled(list: Value) -> Option<Value> {
    Some(list).filter(|list| list.as_sequence().is_some_and(|list| !list.is_empty()))
}

pub(crate) fn pairs(old: Option<&Value>, new: &[Pair]) -> Value {
    merge(
        old,
        new,
        |v, p| read::pair(v).name == p.name,
        |map, p| {
            set_text(map, "name", &p.name, PAIR);
            set_text(map, "value", &p.value, PAIR);
            set_flag(map, "disabled", p.disabled, PAIR);
        },
    )
}

pub(crate) fn params(old: Option<&Value>, new: &[Param]) -> Value {
    merge(
        old,
        new,
        |v, p| read::pair(v).name == p.pair.name && read::param_kind(v) == p.kind,
        |map, p| {
            set_text(map, "name", &p.pair.name, PAIR);
            set_text(map, "value", &p.pair.value, PAIR);
            let kind = match p.kind {
                ParamKind::Query => "query",
                ParamKind::Path => "path",
            };
            set_text(map, "type", kind, PAIR);
            set_flag(map, "disabled", p.pair.disabled, PAIR);
        },
    )
}

fn parts(old: Option<&Value>, new: &[Part]) -> Value {
    merge(
        old,
        new,
        |v, p| read::part(v).name == p.name,
        |map, p| {
            set_text(map, "name", &p.name, PART);
            match &p.value {
                PartValue::Text(value) => {
                    set_text(map, "type", "text", PART);
                    set_text(map, "value", value, PART);
                }
                PartValue::Files(files) => {
                    set_text(map, "type", "file", PART);
                    let list = files.iter().map(|f| text(f.clone())).collect();
                    set(map, "value", Value::Sequence(list), PART);
                }
            }
            match &p.content_type {
                Some(kind) => set_text(map, "contentType", kind, PART),
                None => remove(map, "contentType"),
            }
            set_flag(map, "disabled", p.disabled, PART);
        },
    )
}

/// `None` for no body. `old` is the body node the file has now.
pub(crate) fn body(old: Option<&Value>, new: &Body) -> Option<Value> {
    // In a list of titled variants only the selected one changes.
    if let Some(Value::Sequence(variants)) = old {
        let mut variants = variants.clone();
        let at = variants
            .iter()
            .position(|v| v.get("selected").and_then(Value::as_bool) == Some(true))
            .unwrap_or(0);
        if let Some(Value::Mapping(variant)) = variants.get_mut(at) {
            let value = example_body(variant.get("body"), new);
            set(variant, "body", value, &["title", "selected", "body"]);
            return Some(Value::Sequence(variants));
        }
    }
    if *new == Body::None {
        return None;
    }
    let kind = match new {
        Body::Raw { kind, .. } => match kind {
            RawKind::Json => "json",
            RawKind::Text => "text",
            RawKind::Xml => "xml",
            RawKind::Sparql => "sparql",
        },
        Body::Form(_) => "form-urlencoded",
        Body::Multipart(_) => "multipart-form",
        Body::File { .. } => "file",
        Body::None => unreachable!("handled above"),
    };
    let old = old.and_then(Value::as_mapping);
    let same = old.and_then(|m| m.get("type")).and_then(Value::as_str) == Some(kind);
    let mut map = old.filter(|_| same).cloned().unwrap_or_default();
    const BODY: &[&str] = &["type", "data"];
    set_text(&mut map, "type", kind, BODY);
    match new {
        Body::Raw { text, .. } => set_text(&mut map, "data", text, BODY),
        Body::Form(list) => {
            let data = pairs(map.get("data"), list);
            set(&mut map, "data", data, BODY);
        }
        Body::Multipart(list) => {
            let data = parts(map.get("data"), list);
            set(&mut map, "data", data, BODY);
        }
        Body::File { path, content_type } => {
            let mut files = map
                .get("data")
                .and_then(Value::as_sequence)
                .cloned()
                .unwrap_or_default();
            let at = files
                .iter()
                .position(|v| v.get("selected").and_then(Value::as_bool) == Some(true))
                .unwrap_or(0);
            if files.is_empty() {
                files.push(Value::Mapping(Mapping::new()));
            }
            if let Some(Value::Mapping(file)) = files.get_mut(at) {
                const FILE: &[&str] = &["filePath", "contentType", "selected", "description"];
                set_text(file, "filePath", path, FILE);
                set_text(file, "contentType", content_type, FILE);
                set(file, "selected", Value::Bool(true), FILE);
            }
            set(&mut map, "data", Value::Sequence(files), BODY);
        }
        Body::None => {}
    }
    Some(Value::Mapping(map))
}

/// The body of an example, where a missing key means "the request's body", or of a titled variant.
pub(crate) fn example_body(old: Option<&Value>, new: &Body) -> Value {
    body(old, new).unwrap_or_else(|| {
        let mut map = Mapping::new();
        map.insert(text("type"), text("none"));
        Value::Mapping(map)
    })
}

/// `None` for no auth, which Bruno writes as no key.
pub(crate) fn auth(old: Option<&Value>, new: &Auth) -> Option<Value> {
    const AUTH: &[&str] = &["type", "username", "password", "token", "key", "value"];
    if let Some(old) = old
        && read::auth(old) == *new
    {
        return Some(old.clone());
    }
    let kind = match new {
        Auth::None => return None,
        Auth::Inherit => return Some(text("inherit")),
        Auth::Basic { .. } => "basic",
        Auth::Bearer { .. } => "bearer",
        Auth::ApiKey { .. } => "apikey",
        Auth::Unsupported(kind) => kind,
    };
    let old = old.and_then(Value::as_mapping);
    let same = old.and_then(|m| m.get("type")).and_then(Value::as_str) == Some(kind);
    let mut map = old.filter(|_| same).cloned().unwrap_or_default();
    set_text(&mut map, "type", kind, AUTH);
    match new {
        Auth::Basic { username, password } => {
            set_text(&mut map, "username", username, AUTH);
            set_text(&mut map, "password", password, AUTH);
        }
        Auth::Bearer { token } => set_text(&mut map, "token", token, AUTH),
        Auth::ApiKey { key, value, place } => {
            set_text(&mut map, "key", key, AUTH);
            set_text(&mut map, "value", value, AUTH);
            let place = match place {
                KeyPlace::Header => "header",
                KeyPlace::Query => "query",
            };
            set_text(
                &mut map,
                "placement",
                place,
                &["type", "key", "value", "placement"],
            );
        }
        _ => {}
    }
    Some(Value::Mapping(map))
}

pub(crate) fn variables(old: Option<&Value>, new: &[Variable]) -> Value {
    merge(
        old,
        new,
        |v, p| read::variable(v).name == p.name,
        |map, p| {
            let was_secret = map.get("secret").and_then(Value::as_bool).unwrap_or(false);
            if p.secret {
                if !was_secret {
                    set(map, "secret", Value::Bool(true), VARIABLE);
                }
                remove(map, "value");
                set_text(map, "name", &p.name, VARIABLE);
            } else {
                if was_secret {
                    remove(map, "secret");
                    remove(map, "type");
                }
                set_text(map, "name", &p.name, VARIABLE);
                set_text(map, "value", &p.value, VARIABLE);
            }
            set_flag(map, "disabled", p.disabled, VARIABLE);
        },
    )
}

pub(crate) fn response(new: &SavedResponse) -> Value {
    let mut map = Mapping::new();
    if let Some(status) = new.status {
        map.insert(text("status"), Value::Number(status.into()));
    }
    if !new.status_text.is_empty() {
        map.insert(text("statusText"), text(new.status_text.clone()));
    }
    if !new.headers.is_empty() {
        map.insert(text("headers"), pairs(None, &new.headers));
    }
    if !new.body_type.is_empty() || !new.body.is_empty() {
        let mut body = Mapping::new();
        let kind = if new.body_type.is_empty() {
            "text"
        } else {
            &new.body_type
        };
        body.insert(text("type"), text(kind));
        body.insert(text("data"), text(new.body.clone()));
        map.insert(text("body"), Value::Mapping(body));
    }
    Value::Mapping(map)
}

pub(crate) fn example(new: &Example) -> Value {
    let mut request = Mapping::new();
    if let Some(url) = &new.url {
        request.insert(text("url"), text(url.clone()));
    }
    if let Some(method) = &new.method {
        request.insert(text("method"), text(method.to_ascii_uppercase()));
    }
    if let Some(headers) = &new.headers {
        request.insert(text("headers"), pairs(None, headers));
    }
    if let Some(list) = &new.params {
        request.insert(text("params"), params(None, list));
    }
    if let Some(body) = &new.body {
        request.insert(text("body"), example_body(None, body));
    }
    let mut map = Mapping::new();
    map.insert(text("name"), text(new.name.clone()));
    if !request.is_empty() {
        map.insert(text("request"), Value::Mapping(request));
    }
    if let Some(saved) = &new.response {
        map.insert(text("response"), response(saved));
    }
    Value::Mapping(map)
}

fn settings(new: &Settings) -> Mapping {
    let mut map = Mapping::new();
    if let Some(on) = new.encode_url {
        map.insert(text("encodeUrl"), Value::Bool(on));
    }
    if let Some(ms) = new.timeout_ms {
        map.insert(text("timeout"), Value::Number(ms.into()));
    }
    if let Some(on) = new.follow_redirects {
        map.insert(text("followRedirects"), Value::Bool(on));
    }
    if let Some(max) = new.max_redirects {
        map.insert(text("maxRedirects"), Value::Number(max.into()));
    }
    map
}

pub(crate) fn info(name: &str, kind: Option<&str>, seq: Option<i64>) -> Value {
    let mut map = Mapping::new();
    set(&mut map, "name", text(name), INFO);
    if let Some(kind) = kind {
        set(&mut map, "type", text(kind), INFO);
    }
    if let Some(seq) = seq {
        set(&mut map, "seq", Value::Number(seq.into()), INFO);
    }
    Value::Mapping(map)
}

pub(crate) fn request(new: &Request) -> Mapping {
    let mut http = Mapping::new();
    http.insert(text("method"), text(new.method.to_ascii_uppercase()));
    http.insert(text("url"), text(new.url.clone()));
    if !new.headers.is_empty() {
        http.insert(text("headers"), pairs(None, &new.headers));
    }
    if !new.params.is_empty() {
        http.insert(text("params"), params(None, &new.params));
    }
    if let Some(value) = body(None, &new.body) {
        http.insert(text("body"), value);
    }
    if let Some(value) = auth(None, &new.auth) {
        http.insert(text("auth"), value);
    }

    let mut out = Mapping::new();
    out.insert(text("info"), info(&new.name, Some("http"), new.seq));
    out.insert(text("http"), Value::Mapping(http));
    if !new.variables.is_empty() {
        let mut runtime = Mapping::new();
        runtime.insert(text("variables"), variables(None, &new.variables));
        out.insert(text("runtime"), Value::Mapping(runtime));
    }
    let settings = settings(&new.settings);
    if !settings.is_empty() {
        out.insert(text("settings"), Value::Mapping(settings));
    }
    if !new.examples.is_empty() {
        let list = new.examples.iter().map(example).collect();
        out.insert(text("examples"), Value::Sequence(list));
    }
    if !new.docs.is_empty() {
        out.insert(text("docs"), text(new.docs.clone()));
    }
    out
}
