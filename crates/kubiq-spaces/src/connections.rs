//! `connections`: requests with a connection of the user, without its credential.
//!
//! This file checks what the manifest, the answers of the user and the call say. The application
//! joins the path to the address of the connection, adds the credential and sends the request.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::grants::connection_key;
use crate::manifest::{self, Access, arg_pattern};
use crate::picks::Kind;
use crate::powers::{self, CallError, Code, Env, text};
use crate::services;
use crate::workbench::Fake;

pub const PATH_CAP: usize = 8 << 10;

/// A connection, as a space sees it. No field holds a credential.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Connection {
    pub id: String,
    pub provider: String,
    pub label: String,
    pub account: String,
    /// The address of a self-hosted service.
    pub instance: Option<String>,
}

/// A request that passed the checks of this file.
pub struct Outgoing {
    pub method: String,
    /// It starts with one `/` and holds no dot segment in any form. The application must still check
    /// that the joined address has the origin and the base path of the connection.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// For the whole call, with its redirects and the read of the answer.
    pub timeout: Duration,
    /// `paths` of the manifest. Empty allows each path.
    paths: Vec<regex::Regex>,
}

impl Outgoing {
    /// `paths` are anchored expressions, as in the manifest.
    pub fn new(
        method: impl Into<String>,
        path: impl Into<String>,
        headers: Vec<(String, String)>,
        body: Option<String>,
        timeout: Duration,
        paths: &[String],
    ) -> Result<Outgoing, CallError> {
        // The manifest was checked, so one that does not read is a fault. It allows nothing.
        let paths: Result<Vec<_>, _> = paths.iter().map(|re| arg_pattern(re)).collect();
        let paths = paths.map_err(|e| CallError::fail(format!("connections: {e}")))?;
        Ok(Outgoing {
            method: method.into(),
            path: path.into(),
            headers,
            body,
            timeout,
            paths,
        })
    }

    /// May the request go on to this path after a redirect? It is under the API, as `path` is.
    ///
    /// A server can read a path as it is written or decoded, and nobody knows which. So one
    /// expression must match every form of it.
    pub fn allows(&self, path: &str) -> bool {
        let forms = forms(path.split('?').next().unwrap_or_default());
        let fits = |re: &regex::Regex| forms.iter().flatten().all(|form| re.is_match(form));
        let fits = self.paths.is_empty() || self.paths.iter().any(fits);
        fits && bad_path(path).is_none()
    }
}

pub struct Incoming {
    pub status: u16,
    /// The address that answered. It holds no credential.
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// The connections of the user, as the application has them.
pub trait Connections: Send + Sync {
    fn list(&self) -> Result<Vec<Connection>, String>;
    /// Send the request with the credential of the connection `id`. The implementation follows only a
    /// redirect that stays under the API and that [`Outgoing::allows`]. Another one is the answer. It
    /// takes the credential out of the answer and out of an error, and reads
    /// [`powers::HTTP_BODY_CAP`] at most.
    fn fetch(&self, id: &str, request: Outgoing) -> Result<Incoming, CallError>;
}

/// Headers that a script cannot set, beside `x-forwarded-*`. A provider reads a credential, another
/// user, another method or another path from one of them. The last two give a part of an answer or a
/// packed one, where nobody finds a credential to take out.
const OURS: [&str; 19] = [
    "authorization",
    "cookie",
    "cookie2",
    "private-token",
    "job-token",
    "deploy-token",
    "x-api-key",
    "api-key",
    "x-auth-token",
    "x-goog-api-key",
    "sudo",
    "forwarded",
    "x-http-method",
    "x-http-method-override",
    "x-method-override",
    "x-original-url",
    "x-rewrite-url",
    "accept-encoding",
    "range",
];

/// Headers of an answer that never reach the script.
const WITHHELD: [&str; 12] = [
    "set-cookie",
    "set-cookie2",
    "cookie",
    "authorization",
    "authentication-info",
    "proxy-authorization",
    "proxy-authenticate",
    "proxy-authentication-info",
    "private-token",
    "job-token",
    "x-api-key",
    "x-auth-token",
];

/// Why the host does not send this header.
fn bad_header(name: &str, value: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if OURS.contains(&lower.as_str()) || lower.starts_with("x-forwarded-") {
        return Some("is set by the host");
    }
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if name.is_empty() || !name.bytes().all(token) {
        return Some("has a name that is not one of a header");
    }
    // A line break would start a header, or a request, that nobody checked.
    let plain = |b: u8| b == b'\t' || (b' '..=b'~').contains(&b);
    if !value.bytes().all(plain) {
        return Some("has a line break or a character that a header cannot have");
    }
    None
}

/// Every connection of the user. Only the picker sees it whole.
pub(crate) fn known(env: &Env) -> Result<Vec<Connection>, CallError> {
    let service = services::of(&env.services.connections, "connections")?;
    service
        .list()
        .map_err(|why| CallError::fail(format!("connections: {why}")))
}

/// The row of the manifest for `provider` and its key, when the user allows it.
pub(crate) fn row<'a>(
    env: &'a Env,
    provider: &str,
) -> Result<(&'a manifest::Connection, String), CallError> {
    let rows = &env.manifest.permissions.connections;
    let Some(spec) = rows.iter().find(|c| c.provider == provider) else {
        let shown = crate::runtime::cut(provider, 64);
        return Err(CallError::not_granted(
            "connections",
            format!(
                "connections: not allowed in the manifest: `{shown}`. Add `[[permissions.connections]]` with `provider = \"{shown}\"` to space.toml."
            ),
        ));
    };
    let key = connection_key(provider, spec.access);
    if !env.grants.allowed(&key) {
        return Err(CallError::denied(
            "connections",
            format!("connections: denied by the user: `{provider}`."),
        ));
    }
    Ok((spec, key))
}

