//! OpenCollection YAML into the model.
//!
//! Reading is lenient: a wrong or unknown field is skipped, because a real file has them and the
//! text is what is kept. Only text that is no YAML mapping is an error.

use serde_yaml::{Mapping, Value};

use crate::model::{
    Auth, Body, Defaults, Environment, Example, Group, ItemKind, KeyPlace, Pair, Param, ParamKind,
    Part, PartValue, RawKind, Request, SavedResponse, Settings, Variable,
};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ReadError {
    pub message: String,
    /// 1-based, when the parser knows it.
    pub line: Option<usize>,
}

/// The kind, the name and the order of an item file, for a tree. Cheaper than [`request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub kind: ItemKind,
    pub name: String,
    pub seq: Option<i64>,
    /// The method, upper case, for an HTTP item.
    pub method: Option<String>,
}

pub fn head(text: &str) -> Result<Head, ReadError> {
    let doc = document(text)?;
    let info = map_at(&doc, "info");
    let kind = info
        .and_then(|info| info.get("type"))
        .or_else(|| doc.get("type"))
        .map(string);
    let kind = match kind.as_deref() {
        Some("http") => ItemKind::Http,
        Some("folder") => ItemKind::Folder,
        None if doc.contains_key("http") => ItemKind::Http,
        _ => ItemKind::Other,
    };
    Ok(Head {
        kind,
        name: info.map(|info| field(info, "name")).unwrap_or_default(),
        seq: info.and_then(|info| info.get("seq")).and_then(integer),
        method: (kind == ItemKind::Http)
            .then(|| method(map_at(&doc, "http").and_then(|http| http.get("method")))),
    })
}

pub fn request(text: &str) -> Result<Request, ReadError> {
    let doc = document(text)?;
    let empty = Mapping::new();
    let info = map_at(&doc, "info").unwrap_or(&empty);
    let http = map_at(&doc, "http").unwrap_or(&empty);
    let runtime = map_at(&doc, "runtime").unwrap_or(&empty);
    let settings_map = map_at(&doc, "settings").unwrap_or(&empty);
    let mut notes = Vec::new();

    if runtime.get("scripts").is_some_and(filled) {
        notes.push("This request has a script. Kubiq does not run it.".to_string());
    }
    if runtime.get("assertions").is_some_and(filled) {
        notes.push("This request has assertions. Kubiq does not check them.".to_string());
    }
    let before = runtime
        .get("actions")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .any(|action| action.get("phase").and_then(Value::as_str) == Some("before-request"));
    if before {
        notes.push(
            "This request has an action that runs before the send. Kubiq does not run it."
                .to_string(),
        );
    }
    if settings_map
        .get("httpVersion")
        .map(string)
        .is_some_and(|v| v.starts_with('2'))
    {
        notes.push("This request asks for HTTP/2. Kubiq sends it with HTTP/1.1.".to_string());
    }

    // An early preview of the format kept the auth under `runtime`.
    let auth = match http.get("auth").or_else(|| runtime.get("auth")) {
        // Bruno reads a request with no auth as "no auth".
        None | Some(Value::Null) => Auth::None,
        Some(value) => auth(value),
    };
    if let Auth::Unsupported(kind) = &auth {
        notes.push(format!("Kubiq does not send {kind} authentication yet."));
    }

    let body = match http.get("body") {
        Some(value) => body(value).unwrap_or_else(|| {
            notes.push("Kubiq cannot send this body.".to_string());
            Body::None
        }),
        None => Body::None,
    };

    let examples = doc
        .get("examples")
        .and_then(Value::as_sequence)
        .map(|list| list.iter().map(example).collect())
        .unwrap_or_default();

    Ok(Request {
        name: field(info, "name"),
        seq: info.get("seq").and_then(integer),
        method: method(http.get("method")),
        url: field(http, "url"),
        headers: pairs(http.get("headers")),
        params: params(http.get("params")),
        body,
        auth,
        variables: variables(runtime.get("variables")),
        settings: settings(settings_map),
        examples,
        docs: doc.get("docs").map(description).unwrap_or_default(),
        notes,
    })
}

