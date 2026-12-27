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
    pub timeout: Duration,
}

pub struct Incoming {
    pub status: u16,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// The connections of the user, as the application has them.
pub trait Connections: Send + Sync {
    fn list(&self) -> Result<Vec<Connection>, String>;
    /// Send the request with the credential of the connection `id`. The implementation follows no
    /// redirect to another origin, and takes the credential out of the answer and out of an error.
    fn fetch(&self, id: &str, request: Outgoing) -> Result<Incoming, CallError>;
}

/// Headers that only the host sets. Each provider reads its credential from one of them.
const OURS: [&str; 10] = [
    "authorization",
    "cookie",
    "private-token",
    "job-token",
    "deploy-token",
    "x-api-key",
    "api-key",
    "x-auth-token",
    "x-forwarded-host",
    "x-http-method-override",
];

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
                "connections: this space may not use `{shown}`. Add `[[permissions.connections]]` with `provider = \"{shown}\"` to space.toml."
            ),
        ));
    };
    let key = connection_key(provider, spec.access);
    if !env.grants.allowed(&key) {
        return Err(CallError::denied(
            "connections",
            format!("connections: the user does not let this space use `{provider}`."),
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
        Access::Read => format!("The space can then read with this connection.{paths}"),
        Access::Write => format!(
            "The space can then read and change all that this connection can reach, also delete and create new keys.{paths}"
        ),
    }
}

/// The connections that the user selected for this space, and that are still there.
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
    all.retain(|c| ids.contains(&c.id));
    Ok(all)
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
    // A server can decode the path once more than the one before it, so no layer may hide a step up.
    let mut plain = path.split('?').next().unwrap_or_default().to_string();
    for _ in 0..4 {
        if plain.split(['/', '\\']).any(|p| p == "." || p == "..") {
            return Some("holds a `.` or `..` segment");
        }
        let next = percent_encoding::percent_decode_str(&plain).decode_utf8_lossy();
        if next == plain {
            return None;
        }
        plain = next.into_owned();
    }
    Some("is encoded too many times")
}

/// Every check of `connections.fetch` that needs no credential.
fn checked(env: &Env, args: &Value) -> Result<(Connection, Outgoing), CallError> {
    let id = text(args, "connection")?;
    // The answer is the same for a connection that exists and for one that does not.
    let connection = selected(env)?.into_iter().find(|c| c.id == id);
    let connection = connection.ok_or_else(|| {
        CallError::not_granted(
            "connections",
            "connections: the user did not select this connection for the space. Call `connections.pick`.",
        )
    })?;
    let (spec, _) = row(env, &connection.provider)?;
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
    if let Some((name, _)) = parts
        .headers
        .iter()
        .find(|(name, _)| OURS.contains(&name.to_ascii_lowercase().as_str()))
    {
        return Err(CallError::fail(format!(
            "connections: the header `{name}` is set by the host."
        )));
    }
    let bare = path.split('?').next().unwrap_or_default();
    let fits = |re: &String| arg_pattern(re).is_ok_and(|re| re.is_match(bare));
    if !spec.paths.is_empty() && !spec.paths.iter().any(fits) {
        return Err(CallError::not_granted(
            "connections",
            format!(
                "connections: the path matches none of `paths` of `{}` in space.toml.",
                spec.provider
            ),
        ));
    }
    Ok((
        connection,
        Outgoing {
            method: parts.method,
            path,
            headers: parts.headers,
            body: parts.body,
            timeout: Duration::from_millis(parts.timeout),
        },
    ))
}

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    match op {
        "connections.list" => {
            may_list(env)?;
            Ok(json!(selected(env)?))
        }
        "connections.fetch" => {
            let (connection, request) = checked(env, args)?;
            let service = services::of(&env.services.connections, "connections")?;
            let answer = service.fetch(&connection.id, request)?;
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
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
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
            "connections: this space may use none. Add `[[permissions.connections]]` to space.toml.",
        )
    }))
}

// ── the fake ────────────────────────────────────────────────────────────────────────────────────

/// `connections` of the scene of a test.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    pub list: Vec<Connection>,
}

impl Connections for Fake {
    fn list(&self) -> Result<Vec<Connection>, String> {
        Ok(self.scene(|s| s.connections.list.clone()))
    }
    fn fetch(&self, _: &str, _: Outgoing) -> Result<Incoming, CallError> {
        Err(services::not_built("connections.fetch"))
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
            "/a\nb",
            "https://evil.example/",
        ] {
            assert!(bad_path(bad).is_some(), "{bad}");
        }
    }
}