/// What the dialog says about a yes.
pub(crate) fn gives(spec: &manifest::Connection) -> String {
    let paths = match spec.paths.is_empty() {
        true => String::new(),
        false => format!(" Only paths that match: {}.", spec.paths.join(", ")),
    };
    match spec.access {
        Access::Read => {
            format!("Read with the selected connection. The credential stays in Kubiq.{paths}")
        }
        Access::Write => format!(
            "Read and change all that the selected connection can reach, also delete and create new keys. The credential stays in Kubiq.{paths}"
        ),
    }
}

/// The connections that the user selected for this space and that are still there, the last one
/// selected at the end.
fn selected(env: &Env) -> Result<Vec<Connection>, CallError> {
    let mut ids = Vec::new();
    for spec in &env.manifest.permissions.connections {
        let key = connection_key(&spec.provider, spec.access);
        ids.extend(env.live.picks.ids(&env.grants, Kind::Connection, &key));
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = known(env)?;
    let place = |c: &Connection| ids.iter().position(|id| *id == c.id);
    all.retain(|c| place(c).is_some());
    all.sort_by_key(place);
    Ok(all)
}

/// The connection of `provider` that the user selected last, or else the one of a dialog.
fn needed(env: &Env, provider: &str, reason: Option<&Value>) -> Result<Connection, CallError> {
    row(env, provider)?;
    let args = json!({ "provider": provider, "reason": reason });
    let found = crate::picks::need(env, "connections.pick", &args, || {
        let mut all = selected(env)?.into_iter().rev();
        Ok(all.find(|c| c.provider == provider).map(|c| json!(c)))
    })?;
    serde_json::from_value(found).map_err(|e| CallError::fail(format!("connections: {e}")))
}

/// Why this path is not one of the API of the connection.
fn bad_path(path: &str) -> Option<&'static str> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Some("must start with one `/`");
    }
    if path.len() > PATH_CAP {
        return Some("is too long");
    }
    if path.contains(['\\', '#']) || !path.bytes().all(|b| b.is_ascii_graphic()) {
        return Some("holds a character that an address cannot have. Encode it");
    }
    let Some(forms) = forms(path.split('?').next().unwrap_or_default()) else {
        return Some("is encoded too many times");
    };
    // Some servers cut what stands after a `;` before they look at the segment.
    let climbs = |segment: &str| matches!(segment.split(';').next(), Some("." | ".."));
    if forms.iter().any(|f| f.split(['/', '\\']).any(climbs)) {
        return Some("holds a `.` or `..` segment");
    }
    None
}