/// `opencollection.yml` and `folder.yml`.
pub fn group(text: &str) -> Result<Group, ReadError> {
    let doc = document(text)?;
    let empty = Mapping::new();
    let info = map_at(&doc, "info").unwrap_or(&empty);
    let request = map_at(&doc, "request").unwrap_or(&empty);
    Ok(Group {
        name: field(info, "name"),
        seq: info.get("seq").and_then(integer),
        defaults: Defaults {
            headers: pairs(request.get("headers")),
            auth: match request.get("auth") {
                None | Some(Value::Null) => Auth::Inherit,
                Some(value) => auth(value),
            },
            variables: variables(request.get("variables")),
            settings: map_at(request, "settings")
                .or_else(|| map_at(&doc, "settings"))
                .map(settings)
                .unwrap_or_default(),
        },
        docs: doc.get("docs").map(description).unwrap_or_default(),
    })
}

pub fn environment(text: &str) -> Result<Environment, ReadError> {
    let doc = document(text)?;
    Ok(Environment {
        name: field(&doc, "name"),
        extends: doc.get("extends").map(string).filter(|s| !s.is_empty()),
        variables: variables(doc.get("variables")),
    })
}

/// The file as its top mapping.
pub(crate) fn document(text: &str) -> Result<Mapping, ReadError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match serde_yaml::from_str::<Value>(text) {
        Ok(Value::Mapping(map)) => Ok(map),
        Ok(_) => Err(ReadError {
            message: "The file is not a YAML mapping.".to_string(),
            line: None,
        }),
        Err(error) => Err(ReadError {
            message: error.to_string(),
            line: error.location().map(|at| at.line()),
        }),
    }
}

fn map_at<'a>(map: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    map.get(key).and_then(Value::as_mapping)
}

/// A scalar as text. A typed value gives its data, a variant list its selected value.
pub(crate) fn string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Sequence(list) => selected(list)
            .and_then(|item| item.get("value"))
            .map(string)
            .unwrap_or_default(),
        Value::Mapping(map) => map
            .get("data")
            .or_else(|| map.get("content"))
            .map(string)
            .unwrap_or_default(),
        Value::Tagged(tagged) => string(&tagged.value),
    }
}

/// The entry marked `selected`, else the first one.
pub(crate) fn selected(list: &[Value]) -> Option<&Value> {
    list.iter()
        .find(|item| item.get("selected").and_then(Value::as_bool) == Some(true))
        .or_else(|| list.first())
}

fn field(map: &Mapping, key: &str) -> String {
    map.get(key).map(string).unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
}

fn filled(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Sequence(list) => !list.is_empty(),
        Value::Mapping(map) => !map.is_empty(),
        Value::String(s) => !s.trim().is_empty(),
        _ => true,
    }
}

fn description(value: &Value) -> String {
    string(value)
}

fn method(value: Option<&Value>) -> String {
    let method = value.map(string).unwrap_or_default();
    if method.is_empty() {
        "GET".to_string()
    } else {
        method.to_ascii_uppercase()
    }
}

fn entries(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter(|item| item.is_mapping())
}

pub(crate) fn pair(item: &Value) -> Pair {
    Pair {
        name: item.get("name").map(string).unwrap_or_default(),
        value: item.get("value").map(string).unwrap_or_default(),
        disabled: flag(item, "disabled"),
    }
}

fn pairs(value: Option<&Value>) -> Vec<Pair> {
    entries(value).map(pair).collect()
}

pub(crate) fn param_kind(item: &Value) -> ParamKind {
    match item.get("type").and_then(Value::as_str) {
        Some("path") => ParamKind::Path,
        _ => ParamKind::Query,
    }
}

fn params(value: Option<&Value>) -> Vec<Param> {
    entries(value)
        .map(|item| Param {
            kind: param_kind(item),
            pair: pair(item),
        })
        .collect()
}

/// `None` for a body Kubiq cannot send.
pub(crate) fn body(value: &Value) -> Option<Body> {
    let value = match value {
        Value::Null => return Some(Body::None),
        // A list of titled variants.
        Value::Sequence(list) => match selected(list).and_then(|item| item.get("body")) {
            Some(body) => body,
            None => return Some(Body::None),
        },
        other => other,
    };
    let kind = value.get("type").map(string).unwrap_or_default();
    let data = value.get("data");
    let raw = |kind| {
        Some(Body::Raw {
            kind,
            text: data.map(string).unwrap_or_default(),
        })
    };
    match kind.as_str() {
        "json" => raw(RawKind::Json),
        "text" => raw(RawKind::Text),
        "xml" => raw(RawKind::Xml),
        "sparql" => raw(RawKind::Sparql),
        "form-urlencoded" => Some(Body::Form(pairs(data))),
        "multipart-form" => Some(Body::Multipart(entries(data).map(part).collect())),
        "file" => {
            let file = data
                .and_then(Value::as_sequence)
                .and_then(|list| selected(list));
            Some(match file {
                Some(file) => Body::File {
                    path: file.get("filePath").map(string).unwrap_or_default(),
                    content_type: file.get("contentType").map(string).unwrap_or_default(),
                },
                None => Body::None,
            })
        }
        "none" => Some(Body::None),
        _ => None,
    }
}

