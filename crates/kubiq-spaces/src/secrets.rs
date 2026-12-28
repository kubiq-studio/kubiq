//! `secrets`: values that Kubiq keeps for a space. The script gets a mark, and the host puts the
//! value into a request of `http.fetch` to one of the hosts of the secret.
//!
//! [`Hidden`] takes a value out of an answer again. `connections` uses it for a credential.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::prelude::{BASE64_STANDARD_NO_PAD, BASE64_URL_SAFE_NO_PAD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::grants::{HostPattern, secret_key};
use crate::manifest::{Manifest, Secret};
use crate::powers::{self, CallError, Code, Env, HTTP_SEND_CAP, Target, text};
use crate::proto::Held;
use crate::services::{self, Caller};
use crate::workbench::Fake;

/// The largest value.
pub const VALUE_CAP: usize = 16 << 10;
/// The shortest value, in characters. A shorter one is in each text by chance, so [`Hidden`] cannot
/// take it out of an answer.
pub const VALUE_MIN: usize = 4;
/// The different values that one open space can send. Each one stays in memory, and each later answer
/// is searched for it. The next one is refused, because Kubiq forgets none of them.
pub const VALUES_CAP: usize = 32;
const MARK: &str = "{{secret:";
const MARK_END: &str = "}}";

/// Where the application keeps the values. `caller.identity` is a part of each place, so other code
/// with the same id has other secrets. No error holds a value.
pub trait Vault: Send + Sync {
    /// Can a value be kept at all? Asked before the user types one.
    fn usable(&self) -> Result<(), String> {
        Ok(())
    }
    fn get(&self, caller: &Caller, name: &str) -> Result<Option<String>, String>;
    fn set(&self, caller: &Caller, name: &str, value: &str) -> Result<(), String>;
    fn delete(&self, caller: &Caller, name: &str) -> Result<(), String>;
}

fn vault_error(why: String) -> CallError {
    CallError::fail(format!("secrets: {why}"))
}

/// The row of the manifest for the secret `name`, when the user allows it.
pub(crate) fn row<'a>(env: &'a Env, name: &str) -> Result<&'a Secret, CallError> {
    let rows = &env.manifest.permissions.secrets;
    let Some(spec) = rows.iter().find(|s| s.name == name) else {
        let shown = crate::runtime::cut(name, 64);
        return Err(CallError::not_granted(
            "secrets",
            format!(
                "secrets: not in the manifest: `{shown}`. Add `[[permissions.secrets]]` with `name = \"{shown}\"` and `hosts` to space.toml."
            ),
        ));
    };
    if !env.grants.allowed(&secret_key(name)) {
        return Err(CallError::denied(
            "secrets",
            format!("secrets: denied by the user: `{name}`."),
        ));
    }
    Ok(spec)
}

/// The row of `secrets.ask`. It fails before the dialog opens when no value can be kept.
pub(crate) fn may_ask<'a>(env: &'a Env, name: &str) -> Result<&'a Secret, CallError> {
    let spec = row(env, name)?;
    let vault = services::of(&env.services.vault, "secrets")?;
    vault.usable().map_err(vault_error)?;
    Ok(spec)
}