/// The text as it is, and after each round of decoding. A server can decode once more than the one
/// before it, so no form may hide what another one shows. `None` when it does not end.
fn forms(text: &str) -> Option<Vec<String>> {
    let mut all = vec![text.to_string()];
    for _ in 0..4 {
        let last = all.last()?;
        let next = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
        if next == *last {
            return Some(all);
        }
        let next = next.into_owned();
        all.push(next);
    }
    None
}

/// Does the request ask GitLab to act as another user? With the token of an administrator the
/// parameter `sudo` does that, in the query or in the body, and no text of Kubiq says it.
pub fn acts_as_another(provider: &str, path: &str, body: Option<&str>) -> bool {
    if provider != "gitlab" {
        return false;
    }
    let query = path.split_once('?').map_or("", |(_, query)| query);
    let body = body.unwrap_or_default();
    // The type of a body is what the script says, so each reading of it counts.
    let json = serde_json::from_str::<serde_json::Map<String, Value>>(body);
    let mut in_form = [query, body]
        .into_iter()
        .flat_map(|text| text.split(['&', ';']))
        .map(|pair| pair.split('=').next().unwrap_or_default());
    // `Content-Disposition: form-data; name="sudo"`. The name can stand on a line of its own.
    let mut in_parts = body.split([';', '\r', '\n']).filter_map(|part| {
        let (key, name) = part.trim().split_once('=')?;
        let key = key.trim().to_ascii_lowercase();
        // `name*=UTF-8''sudo` is the same.
        ["name", "name*"]
            .contains(&key.as_str())
            .then(|| name.rsplit('\'').next().unwrap_or_default())
    });
    json.is_ok_and(|map| map.keys().any(|key| says_sudo(key)))
        || in_form.any(says_sudo)
        || in_parts.any(says_sudo)
}

/// Is this the name of the parameter `sudo`? `[sudo]` and `sudo[]` are too.
fn says_sudo(name: &str) -> bool {
    // One that is encoded without end is no name that a server reads.
    forms(name).iter().flatten().any(|form| {
        let name = form.trim_start_matches(['[', ']']);
        let name = name.split(['[', ']']).next().unwrap_or_default();
        let name: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
        name.eq_ignore_ascii_case("sudo")
    })
}

