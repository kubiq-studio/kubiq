//! `space.toml`: what a space is, what it runs, what it bundles and what it asks for.
//!
//! The format is version 1 (`manifest = 1`). An unknown key is an error, because a misspelt
//! permission that is ignored is a space that fails in a way nobody can read.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "space.toml";
pub const VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The format version. Only `1` exists.
    pub manifest: u32,
    pub space: Space,
    #[serde(default)]
    pub libs: BTreeMap<String, Lib>,
    #[serde(default)]
    pub web: Web,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub limits: Limits,
    /// Default settings: a flat table of strings, numbers and booleans.
    #[serde(default)]
    pub settings: BTreeMap<String, toml::Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Space {
    /// Reverse DNS: `studio.kubiq.k8s-explorer`.
    pub id: String,
    pub name: String,
    pub version: String,
    /// The entry module.
    #[serde(default = "entry")]
    pub entry: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    /// The oldest version of the API that the space was tested with, as `MAJOR.MINOR`. It means this
    /// version or a later compatible one. See `api.rs`.
    #[serde(default)]
    pub api: Option<String>,
    /// Words to find the space by. The list of spaces shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Where the window first shows the space. The user can drag it from there.
    #[serde(default, skip_serializing_if = "Pane::is_centre")]
    pub pane: Pane,
}

/// A side of the window. A space in a side dock is a companion of what is in the centre.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Pane {
    #[default]
    Centre,
    Left,
    Right,
    Bottom,
}

impl Pane {
    pub fn is_centre(&self) -> bool {
        *self == Pane::Centre
    }
}

/// The tags that one space may have.
pub const TAGS_CAP: usize = 12;

fn entry() -> String {
    "src/main.ts".into()
}

/// One vendored library: a self-contained ES module in the bundle, imported by its table name.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Lib {
    pub path: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    /// Hex. Checked on every load, in a folder and in a package.
    #[serde(default)]
    pub sha256: Option<String>,
}

/// What the pages of the space may do. The default is their own origin and nothing else.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Web {
    /// Origins for `connect-src`.
    pub connect: Vec<String>,
    /// Origins for `img-src`, `font-src` and `media-src`. Script never comes from outside.
    pub resource: Vec<String>,
    /// A page may run in the browser of the system, in the window (`render: "live"`). Since API 0.3.
    pub live: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Permissions {
    pub http: Option<Http>,
    pub fs: Vec<Fs>,
    pub proc: Vec<Proc>,
    /// Since API 0.2.
    pub kubiq: Option<Kubiq>,
}

/// What the space may see and change of Kubiq itself. `projects` is the scope of the other two.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Kubiq {
    pub projects: Option<Scope>,
    pub tasks: Option<Access>,
    pub agents: Option<ReadOnly>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// The project that the window shows. It follows the user to another one.
    Current,
    All,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    /// It includes `read`.
    Write,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReadOnly {
    Read,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Http {
    /// `api.github.com`, `*.example.com`, `localhost:8080`.
    pub hosts: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fs {
    /// `$project`, `$home/…` or an absolute path.
    pub root: String,
    #[serde(default)]
    pub write: bool,
}

/// One command the space may run. The schema is the one the proposal adopts from app-ly.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Proc {
    pub name: String,
    pub program: String,
    /// One anchored regular expression for each argument.
    #[serde(default)]
    pub args: Vec<String>,
    /// The expression each further argument must match. Without it there are none.
    #[serde(default)]
    pub extra_args: Option<String>,
    #[serde(default)]
    pub max_args: Option<usize>,
    /// For `proc.exec` only. `proc.spawn` has no time limit.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// `proc.spawn` may start it too: it runs until it ends by itself or the space does.
    #[serde(default)]
    pub stream: bool,
    /// Variables of the user that the program gets when they are set ([`env_name`]).
    #[serde(default)]
    pub env: Vec<String>,
}

/// The arguments one `[[permissions.proc]]` row may have.
pub const PROC_MAX_ARGS: usize = 64;

/// The variables one `[[permissions.proc]]` row may name.
pub const PROC_ENV_CAP: usize = 8;

/// The last word of a name in `env`: a place to talk to, or a choice between things that the user
/// set up.
const ENV_LAST_WORDS: [&str; 12] = [
    "HOST",
    "PORT",
    "REGION",
    "ZONE",
    "CLUSTER",
    "CONTEXT",
    "PROFILE",
    "NAMESPACE",
    "PROJECT",
    "ACCOUNT",
    "TENANT",
    "SUBSCRIPTION",
];
/// Names that a program needs beside such a place, and that fall under no last word.
const ENV_NAMES: [&str; 3] = ["DOCKER_CERT_PATH", "DOCKER_TLS_VERIFY", "SSH_AUTH_SOCK"];

/// May the manifest ask for this variable? `docs/safe-mode.md` says why the list is short.
///
/// The rule names what is allowed. A list of what is refused would miss the next `NODE_OPTIONS`.
pub fn env_name(name: &str) -> bool {
    if ENV_NAMES.contains(&name) {
        return true;
    }
    let words: Vec<&str> = name.split('_').collect();
    let plain = |w: &&str| {
        !w.is_empty()
            && w.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    name.len() <= 64
        && words.len() >= 2
        && words.iter().all(plain)
        // The loader of the system reads each of these before the program starts.
        && !["LD", "DYLD"].contains(&words[0])
        && ENV_LAST_WORDS.contains(&words[words.len() - 1])
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub memory_mb: u32,
    /// The longest one step may run before it is stopped.
    pub step_ms: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory_mb: 64,
            step_ms: 2_000,
        }
    }
}