/// Keep a value. It comes from the dialog of Kubiq or from `secrets.set`.
pub(crate) fn put(env: &Env, name: &str, value: &str) -> Result<(), CallError> {
    let row = row(env, name)?;
    if value.chars().count() < VALUE_MIN {
        return Err(CallError::fail(format!(
            "secrets: the value is shorter than {VALUE_MIN} characters."
        )));
    }
    if value.len() > VALUE_CAP {
        return Err(CallError::new(
            Code::TooLarge,
            format!("secrets: the value is larger than {} KiB.", VALUE_CAP >> 10),
        ));
    }
    let vault = services::of(&env.services.vault, "secrets")?;
    keep(vault, &Caller::of(env), env.live.picks.dir(), row, value).map_err(vault_error)
}

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    let name = text(args, "name")?;
    row(env, &name)?;
    if op == "secrets.set" {
        return put(env, &name, &text(args, "value")?).map(|_| Value::Null);
    }
    let vault = services::of(&env.services.vault, "secrets")?;
    let caller = Caller::of(env);
    match op {
        "secrets.has" => {
            let value = vault.get(&caller, &name).map_err(vault_error)?;
            Ok(json!(value.is_some()))
        }
        "secrets.delete" => {
            forget(vault, &caller, env.live.picks.dir(), &name).map_err(vault_error)?;
            Ok(Value::Null)
        }
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

// ── what is kept ────────────────────────────────────────────────────────────────────────────────

/// The names of the values that the vault holds for one source of code, beside the answers of the
/// user. The card of the permissions reads them here, because a keychain can wait for a person. A
/// name stays when its row leaves the manifest, so the user can still remove its value.
pub const FILE: &str = "secrets.json";
/// The names that one source of code keeps.
const KEPT_CAP: usize = 200;
/// The start of [`Held::key`] of a secret.
const HELD_KEY: &str = "secret:";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Kept {
    name: String,
    #[serde(default)]
    label: Option<String>,
    hosts: Vec<String>,
}

/// One change of a value and its name at a time, also from two windows. The keychain can hold it for
/// long, so only the thread of a call takes it.
static CHANGING: Mutex<()> = Mutex::new(());

fn load(dir: &Path) -> Vec<Kept> {
    let bytes = std::fs::read(dir.join(FILE)).ok();
    bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(dir: &Path, all: &[Kept]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(all).unwrap_or_default();
    std::fs::create_dir_all(dir)
        .and_then(|_| powers::write_atomic(&dir.join(FILE), &text))
        .map_err(|e| format!("the names were not saved: {}.", e.kind()))
}

/// Keep the value of `row`. Its name goes first, so no value is there that the user does not see.
fn keep(
    vault: &Arc<dyn Vault>,
    caller: &Caller,
    dir: &Path,
    row: &Secret,
    value: &str,
) -> Result<(), String> {
    let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let before = load(dir);
    let mut all = before.clone();
    all.retain(|k| k.name != row.name);
    if all.len() >= KEPT_CAP {
        return Err(format!(
            "{KEPT_CAP} values is the limit for one space. Remove one in its permissions."
        ));
    }
    all.push(Kept {
        name: row.name.clone(),
        label: row.label.clone(),
        hosts: row.hosts.clone(),
    });
    save(dir, &all)?;
    vault.set(caller, &row.name, value).inspect_err(|_| {
        let _ = save(dir, &before);
    })
}

/// Remove a value and its name. This can wait for the keychain.
pub(crate) fn forget(
    vault: &Arc<dyn Vault>,
    caller: &Caller,
    dir: &Path,
    name: &str,
) -> Result<(), String> {
    let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    vault.delete(caller, name)?;
    let mut all = load(dir);
    let count = all.len();
    all.retain(|k| k.name != name);
    match all.len() == count {
        true => Ok(()),
        false => save(dir, &all),
    }
}

/// The secrets that have a value, for the card. It reads no value and asks no keychain.
pub(crate) fn held(dir: &Path, manifest: &Manifest) -> Vec<Held> {
    let rows = &manifest.permissions.secrets;
    let held = load(dir).into_iter().map(|kept| {
        let row = rows.iter().find(|row| row.name == kept.name);
        let (label, hosts) = match row {
            Some(row) => (row.label.clone(), &row.hosts),
            None => (kept.label, &kept.hosts),
        };
        let mut detail = hosts.join(", ");
        if row.is_none() {
            detail = format!("not used now \u{b7} {detail}");
        }
        // The words of the author, so they are the last and have the name of their field.
        if let Some(label) = label {
            detail = format!("{detail} \u{b7} Description: {label}");
        }
        Held {
            key: format!("{HELD_KEY}{}", kept.name),
            kind: "Secret".into(),
            label: kept.name,
            detail,
            until_close: false,
        }
    });
    held.collect()
}

/// The name of the secret behind a [`Held::key`]. `None` when it is of another kind.
pub(crate) fn name_of(key: &str) -> Option<&str> {
    key.strip_prefix(HELD_KEY)
}

// ── into a request ──────────────────────────────────────────────────────────────────────────────

/// The headers and the body of one hop of `http.fetch`, with the values in the place of the marks.
pub(crate) struct Filled {
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Does a URL hold a mark, plain or encoded? A URL goes into logs and into the next request, so no
/// value goes into one.
pub(crate) fn in_url(url: &str) -> bool {
    percent_decode_str(url).decode_utf8_lossy().contains(MARK)
}

/// Put the values in. `http.fetch` calls this for the first request and for each redirect, with the
/// target that was just checked. Without a mark nothing changes. Each value that goes in also goes
/// into [`Sent`] of the open space.
///
/// A mark in the body needs `body = true` in the manifest. A service can keep a body as a text, and a
/// script could read that text later.
///
/// In a JSON body the value goes in as the inside of a JSON string, so the mark stands between
/// quotes there. In each other body and in a header it goes in as it is.
pub(crate) fn fill(
    env: &Env,
    target: &Target,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<Filled, CallError> {
    let mut filled = Filled {
        headers: headers.to_vec(),
        body: body.map(str::to_string),
    };
    if headers.iter().any(|(k, _)| k.contains(MARK)) {
        return Err(CallError::fail(
            "secrets: a mark is in the name of a header. Put it in the value.",
        ));
    }
    let marked = |text: &str| text.contains(MARK);
    if !headers.iter().any(|(_, v)| marked(v)) && !body.is_some_and(marked) {
        return Ok(filled);
    }
    // A part of an answer, or one that is packed, can hold a value that nobody finds in it.
    let packs = |k: &str| ["accept-encoding", "range"].contains(&k.to_ascii_lowercase().as_str());
    if let Some((name, _)) = headers.iter().find(|(k, _)| packs(k)) {
        return Err(CallError::fail(format!(
            "secrets: a request with a secret cannot have the header `{name}`."
        )));
    }
    for (_, value) in &mut filled.headers {
        *value = replace(value, |name| {
            let secret = value_for(env, target, name)?;
            // A line break would start a header, or a request, that nobody checked.
            if !secret
                .bytes()
                .all(|b| b == b'\t' || (b' '..=b'~').contains(&b))
            {
                return Err(CallError::fail(format!(
                    "secrets: the value of `{name}` has a line break or a character that a header cannot have."
                )));
            }
            Ok(secret)
        })?;
    }
    if let Some(body) = &mut filled.body {
        let json = is_json(headers);
        *body = replace(body, |name| {
            if !row(env, name)?.body {
                return Err(CallError::not_granted(
                    "secrets",
                    format!(
                        "secrets: `{name}` goes into a header only. Add `body = true` to its entry in space.toml to send it in a body."
                    ),
                ));
            }
            let secret = value_for(env, target, name)?;
            Ok(if json { json_inside(&secret) } else { secret })
        })?;
    }
    Ok(filled)
}

/// The value of `name` for this target, when it is one of the hosts of the secret.
fn value_for(env: &Env, target: &Target, name: &str) -> Result<String, CallError> {
    let spec = row(env, name)?;
    let default_port = if target.https { 443 } else { 80 };
    let mut hosts = spec.hosts.iter().filter_map(|h| HostPattern::parse(h));
    let host = hosts.find(|h| h.matches(&target.host, target.port, default_port));
    let Some(host) = host else {
        return Err(CallError::not_granted(
            "secrets",
            format!(
                "secrets: `{name}` does not go to `{}`. Its `hosts` in space.toml are: {}.",
                target.host,
                spec.hosts.join(", ")
            ),
        ));
    };
    if !target.https && !host.local() {
        return Err(CallError::fail(
            "secrets: a secret goes over https only, or to an address of this machine that the manifest names.",
        ));
    }
    let vault = services::of(&env.services.vault, "secrets")?;
    let value = vault.get(&Caller::of(env), name).map_err(vault_error)?;
    let value = value.ok_or_else(|| {
        CallError::new(
            Code::NotFound,
            format!("secrets: `{name}` has no value. Call `secrets.ask`."),
        )
    })?;
    env.live.sent.add(&value)?;
    Ok(value)
}

/// Replace each mark in one pass, so a mark inside a value stays a text. The result has the limit of
/// a body, because a small mark can stand for a large value.
fn replace(
    text: &str,
    mut value: impl FnMut(&str) -> Result<String, CallError>,
) -> Result<String, CallError> {
    let mut known: Vec<(&str, String)> = Vec::new();
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(MARK) {
        let (name, after) = after.split_once(MARK_END).ok_or_else(|| {
            CallError::fail("secrets: a mark has no end. Make it with `secrets.use`.")
        })?;
        if !known.iter().any(|(n, _)| *n == name) {
            known.push((name, value(name)?));
        }
        let put = known.iter().find(|(n, _)| *n == name).map(|(_, v)| v);
        let put = put.map_or("", String::as_str);
        if out.len() + before.len() + put.len() > HTTP_SEND_CAP {
            return Err(CallError::new(
                Code::TooLarge,
                format!(
                    "secrets: the request is larger than {} MiB with the values in it.",
                    HTTP_SEND_CAP >> 20
                ),
            ));
        }
        out.push_str(before);
        out.push_str(put);
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

fn is_json(headers: &[(String, String)]) -> bool {
    let kind = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let kind = kind.map_or("", |(_, v)| v.split(';').next().unwrap_or_default());
    let kind = kind.trim().to_ascii_lowercase();
    kind == "application/json" || kind.ends_with("+json")
}

/// The text between the quotes of a JSON string.
fn json_inside(text: &str) -> String {
    let quoted = Value::from(text).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

// ── out of an answer ────────────────────────────────────────────────────────────────────────────

/// Values that must not come back to the script, in the forms that a server says them back: as they
/// are, percent-encoded, as JSON or HTML text, and inside a base64 text such as a `Basic` header.
///
/// It is for a server that echoes what it got. A server that wants to hide a value from this can.
#[derive(Default)]
pub struct Hidden {
    /// The longest one first, so no form leaves the rest of a longer one.
    forms: Vec<String>,
}

/// What a URL leaves as it is.
const URL: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
const URL_PATH: &AsciiSet = &URL.remove(b'/');

impl Hidden {
    pub fn add(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let mut forms = vec![value.to_string(), value.to_ascii_lowercase()];
        for set in [URL, URL_PATH] {
            let upper = utf8_percent_encode(value, set).to_string();
            // Each encoded byte is a part of its own.
            let lower = utf8_percent_encode(value, set).map(|part| match part.starts_with('%') {
                true => part.to_ascii_lowercase(),
                false => part.to_string(),
            });
            forms.push(lower.collect());
            forms.push(upper.replace("%20", "+"));
            forms.push(upper);
        }
        let json = json_inside(value);
        // A service that keeps the request as a text in its JSON answer escapes it twice.
        forms.push(json_inside(&json));
        // What each library escapes beside the rule of JSON.
        forms.push(json.replace('/', "\\/"));
        forms.push(escaped(&json, |c| !c.is_ascii()));
        forms.push(escaped(&json, |c| "<>&".contains(c)));
        forms.push(json);
        let html = value.replace('&', "&amp;").replace('<', "&lt;");
        let html = html.replace('>', "&gt;").replace('"', "&quot;");
        forms.push(html.replace('\'', "&#39;"));
        forms.push(html);
        for shift in 0..3 {
            forms.extend(in_base64(value, shift));
        }
        self.forms.append(&mut forms);
        self.forms.sort_by(|a, b| (b.len(), a).cmp(&(a.len(), b)));
        self.forms.dedup();
    }

    /// The text without the values.
    pub fn clean(&self, text: &str) -> String {
        let mut text = Cow::from(text);
        for form in &self.forms {
            if text.contains(form.as_str()) {
                text = text.replace(form.as_str(), "…").into();
            }
        }
        text.into_owned()
    }

    /// The answer of a call without the values: each text of it, or its error.
    fn clean_answer(&self, answer: Result<Value, CallError>) -> Result<Value, CallError> {
        if self.forms.is_empty() {
            return answer;
        }
        answer.map(|v| self.clean_json(v)).map_err(|mut e| {
            e.message = self.clean(&e.message);
            e
        })
    }

    fn clean_json(&self, value: Value) -> Value {
        match value {
            Value::String(text) => self.clean(&text).into(),
            Value::Array(all) => all.into_iter().map(|v| self.clean_json(v)).collect(),
            Value::Object(all) => all
                .into_iter()
                .map(|(k, v)| (self.clean(&k), self.clean_json(v)))
                .collect(),
            other => other,
        }
    }
}

/// The values that went out of one open space. A service can keep one and say it in a later answer, so
/// each answer of the network is cleaned of all of them.
#[derive(Default)]
pub(crate) struct Sent(Mutex<(BTreeSet<String>, Hidden)>);

/// No output of Kubiq holds a value.
impl fmt::Debug for Sent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sent")
    }
}

impl Sent {
    /// Call this before the value goes out, so an answer that comes at once is clean too.
    fn add(&self, value: &str) -> Result<(), CallError> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (values, hidden) = &mut *all;
        if values.contains(value) {
            return Ok(());
        }
        if values.len() >= VALUES_CAP {
            return Err(CallError::fail(format!(
                "secrets: {VALUES_CAP} different values were sent, which is the limit. Close the space and open it again to send another one."
            )));
        }
        values.insert(value.to_string());
        hidden.add(value);
        Ok(())
    }

    pub(crate) fn clean_answer(
        &self,
        answer: Result<Value, CallError>,
    ) -> Result<Value, CallError> {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.1.clean_answer(answer)
    }
}

fn escaped(json: &str, which: impl Fn(char) -> bool) -> String {
    let mut out = String::new();
    for c in json.chars() {
        if which(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The characters of a base64 text that only `value` decides, when `shift` bytes (modulo 3) stand
/// before it: `user:value` in a `Basic` header has it somewhere in the middle.
fn in_base64(value: &str, shift: usize) -> Vec<String> {
    let mut bytes = vec![0; shift];
    bytes.extend(value.as_bytes());
    // Each character holds 6 bits. The first and the last one can also hold bits of a neighbour.
    let (from, to) = ((shift * 8).div_ceil(6), bytes.len() * 8 / 6);
    let cut = |text: String| text[from..to].to_string();
    let forms = [
        cut(BASE64_STANDARD_NO_PAD.encode(&bytes)),
        cut(BASE64_URL_SAFE_NO_PAD.encode(&bytes)),
    ];
    forms.into_iter().filter(|f| f.len() >= VALUE_MIN).collect()
}

// ── the fake ────────────────────────────────────────────────────────────────────────────────────

/// `secrets` of the scene of a test: the names that have a value. The value of `key` is `fake-key`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_found_in_each_form() {
        let value = "p@ss/w+rd \"é\"&<x>'\n:9";
        let mut hidden = Hidden::default();
        hidden.add(value);
        let json = json_inside(value);
        let mut said = vec![
            value.to_string(),
            json.clone(),
            json_inside(&json),
            json.replace('/', "\\/"),
            r#"p@ss/w+rd \"\u00e9\"&<x>'\n:9"#.into(),
            r#"p@ss/w+rd \"é\"\u0026\u003cx\u003e'\n:9"#.into(),
            "p%40ss%2Fw%2Brd%20%22%C3%A9%22%26%3Cx%3E%27%0A%3A9".into(),
            "p%40ss%2fw%2brd%20%22%c3%a9%22%26%3cx%3e%27%0a%3a9".into(),
            "p%40ss/w%2Brd%20%22%C3%A9%22%26%3Cx%3E%27%0A%3A9".into(),
            "p%40ss%2Fw%2Brd+%22%C3%A9%22%26%3Cx%3E%27%0A%3A9".into(),
        ];
        for user in ["", ":", "u:", "me:"] {
            // Between two neighbours only the characters of the value go away.
            let pair = format!("{user}{value}");
            said.push(BASE64_STANDARD_NO_PAD.encode(&pair));
            said.push(BASE64_URL_SAFE_NO_PAD.encode(&pair));
        }
        for text in said {
            let got = hidden.clean(&format!("[{text}]"));
            // One character of base64 at each end can hold bits of a neighbour.
            assert!(
                got.contains('…') && got.chars().count() <= 12,
                "{text}: {got}"
            );
        }
        assert_eq!(hidden.clean("nothing here"), "nothing here");
    }

    #[test]
    fn the_shortest_value_is_found_in_a_basic_pair() {
        let mut hidden = Hidden::default();
        hidden.add("abcd");
        for user in ["", ":", "x:", "xy:"] {
            let pair = BASE64_STANDARD_NO_PAD.encode(format!("{user}abcd"));
            assert!(hidden.clean(&pair).contains('…'), "{pair}");
        }
    }

    #[test]
    fn marks_go_out_in_one_pass_and_within_the_limit() {
        let one = |name: &str| Ok(format!("<{name}{MARK}b{MARK_END}>"));
        assert_eq!(replace("x{{secret:a}}y", one).unwrap(), "x<a{{secret:b}}>y");
        assert!(replace("x{{secret:a", one).is_err());
        let large = "{{secret:a}}".repeat(1_000);
        let e = replace(&large, |_| Ok("v".repeat(VALUE_CAP))).unwrap_err();
        assert_eq!(e.code, Code::TooLarge);
    }

    #[test]
    fn an_encoded_mark_in_a_url_is_found() {
        assert!(in_url("https://a.example/?k={{secret:a}}"));
        assert!(in_url("https://a.example/?k=%7b%7Bsecret%3Aa%7D%7D"));
        assert!(!in_url("https://a.example/?k=secret:a"));
    }
}
