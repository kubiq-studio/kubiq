//! `secrets`: values that Kubiq keeps for a space. The script gets a mark, and the host puts the
//! value into a request of `http.fetch` to one of the hosts of the secret.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::grants::secret_key;
use crate::manifest::Secret;
use crate::powers::{CallError, Code, Env, Target, text};
use crate::services::{self, Caller};
use crate::workbench::Fake;

/// The largest value.
pub const VALUE_CAP: usize = 16 << 10;
const MARK: &str = "{{secret:";

/// Where the application keeps the values. `caller.identity` is a part of each place, so other code
/// with the same id has other secrets. No error holds a value.
pub trait Vault: Send + Sync {
    fn get(&self, caller: &Caller, name: &str) -> Result<Option<String>, String>;
    fn set(&self, caller: &Caller, name: &str, value: &str) -> Result<(), String>;
    fn delete(&self, caller: &Caller, name: &str) -> Result<(), String>;
}

/// The row of the manifest for the secret `name`, when the user allows it.
pub(crate) fn row<'a>(env: &'a Env, name: &str) -> Result<&'a Secret, CallError> {
    let rows = &env.manifest.permissions.secrets;
    let Some(spec) = rows.iter().find(|s| s.name == name) else {
        let shown = crate::runtime::cut(name, 64);
        return Err(CallError::not_granted(
            "secrets",
            format!(
                "secrets: this space has no secret `{shown}`. Add `[[permissions.secrets]]` with `name = \"{shown}\"` and `hosts` to space.toml."
            ),
        ));
    };
    if !env.grants.allowed(&secret_key(name)) {
        return Err(CallError::denied(
            "secrets",
            format!("secrets: the user does not let this space keep `{name}`."),
        ));
    }
    Ok(spec)
}

/// Keep a value. It comes from the dialog of Kubiq or from `secrets.set`.
pub(crate) fn put(env: &Env, name: &str, value: &str) -> Result<(), CallError> {
    row(env, name)?;
    if value.is_empty() {
        return Err(CallError::fail("secrets: the value is empty."));
    }
    if value.len() > VALUE_CAP {
        return Err(CallError::new(
            Code::TooLarge,
            format!("secrets: the value is larger than {} KiB.", VALUE_CAP >> 10),
        ));
    }
    let _vault = services::of(&env.services.vault, "secrets")?;
    let _caller = Caller::of(env);
    Err(services::not_built("secrets"))
}

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    let name = text(args, "name")?;
    row(env, &name)?;
    match op {
        "secrets.set" => put(env, &name, &text(args, "value")?).map(|_| Value::Null),
        "secrets.has" | "secrets.delete" => Err(services::not_built(op)),
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

/// The headers and the body of one hop of `http.fetch`, with the values in the place of the marks.
#[derive(Default)]
pub(crate) struct Filled {
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// The values that went in. [`scrub`] takes them out of the answer.
    used: Vec<String>,
}

/// Put the values in. `http.fetch` calls this for the first request and for each redirect, with the
/// target that was just checked. Without a mark nothing changes. A mark never works in a URL.
pub(crate) fn fill(
    _env: &Env,
    target: &Target,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<Filled, CallError> {
    let marked = |text: &str| text.contains(MARK);
    if headers.iter().any(|(_, v)| marked(v)) || body.is_some_and(marked) {
        if !target.https && !target.local {
            return Err(CallError::fail(
                "secrets: a secret goes over https only, or to an address of this machine that the manifest names.",
            ));
        }
        return Err(services::not_built("secrets.use"));
    }
    Ok(Filled {
        headers: headers.to_vec(),
        body: body.map(str::to_string),
        used: Vec::new(),
    })
}

/// Take the values out of a text of the answer, for a server that says back what it got.
pub(crate) fn scrub(filled: &Filled, text: String) -> String {
    let mut text = text;
    for value in &filled.used {
        text = text.replace(value.as_str(), "…");
    }
    text
}

// ── the fake ────────────────────────────────────────────────────────────────────────────────────

/// `secrets` of the scene of a test: the names that have a value.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    pub names: BTreeSet<String>,
}

/// The fake keeps names only. Each value is a word that says so.
impl Vault for Fake {
    fn get(&self, _: &Caller, name: &str) -> Result<Option<String>, String> {
        let has = self.scene(|s| s.secrets.names.contains(name));
        Ok(has.then(|| format!("fake-{name}")))
    }
    fn set(&self, _: &Caller, name: &str, _: &str) -> Result<(), String> {
        self.scene(|s| s.secrets.names.insert(name.into()));
        Ok(())
    }
    fn delete(&self, _: &Caller, name: &str) -> Result<(), String> {
        self.scene(|s| s.secrets.names.remove(name));
        Ok(())
    }
}