/// The caps a manifest may ask for. A value outside is an error, not a clamp.
pub const MEMORY_MB: std::ops::RangeInclusive<u32> = 8..=512;
pub const STEP_MS: std::ops::RangeInclusive<u32> = 50..=30_000;

/// The longest text of each kind that a person reads on the consent card or in the list of spaces.
pub const NAME_CHARS: usize = 80;
pub const DESCRIPTION_CHARS: usize = 2_000;
pub const ASK_CHARS: usize = 512;
/// The rows of one consent card. Nobody reads more, and a long card hides what matters.
pub const MAX_ASKS: usize = 64;

/// True for a character that a person cannot see, or that changes the order of what they see.
/// Such a character lets the text of an ask say one thing and mean another.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{061c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// Why `text` cannot be shown to a person as it is, or `None`.
fn unreadable(text: &str, max: usize) -> Option<String> {
    if let Some(c) = text.chars().find(|c| hidden(*c)) {
        return Some(format!(
            "holds the character U+{:04X}, which cannot be seen. Remove it.",
            c as u32
        ));
    }
    let n = text.chars().count();
    (n > max).then(|| format!("is {n} characters long. The limit is {max}."))
}

/// The expression of one `proc` argument, anchored at both ends.
///
/// The expression must also be valid by itself. `a)|(?:b` is valid only inside the anchors, where
/// it reads `^(?:a)|(?:b)$` and matches every argument that starts with `a`.
pub fn arg_pattern(expr: &str) -> Result<regex::Regex, regex::Error> {
    regex::Regex::new(expr)?;
    regex::Regex::new(&format!("^(?:{expr})$"))
}