pub(crate) fn part(item: &Value) -> Part {
    let value = item.get("value");
    let value = if item.get("type").and_then(Value::as_str) == Some("file") {
        PartValue::Files(match value {
            Some(Value::Sequence(list)) => list.iter().map(string).collect(),
            Some(other) => Some(string(other))
                .filter(|s| !s.is_empty())
                .into_iter()
                .collect(),
            None => Vec::new(),
        })
    } else {
        PartValue::Text(value.map(string).unwrap_or_default())
    };
    Part {
        name: item.get("name").map(string).unwrap_or_default(),
        value,
        content_type: item
            .get("contentType")
            .map(string)
            .filter(|s| !s.is_empty()),
        disabled: flag(item, "disabled"),
    }
}

pub(crate) fn auth(value: &Value) -> Auth {
    let map = match value {
        Value::String(s) if s == "inherit" => return Auth::Inherit,
        Value::String(s) if s == "none" => return Auth::None,
        Value::String(s) => return Auth::Unsupported(s.clone()),
        Value::Mapping(map) => map,
        _ => return Auth::None,
    };
    match field(map, "type").as_str() {
        "inherit" => Auth::Inherit,
        "none" | "" => Auth::None,
        "basic" => Auth::Basic {
            username: field(map, "username"),
            password: field(map, "password"),
        },
        "bearer" => Auth::Bearer {
            token: field(map, "token"),
        },
        "apikey" => Auth::ApiKey {
            key: field(map, "key"),
            value: field(map, "value"),
            place: if field(map, "placement") == "query" {
                KeyPlace::Query
            } else {
                KeyPlace::Header
            },
        },
        other => Auth::Unsupported(other.to_string()),
    }
}

pub(crate) fn variable(item: &Value) -> Variable {
    let secret = flag(item, "secret");
    Variable {
        name: item.get("name").map(string).unwrap_or_default(),
        // A secret never has a value, even when a hand wrote one.
        value: if secret {
            String::new()
        } else {
            item.get("value").map(string).unwrap_or_default()
        },
        secret,
        disabled: flag(item, "disabled"),
    }
}

fn variables(value: Option<&Value>) -> Vec<Variable> {
    entries(value).map(variable).collect()
}

fn settings(map: &Mapping) -> Settings {
    let number = |key: &str| map.get(key).and_then(Value::as_u64);
    let boolean = |key: &str| map.get(key).and_then(Value::as_bool);
    Settings {
        // Bruno writes 0 for "no timeout of its own".
        timeout_ms: number("timeout").filter(|ms| *ms > 0),
        follow_redirects: boolean("followRedirects"),
        max_redirects: number("maxRedirects").map(|n| n.min(u32::MAX as u64) as u32),
        encode_url: boolean("encodeUrl"),
    }
}

fn example(value: &Value) -> Example {
    let name = value.get("name").map(string).unwrap_or_default();
    let request = value.get("request").and_then(Value::as_mapping);
    let get = |key: &str| request.and_then(|request| request.get(key));
    Example {
        name: if name.is_empty() {
            "Untitled Example".to_string()
        } else {
            name
        },
        method: get("method").map(|v| method(Some(v))),
        url: get("url").map(string),
        headers: get("headers").map(|v| pairs(Some(v))),
        params: get("params").map(|v| params(Some(v))),
        body: get("body").and_then(body),
        response: value
            .get("response")
            .and_then(Value::as_mapping)
            .map(response),
    }
}

fn response(map: &Mapping) -> SavedResponse {
    let body = map.get("body");
    let data = body.and_then(|body| body.get("data"));
    SavedResponse {
        status: map
            .get("status")
            .and_then(integer)
            .and_then(|status| u16::try_from(status).ok()),
        status_text: field(map, "statusText"),
        headers: pairs(map.get("headers")),
        body_type: body
            .and_then(|body| body.get("type"))
            .map(string)
            .unwrap_or_default(),
        body: match data {
            Some(value @ (Value::Mapping(_) | Value::Sequence(_))) => {
                serde_json::to_string_pretty(value).unwrap_or_default()
            }
            Some(value) => string(value),
            None => String::new(),
        },
    }
}