/// Every check of `connections.fetch` that needs no credential. The name of a provider in the place
/// of a connection opens the dialog when nothing is selected, and only for a request that can go.
fn checked(env: &Env, args: &Value) -> Result<(Connection, Outgoing), CallError> {
    let id = text(args, "connection")?;
    let mut rows = env.manifest.permissions.connections.iter();
    let (provider, connection) = match rows.any(|c| c.provider == id) {
        true => (id, None),
        false => {
            // The answer is the same for a connection that exists and for one that does not.
            let connection = selected(env)?.into_iter().find(|c| c.id == id);
            let connection = connection.ok_or_else(|| {
                CallError::not_granted(
                    "connections",
                    "connections: this connection is not selected. Call `connections.pick`, or give the name of a provider.",
                )
            })?;
            (connection.provider.clone(), Some(connection))
        }
    };
    let (spec, _) = row(env, &provider)?;
    let path = text(args, "path")?;
    if let Some(why) = bad_path(&path) {
        return Err(CallError::fail(format!("connections: the path {why}.")));
    }
    let parts = powers::http_parts(args, "connections")?;
    if spec.access == Access::Read && !["GET", "HEAD"].contains(&parts.method.as_str()) {
        return Err(CallError::not_granted(
            "connections",
            format!(
                "connections: `{}` is not a read. Add `access = \"write\"` to the entry of `{}` in space.toml.",
                parts.method, spec.provider
            ),
        ));
    }
    for (name, value) in &parts.headers {
        if let Some(why) = bad_header(name, value) {
            let shown = crate::runtime::cut(name, 64);
            return Err(CallError::fail(format!(
                "connections: the header `{shown}` {why}."
            )));
        }
    }
    if acts_as_another(&spec.provider, &path, parts.body.as_deref()) {
        return Err(CallError::not_granted(
            "connections",
            "connections: `sudo` acts as another user, and that is never allowed.",
        ));
    }
    let request = Outgoing::new(
        parts.method,
        path,
        parts.headers,
        parts.body,
        Duration::from_millis(parts.timeout),
        &spec.paths,
    )?;
    if !request.allows(&request.path) {
        return Err(CallError::not_granted(
            "connections",
            format!(
                "connections: the path matches none of `paths` of `{}` in space.toml.",
                spec.provider
            ),
        ));
    }
    let connection = match connection {
        Some(connection) => connection,
        None => needed(env, &provider, None)?,
    };
    Ok((connection, request))
}

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    match op {
        "connections.list" => {
            may_list(env)?;
            Ok(json!(selected(env)?))
        }
        "connections.use" => {
            let provider = text(args, "provider")?;
            Ok(json!(needed(env, &provider, args.get("reason"))?))
        }
        "connections.fetch" => {
            let answer = fetch(env, args);
            // The same service can keep a secret that `http.fetch` sent.
            env.live.sent.clean_answer(answer)
        }
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

fn fetch(env: &Env, args: &Value) -> Result<Value, CallError> {
    let (connection, request) = checked(env, args)?;
    let service = services::of(&env.services.connections, "connections")?;
    let mut answer = service.fetch(&connection.id, request)?;
    answer
        .headers
        .retain(|name, _| !WITHHELD.contains(&name.to_ascii_lowercase().as_str()));
    if answer.body.len() as u64 > powers::HTTP_BODY_CAP {
        return Err(CallError::new(
            Code::TooLarge,
            "connections: the answer is too large.",
        ));
    }
    Ok(json!({
        "status": answer.status,
        "url": answer.url,
        "headers": answer.headers,
        "body": answer.body,
    }))
}

/// A list needs one allowed provider.
fn may_list(env: &Env) -> Result<(), CallError> {
    let mut last = None;
    for spec in &env.manifest.permissions.connections {
        match row(env, &spec.provider) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| {
        CallError::not_granted(
            "connections",
            "connections: not allowed in the manifest. Add `[[permissions.connections]]` to space.toml.",
        )
    }))
}

// ── the fake ────────────────────────────────────────────────────────────────────────────────────

/// `connections` of the scene of a test: what the user can select, and what the services answer.
///
/// ```json
/// { "list": [ { "id": "c1", "provider": "github", "label": "Work", "account": "ada" } ],
///   "answers": { "GET /user/repos?page=1": { "body": [ { "name": "relay" } ] },
///                "POST /user/repos": { "status": 422, "body": { "message": "It exists" } } } }
/// ```
///
/// A key is the method, a space, and the path with its query, as the space sends them. A call with
/// no answer fails and says which key is missing.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    pub list: Vec<Connection>,
    pub answers: BTreeMap<String, Answer>,
}

/// One answer of a service in a test.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Answer {
    /// 200 when the test names none.
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    /// A text is the body as it is. Another value is a JSON body.
    pub body: Value,
}

impl Default for Answer {
    fn default() -> Self {
        Answer {
            status: 200,
            headers: BTreeMap::new(),
            body: "".into(),
        }
    }
}