impl Manifest {
    /// Parse and validate. The error is one line for each problem.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| of_another_version(text).unwrap_or(e.to_string()))?;
        let problems = manifest.validate();
        if problems.is_empty() {
            Ok(manifest)
        } else {
            Err(problems.join("\n"))
        }
    }

    /// Every problem a person can fix in the file. Empty when the manifest is good.
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        let plain = |p: &str| crate::paths::normalize(p).is_some_and(|n| !n.is_empty());
        if self.manifest != VERSION {
            out.push(unsupported(self.manifest as i64));
        }
        let id = &self.space.id;
        let id_ok = !id.is_empty()
            && id.len() <= 128
            && id.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                    && !part.starts_with('-')
            });
        if !id_ok {
            out.push(format!("space.id `{id}` must be lower-case words joined with `.`, for example `studio.kubiq.demo`."));
        }
        if self.space.name.trim().is_empty() {
            out.push("space.name is empty.".into());
        }
        if self.space.version.trim().is_empty() {
            out.push("space.version is empty.".into());
        }
        if let Some(api) = &self.space.api
            && crate::api::wanted(api).is_none()
        {
            out.push(crate::api::malformed(api));
        }
        // What a person reads before they trust the space must be what it says.
        let space = &self.space;
        let mut texts: Vec<(String, &str, usize)> = vec![
            ("space.name".into(), &space.name, NAME_CHARS),
            ("space.version".into(), &space.version, NAME_CHARS),
            ("space.entry".into(), &space.entry, ASK_CHARS),
        ];
        for (key, value) in [
            ("space.icon", &space.icon),
            ("space.license", &space.license),
        ] {
            if let Some(value) = value {
                texts.push((key.into(), value, NAME_CHARS));
            }
        }
        for author in &space.authors {
            texts.push(("space.authors".into(), author, NAME_CHARS));
        }
        for tag in &space.tags {
            texts.push(("space.tags".into(), tag, NAME_CHARS));
        }
        if space.tags.len() > TAGS_CAP {
            out.push(format!("space.tags has more than {TAGS_CAP} tags."));
        }
        if space.tags.iter().any(|tag| tag.trim().is_empty()) {
            out.push("space.tags has an empty tag.".into());
        }
        for (name, lib) in &self.libs {
            texts.push(("libs".into(), name, ASK_CHARS));
            texts.push((format!("libs.{name}.path"), &lib.path, ASK_CHARS));
            for (key, value) in [("version", &lib.version), ("license", &lib.license)] {
                if let Some(value) = value {
                    texts.push((format!("libs.{name}.{key}"), value, NAME_CHARS));
                }
            }
        }
        for fs in &self.permissions.fs {
            texts.push(("permissions.fs.root".into(), &fs.root, ASK_CHARS));
        }
        for proc in &self.permissions.proc {
            texts.push(("permissions.proc.name".into(), &proc.name, NAME_CHARS));
            texts.push(("permissions.proc.program".into(), &proc.program, ASK_CHARS));
            for re in proc.args.iter().chain(proc.extra_args.iter()) {
                texts.push(("permissions.proc.args".into(), re, ASK_CHARS));
            }
            for name in &proc.env {
                texts.push(("permissions.proc.env".into(), name, NAME_CHARS));
            }
        }
        for key in self.settings.keys() {
            texts.push(("settings".into(), key, NAME_CHARS));
        }
        for (key, text, max) in texts {
            if let Some(why) = unreadable(text, max) {
                let shown: String = text.chars().filter(|c| !hidden(*c)).take(40).collect();
                out.push(format!("{key}: `{shown}` {why}"));
            }
        }
        // A description may have lines. Nothing else that is hidden.
        let description = space.description.replace(['\n', '\t'], " ");
        if let Some(why) = unreadable(&description, DESCRIPTION_CHARS) {
            out.push(format!("space.description {why}"));
        }
        if !plain(&self.space.entry) {
            out.push(format!(
                "space.entry `{}` must be a path inside the space.",
                self.space.entry
            ));
        }
        for (name, lib) in &self.libs {
            if name.is_empty()
                || name.starts_with('.')
                || name.starts_with('/')
                || name == "kubiq"
                || name.starts_with("kubiq/")
                || name.starts_with("kubiq:")
            {
                out.push(format!("libs.{name}: this name cannot be imported."));
            }
            if !plain(&lib.path) {
                out.push(format!(
                    "libs.{name}.path `{}` must be a path inside the space.",
                    lib.path
                ));
            }
            if let Some(sha) = &lib.sha256
                && (sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()))
            {
                out.push(format!("libs.{name}.sha256 must be 64 hex digits."));
            }
        }
        let hosts = self.permissions.http.as_ref().map_or(0, |h| h.hosts.len());
        let rows = hosts
            + self.web.connect.len()
            + self.web.resource.len()
            + self.permissions.fs.len()
            + self.permissions.proc.len()
            + self.permissions.kubiq.as_ref().map_or(0, |k| {
                usize::from(k.projects.is_some())
                    + usize::from(k.tasks.is_some())
                    + usize::from(k.agents.is_some())
            });
        if let Some(kubiq) = &self.permissions.kubiq {
            if kubiq.projects.is_none() {
                out.push("permissions.kubiq: `projects` is missing. Write `projects = \"current\"` or `projects = \"all\"`. It says which projects the space sees.".into());
            }
            let api = self.space.api.as_deref().and_then(crate::api::wanted);
            if let Some(api) = api.filter(|api| *api < (0, 2)) {
                out.push(format!(
                    "permissions.kubiq needs API 0.2, and space.api is `{}.{}`.",
                    api.0, api.1
                ));
            }
        }
        if rows > MAX_ASKS {
            out.push(format!(
                "The space asks for {rows} permissions. The limit is {MAX_ASKS}."
            ));
        }
        if let Some(http) = &self.permissions.http {
            for host in &http.hosts {
                if crate::grants::HostPattern::parse(host).is_none() {
                    out.push(format!("permissions.http.hosts: `{host}` is not a host. Write `api.example.com`, `*.example.com` or `localhost:8080`."));
                }
            }
        }
        for (list, origins, schemes) in [
            (
                "connect",
                &self.web.connect,
                &["https", "http", "wss", "ws"][..],
            ),
            ("resource", &self.web.resource, &["https", "http"][..]),
        ] {
            for origin in origins {
                if let Err(why) = web_origin(origin, schemes) {
                    out.push(format!("web.{list}: `{origin}` {why}"));
                }
            }
        }
        for fs in &self.permissions.fs {
            let ok = fs.root == "$project"
                || fs.root.starts_with("$project/")
                || fs.root == "$home"
                || fs.root.starts_with("$home/")
                || std::path::Path::new(&fs.root).is_absolute();
            if !ok || fs.root.split('/').any(|p| p == "..") {
                out.push(format!(
                    "permissions.fs: root `{}` must be `$project`, `$home/…` or an absolute path.",
                    fs.root
                ));
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for proc in &self.permissions.proc {
            if proc.name.is_empty() || !names.insert(&proc.name) {
                out.push(format!(
                    "permissions.proc: the name `{}` is empty or used twice.",
                    proc.name
                ));
            }
            if proc.args.len() > PROC_MAX_ARGS {
                out.push(format!(
                    "permissions.proc.{}: `args` has more than {} entries.",
                    proc.name, PROC_MAX_ARGS
                ));
            }
            if proc.program.is_empty() || proc.program.contains(char::is_whitespace) {
                out.push(format!("permissions.proc.{}: `program` is one program, with no arguments and no shell.", proc.name));
            }
            for re in proc.args.iter().chain(proc.extra_args.iter()) {
                if let Err(e) = arg_pattern(re) {
                    out.push(format!(
                        "permissions.proc.{}: `{re}` is not a regular expression: {e}",
                        proc.name
                    ));
                }
            }
            if proc.env.len() > PROC_ENV_CAP {
                out.push(format!(
                    "permissions.proc.{}: `env` has more than {PROC_ENV_CAP} names.",
                    proc.name
                ));
            }
            for name in proc.env.iter().filter(|n| !env_name(n)) {
                let shown: String = name.chars().filter(|c| !hidden(*c)).take(64).collect();
                out.push(format!(
                    "permissions.proc.{}: `env` may not name `{shown}`. A name ends with one of {}, or is one of {}.",
                    proc.name,
                    ENV_LAST_WORDS.map(|w| format!("_{w}")).join(", "),
                    ENV_NAMES.join(", ")
                ));
            }
        }
        if !MEMORY_MB.contains(&self.limits.memory_mb) {
            out.push(format!(
                "limits.memory_mb must be from {} to {}.",
                MEMORY_MB.start(),
                MEMORY_MB.end()
            ));
        }
        if !STEP_MS.contains(&self.limits.step_ms) {
            out.push(format!(
                "limits.step_ms must be from {} to {}.",
                STEP_MS.start(),
                STEP_MS.end()
            ));
        }
        for (key, value) in &self.settings {
            if value.is_table() || value.is_array() {
                out.push(format!(
                    "settings.{key} must be a string, a number or a boolean."
                ));
            }
        }
        out
    }
}

/// Why a manifest that does not parse is not for this build, or `None`. A later version may have keys
/// that this one does not know, and then the version is what the author must read.
fn of_another_version(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    let version = table.get("manifest")?.as_integer()?;
    if version != VERSION as i64 {
        return Some(unsupported(version));
    }
    let api = table.get("space")?.get("api")?.as_str()?;
    crate::api::wanted(api)?;
    crate::api::pick(crate::api::lines(), Some(api)).err()
}

fn unsupported(version: i64) -> String {
    format!("manifest = {version} is not supported. This build reads version {VERSION}.")
}

/// Check one entry of `[web]`. It goes into the policy header of a page as it is written, so it
/// must be one exact origin: no wildcard, no scheme alone, no path and no other policy text.
fn web_origin(origin: &str, schemes: &[&str]) -> Result<(), String> {
    let example = "is not an origin. Write `https://api.example.com` or `http://localhost:8080`.";
    let (scheme, rest) = origin.split_once("://").ok_or(example)?;
    if !schemes.contains(&scheme) {
        return Err(format!("must start with one of: {}.", schemes.join(", ")));
    }
    let (host, port) = match rest.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']').ok_or(example)?;
            host.parse::<std::net::Ipv6Addr>().map_err(|_| example)?;
            let port = match after {
                "" => None,
                after => Some(after.strip_prefix(':').ok_or(example)?),
            };
            (host, port)
        }
        None => {
            let (host, port) = match rest.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (rest, None),
            };
            let label = |l: &str| {
                !l.is_empty()
                    && l.len() <= 63
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            };
            if host.len() > 253 || !host.split('.').all(label) {
                return Err(example.into());
            }
            // A browser reads `127.1`, `0x7f000001` and `2130706433` as addresses. Only the plain
            // form is accepted, so the loopback check below sees every address.
            if crate::grants::odd_number(host) {
                return Err(example.into());
            }
            (host, port)
        }
    };
    if let Some(port) = port
        && (port.starts_with('0')
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err())
    {
        return Err(example.into());
    }
    let loopback = host == "localhost"
        || host.ends_with(".localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| {
            let v4 = match ip {
                std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map(std::net::IpAddr::V4),
                v4 => Some(v4),
            };
            ip.is_loopback()
                || ip.is_unspecified()
                || v4.is_some_and(|ip| ip.is_loopback() || ip.is_unspecified())
        });
    if loopback && port.is_none() {
        return Err("is this machine. Add the exact port, for example `:8080`.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::web_origin;

    #[test]
    fn a_space_has_a_few_tags_and_one_side_to_open_on() {
        let head = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\n";
        let read = |more: &str| Manifest::parse(&format!("{head}{more}"));
        let plain = read("").unwrap();
        assert!(plain.space.pane.is_centre() && plain.space.tags.is_empty());
        // A key that is not set changes no text, so the answers of the user stay.
        let text = serde_json::to_string(&plain).unwrap();
        assert!(!text.contains("tags") && !text.contains("pane"));

        let full = read("tags = [\"docker\", \"logs\"]\npane = \"right\"").unwrap();
        assert_eq!(full.space.tags, ["docker", "logs"]);
        assert_eq!(full.space.pane, Pane::Right);
        assert!(read("pane = \"top\"").is_err());
        assert!(read("tags = [\" \"]").is_err());
        let many = vec!["\"t\""; TAGS_CAP + 1].join(", ");
        assert!(read(&format!("tags = [{many}]")).is_err());
    }

    #[test]
    fn a_web_entry_is_one_exact_origin() {
        let ok = |o: &str| web_origin(o, &["https", "http", "wss", "ws"]).is_ok();
        for yes in [
            "https://api.example.com",
            "https://api.example.com:8443",
            "wss://live.example.com",
            "http://localhost:8080",
            "http://127.0.0.1:9000",
            "http://[::1]:9000",
            "http://192.168.1.4",
        ] {
            assert!(ok(yes), "{yes}");
        }
        for no in [
            "*",
            "https:",
            "https://",
            "https://*",
            "https://*.example.com",
            "https://example.com/",
            "https://example.com/path",
            "https://user@example.com",
            "https://example.com; script-src *",
            "https://example.com 'unsafe-eval'",
            "https://example.com:*",
            "https://example.com:0",
            "https://example.com:99999",
            "data:",
            "file:///etc",
            "ftp://example.com",
            "http://localhost",
            "http://app.localhost",
            "http://127.0.0.1",
            "http://127.9.9.9",
            "http://127.1",
            "http://2130706433",
            "http://0x7f000001",
            "http://0.0.0.0",
            "http://[::1]",
            "http://[::ffff:127.0.0.1]",
            "'self'",
            "",
        ] {
            assert!(!ok(no), "{no}");
        }
    }
}