impl Connections for Fake {
    fn list(&self) -> Result<Vec<Connection>, String> {
        Ok(self.scene(|s| s.connections.list.clone()))
    }
    fn fetch(&self, _: &str, request: Outgoing) -> Result<Incoming, CallError> {
        let key = format!("{} {}", request.method, request.path);
        let answer = self.scene(|s| s.connections.answers.get(&key).cloned());
        let answer = answer.ok_or_else(|| {
            CallError::fail(format!(
                "connections: this test has no answer for `{key}`. Add it to `kubiq.connections.answers`."
            ))
        })?;
        let headers = answer.headers.into_iter();
        Ok(Incoming {
            status: answer.status,
            url: format!("https://connection.test{}", request.path),
            // The names of a real answer are in lower case.
            headers: headers.map(|(k, v)| (k.to_ascii_lowercase(), v)).collect(),
            body: match answer.body {
                Value::String(text) => text,
                json => json.to_string(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_stays_under_the_api() {
        for good in [
            "/user/repos?per_page=5",
            "/projects/group%2Fname",
            "/a/..b/c",
            "/a?x=../b",
            "/",
        ] {
            assert_eq!(bad_path(good), None, "{good}");
        }
        for bad in [
            "",
            "user",
            "//evil.example/x",
            "/a/../b",
            "/a/./b",
            "/a/%2e%2E/b",
            "/a/%252e%252e/b",
            "/a/..%2fb",
            "/a/..%5cb",
            "/a\\b",
            "/a b",
            "/a#b",
            "/a/..;/b",
            "/a/.;x=1/b",
            "/a/%2e%2e%3bx/b",
            "/a/..%253b/b",
            "/a\nb",
            "https://evil.example/",
        ] {
            assert!(bad_path(bad).is_some(), "{bad}");
        }
    }

    /// A server can read the path as it is or decoded, so a pattern must allow both.
    #[test]
    fn an_encoded_path_does_not_pass_a_pattern_for_another_one() {
        let allows = |pattern: &str, path: &str| {
            let paths = [pattern.to_string()];
            let wait = Duration::from_secs(1);
            let out = Outgoing::new("GET", path, Vec::new(), None, wait, &paths).unwrap();
            out.allows(path)
        };
        for (pattern, path, want) in [
            ("/repos/acme/[^/]+", "/repos/acme/one", true),
            ("/repos/acme/[^/]+", "/repos/acme/one?page=%2F", true),
            // One name for the pattern, and two for the server.
            ("/repos/acme/[^/]+", "/repos/acme/one%2Fkeys", false),
            ("/repos/acme/[^/]+", "/repos/acme/one%252Fkeys", false),
            ("/repos/[^/]+/issues", "/repos/x%2Fissues", false),
            ("/user/%6beys", "/user/%6beys", false),
            // Both forms, or two patterns, are not one whole pattern.
            ("/projects/group%2Fname", "/projects/group%2Fname", false),
            ("/projects/group(%2F|/)name", "/projects/group%2Fname", true),
            ("/projects/[^/]+(/[^/]+)?", "/projects/group%2Fname", true),
            (
                "/projects/group(%2F|/)name",
                "/projects/group%2Fother",
                false,
            ),
        ] {
            assert_eq!(allows(pattern, path), want, "{pattern}: {path}");
        }
        let two = ["/a%2Fb".to_string(), "/a/b".to_string()];
        let wait = Duration::from_secs(1);
        let out = Outgoing::new("GET", "/a%2Fb", Vec::new(), None, wait, &two).unwrap();
        assert!(!out.allows("/a%2Fb"));
    }

    /// An administrator can act as another user with `sudo`, and the card does not say it.
    #[test]
    fn gitlab_does_not_act_as_another_user() {
        for path in [
            "/user?sudo=root",
            "/user?a=1&SUDO=root",
            "/user?%73udo=root",
            "/user?s%2575do=root",
            "/user?a=1;sudo=root",
            "/user?[sudo]=root",
            "/user?sudo[]=root",
            "/user?+sudo=root",
            "/user?sudo",
        ] {
            assert!(acts_as_another("gitlab", path, None), "{path}");
            assert!(!acts_as_another("gitea", path, None), "{path}");
        }
        for path in ["/sudo", "/user", "/search?q=sudo", "/user?sudoers=1"] {
            assert!(!acts_as_another("gitlab", path, None), "{path}");
        }
        for body in [
            r#"{"title": "x", "sudo": "root"}"#,
            r#"{"s\u0075do": 1}"#,
            "title=x&sudo=root",
            "--b\r\nContent-Disposition: form-data; name=\"sudo\"\r\n\r\nroot\r\n--b--",
            "--b\r\ncontent-disposition: form-data; name=su\\do\r\n\r\nroot\r\n--b--",
        ] {
            assert!(acts_as_another("gitlab", "/x", Some(body)), "{body}");
        }
        for body in [
            r#"{"title": "use sudo", "labels": ["sudo"]}"#,
            "title=use+sudo",
            "plain sudo text",
        ] {
            assert!(!acts_as_another("gitlab", "/x", Some(body)), "{body}");
        }
    }
}
