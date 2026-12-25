//! From the manifest's asks to consent rows, and the answers a person gave.
//!
//! A stored answer holds a hash of the whole ask. An edited ask (another argument expression,
//! another program) has another hash, so the old answer does not count and the host asks again.
//! The hash also holds the source of the code (`Bundle::identity`: for a signed package its signer and
//! its id, so an update that asks the same is not asked again) and, for an ask that names
//! `$project`, the real path of the project. So an answer counts for one source and one project.

#[cfg(feature = "engine")]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

#[cfg(feature = "engine")]
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::manifest::{Access, Manifest, ReadOnly, Scope, Web};
use crate::permissions::{Grant, PermissionRow, Risk};
use crate::scopes::SpaceScope;

pub const FILE: &str = "grants.json";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// One entry of `[permissions.http].hosts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPattern {
    /// Lower case, without the `*.` of a wildcard and without the brackets of an IPv6 literal.
    pub host: String,
    pub wildcard: bool,
    pub port: Option<u16>,
}

impl HostPattern {
    pub fn parse(text: &str) -> Option<HostPattern> {
        let text = text.trim().to_ascii_lowercase();
        let (wildcard, rest) = match text.strip_prefix("*.") {
            Some(r) => (true, r),
            None => (false, text.as_str()),
        };
        let (host, port) = if let Some(r) = rest.strip_prefix('[') {
            let (h, after) = r.split_once(']')?;
            h.parse::<std::net::Ipv6Addr>().ok()?;
            let port = match after.strip_prefix(':') {
                Some(p) => Some(p.parse().ok()?),
                None if after.is_empty() => None,
                None => return None,
            };
            (h.to_string(), port)
        } else {
            match rest.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p.parse().ok()?)),
                None => (rest.to_string(), None),
            }
        };
        let ok = !host.is_empty()
            && !odd_number(&host)
            && (host.contains(':')
                || host.split('.').all(|l| {
                    !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                }));
        if !ok || (wildcard && (host.parse::<IpAddr>().is_ok() || !host.contains('.'))) {
            return None;
        }
        Some(HostPattern {
            host,
            wildcard,
            port,
        })
    }

    /// `port` is the port of the request, after the scheme's default.
    pub fn matches(&self, host: &str, port: u16, default_port: u16) -> bool {
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let host_ok = if self.wildcard {
            host.strip_suffix(&self.host)
                .is_some_and(|p| p.ends_with('.') && p.len() > 1)
        } else {
            host == self.host
        };
        host_ok && port == self.port.unwrap_or(default_port)
    }

    /// The pattern names this machine or a private network on purpose. Only such a pattern lets a
    /// request reach a loopback, private or link-local address.
    pub fn local(&self) -> bool {
        !self.wildcard
            && (self.host == "localhost"
                || self
                    .host
                    .parse::<IpAddr>()
                    .map(|ip| !public(ip))
                    .unwrap_or(false))
    }
}

/// True for a host that reads as a number and is not a plain address: `127.1`, `2130706433`,
/// `0x7f.0.0.1`, `0177.0.0.1`. The system and a proxy turn such a text into an address by rules of
/// their own, so the check of the written host would check another machine than the request meets.
pub fn odd_number(host: &str) -> bool {
    if host.parse::<IpAddr>().is_ok() {
        return false;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    let last = host.rsplit('.').next().unwrap_or(host);
    let hex = last
        .strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|r| r.chars().all(|c| c.is_ascii_hexdigit()));
    hex || (!last.is_empty() && last.chars().all(|c| c.is_ascii_digit()))
}

/// False for an address that is loopback, private, link-local, unspecified, shared or multicast.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// Who asks, and for which project. Both are part of the hash of an ask.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asker {
    /// `Bundle::identity`: the signer and the id of a signed package, the hash of another package, or
    /// the real path of a folder.
    pub source: String,
    /// The real path of `$project`.
    pub project: Option<PathBuf>,
    /// The version that wants to start and the newest one that ran, when that one is newer.
    pub older: Option<(String, String)>,
}

/// The key of the row that asks for the start of an older version. It is no power: a no to it means
/// that the space does not start.
pub const OLDER: &str = "version:older";

/// The key of the ask to run pages in the browser of the system.
pub const LIVE: &str = "web:live";

impl Asker {
    pub fn new(source: String, project: Option<&Path>) -> Asker {
        Asker {
            source,
            // A project that is not there cannot be read either, so its written path is enough.
            project: project.map(|p| p.canonicalize().unwrap_or_else(|_| p.to_path_buf())),
            older: None,
        }
    }
}

/// The keys of the consent rows of a `[permissions.kubiq]` table.
pub fn projects_key(scope: Scope) -> &'static str {
    match scope {
        Scope::Current => "kubiq:projects:current",
        Scope::All => "kubiq:projects:all",
    }
}
pub fn tasks_key(access: Access) -> &'static str {
    match access {
        Access::Read => "kubiq:tasks:read",
        Access::Write => "kubiq:tasks:write",
    }
}
pub fn agents_key(access: ReadOnly) -> &'static str {
    match access {
        ReadOnly::Read => "kubiq:agents:read",
    }
}

/// Every permission the manifest asks for, in a stable order.
pub fn asks(manifest: &Manifest, asker: &Asker) -> Vec<PermissionRow> {
    let ask = |key, namespace: &str, text, risk, whole: &serde_json::Value| {
        let project = (namespace == "fs" && whole[1].as_str().is_some_and(in_project))
            .then(|| asker.project.as_ref().map(|p| p.to_string_lossy()));
        let all = serde_json::json!([whole, asker.source, project]);
        PermissionRow {
            key,
            namespace: namespace.into(),
            text,
            risk,
            scopes: Vec::new(),
            program: None,
            hash: sha256_hex(all.to_string().as_bytes())[..32].to_string(),
            answered: None,
        }
    };
    let mut out: Vec<PermissionRow> = Vec::new();
    if let Some((this, newest)) = &asker.older {
        out.push(ask(
            OLDER.into(),
            "version",
            format!("Start version {this}. Version {newest} ran here before. An older version can have faults that the newer one repaired."),
            Risk::High,
            &serde_json::json!(["version", this, newest]),
        ));
    }
    if let Some(http) = &manifest.permissions.http {
        for host in &http.hosts {
            let local = HostPattern::parse(host).map(|p| p.local()).unwrap_or(false);
            let text = if local {
                format!(
                    "Send HTTP requests to {host}, which is on this machine or its private network."
                )
            } else {
                format!("Send HTTP requests to {host}.")
            };
            let risk = if local { Risk::High } else { Risk::Medium };
            out.push(ask(
                format!("http:{host}"),
                "http",
                text,
                risk,
                &serde_json::json!(["http", host]),
            ));
        }
    }
    // A page that reaches an address can send it anything the script tells the page, so `[web]` is
    // a network permission like `[permissions.http]`.
    let web = &manifest.web;
    for (kind, verb, origins) in [
        ("connect", "send data to", &web.connect),
        (
            "resource",
            "load pictures, fonts and media from",
            &web.resource,
        ),
    ] {
        for origin in origins {
            out.push(ask(
                format!("web:{kind}:{origin}"),
                "web",
                format!("Let its pages {verb} {origin}."),
                Risk::Medium,
                &serde_json::json!(["web", kind, origin]),
            ));
        }
    }
    if web.live {
        out.push(ask(
            LIVE.into(),
            "web",
            "Run its pages in a browser inside the window. The browser of the system guards them less than the pictures that Kubiq uses otherwise.".into(),
            Risk::Medium,
            &serde_json::json!([LIVE]),
        ));
    }
    for fs in &manifest.permissions.fs {
        let mode = if fs.write { "write" } else { "read" };
        let text = if fs.write {
            format!("Read and write files under {}.", fs.root)
        } else {
            format!("Read files under {}.", fs.root)
        };
        // A read of the project is what most spaces are for. A read of the home folder or of an
        // absolute path reaches keys and tokens, so it is not an answer to give by default.
        let risk = if fs.write || !in_project(&fs.root) {
            Risk::High
        } else {
            Risk::Medium
        };
        out.push(ask(
            format!("fs:{}:{mode}", fs.root),
            "fs",
            text,
            risk,
            &serde_json::json!(["fs", fs.root, fs.write]),
        ));
    }
    if let Some(kubiq) = &manifest.permissions.kubiq {
        // Where the space can send what it reads. It is a part of the ask, so a new address asks again.
        let http = manifest.permissions.http.iter().flat_map(|h| &h.hosts);
        let out_to: Vec<&String> = http.chain(&web.connect).chain(&web.resource).collect();
        let leak = |what: &str| match out_to.as_slice() {
            [] => String::new(),
            [one] => format!(" With its network permission it can send {what} to {one}."),
            [one, rest @ ..] => format!(
                " With its network permissions it can send {what} to {one} and {} more.",
                rest.len()
            ),
        };
        let all = kubiq.projects == Some(Scope::All);
        let of = match all {
            true => "every project",
            false => "the project that this window shows, also after you switch to another one",
        };
        if let Some(scope) = kubiq.projects {
            let text = match scope {
                Scope::Current => format!("See the name and the state of {of}."),
                Scope::All => "See the name and the state of every project in Kubiq.".into(),
            };
            out.push(ask(
                projects_key(scope).into(),
                "kubiq",
                format!("{text}{}", leak("the names")),
                if all { Risk::Medium } else { Risk::Low },
                &serde_json::json!(["kubiq", "projects", scope, out_to]),
            ));
        }
        if let Some(access) = kubiq.tasks {
            let (verb, more, risk) = match access {
                Access::Read => ("See", "", Risk::Medium),
                Access::Write => (
                    "See and change",
                    " It can change tasks that your agents read, so it can tell an agent what to do. It cannot delete a task.",
                    Risk::High,
                ),
            };
            out.push(ask(
                tasks_key(access).into(),
                "kubiq",
                format!("{verb} the tasks of {of}.{more}{}", leak("the titles")),
                risk,
                &serde_json::json!(["kubiq", "tasks", access, all, out_to]),
            ));
        }
        if let Some(access) = kubiq.agents {
            out.push(ask(
                agents_key(access).into(),
                "kubiq",
                format!(
                    "See the agents of {of}: their names, what they do now and on which task. Not what they say.{}",
                    leak("this")
                ),
                Risk::Medium,
                &serde_json::json!(["kubiq", "agents", access, all, out_to]),
            ));
        }
    }
    for proc in &manifest.permissions.proc {
        let mut text = format!("Run the program `{}`", proc.program);
        if proc.args.is_empty() && proc.extra_args.is_none() {
            text.push_str(" with no arguments.");
        } else {
            text.push_str(" with arguments that match: ");
            text.push_str(
                &proc
                    .args
                    .iter()
                    .map(|a| format!("`{a}`"))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            if let Some(extra) = &proc.extra_args {
                text.push_str(&format!(" then any number of `{extra}`"));
            }
            text.push('.');
        }
        if proc.stream {
            text.push_str(" It may run with no time limit, until the space closes.");
        }
        if !proc.env.is_empty() {
            let names: Vec<String> = proc.env.iter().map(|n| format!("`{n}`")).collect();
            text.push_str(&format!(
                " It gets the value of {} from your environment.",
                names.join(", ")
            ));
        }
        let whole = serde_json::to_value(proc).unwrap_or_default();
        let key = format!("proc:{}", proc.name);
        out.push(PermissionRow {
            program: Some(proc.program.clone()),
            ..ask(key, "proc", text, Risk::High, &whole)
        });
    }
    for row in &mut out {
        row.scopes = scopes_of(manifest, &row.key);
    }
    out
}

/// The scopes behind the row `key`.
fn scopes_of(manifest: &Manifest, key: &str) -> Vec<SpaceScope> {
    use SpaceScope::*;
    let (namespace, rest) = key.split_once(':').unwrap_or((key, ""));
    match namespace {
        "http" => vec![Http],
        "web" if key == LIVE => vec![WebLive],
        "web" => vec![Web],
        "fs" if rest.ends_with(":write") => vec![FsRead, FsWrite],
        "fs" => vec![FsRead],
        "proc" => {
            let stream = |p: &&crate::manifest::Proc| p.name == rest && p.stream;
            match manifest.permissions.proc.iter().any(|p| stream(&p)) {
                true => vec![Proc, ProcStream],
                false => vec![Proc],
            }
        }
        "kubiq" => {
            let mut out = vec![Projects];
            let kubiq = manifest.permissions.kubiq.as_ref();
            if kubiq.is_some_and(|k| k.projects == Some(Scope::All)) {
                out.push(ProjectsAll);
            }
            match rest {
                "tasks:read" => out.push(TasksRead),
                "tasks:write" => out.extend([TasksRead, TasksWrite]),
                "agents:read" => out.push(AgentsRead),
                _ => {}
            }
            out
        }
        _ => Vec::new(),
    }
}

/// Does this root of `[[permissions.fs]]` lie in the project?
fn in_project(root: &str) -> bool {
    root == "$project" || root.starts_with("$project/")
}

#[cfg(feature = "engine")]
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Stored {
    allow: bool,
    hash: String,
}

/// What the host does with an ask that has no stored answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Policy {
    /// Send `Event::Consent` and wait.
    #[default]
    Ask,
    /// Headless tests: every ask of the manifest is granted, and nothing is stored.
    AllowAll,
    DenyAll,
}

/// The answers for one space, for one run.
#[derive(Debug, Clone, Default)]
pub struct Grants {
    pub asks: Vec<PermissionRow>,
    allowed: BTreeSet<String>,
    denied: BTreeSet<String>,
    /// The scopes that the settings turned off. They stand above every answer.
    off: BTreeSet<SpaceScope>,
}

impl Grants {
    #[cfg(feature = "engine")]
    /// Read the stored answers of `dir` against what the manifest asks for `asker`.
    pub fn load(manifest: &Manifest, dir: &Path, policy: Policy, asker: &Asker) -> Grants {
        let asks = asks(manifest, asker);
        let mut grants = Grants {
            asks,
            ..Default::default()
        };
        match policy {
            Policy::AllowAll => {
                grants.allowed = grants.asks.iter().map(|a| a.key.clone()).collect()
            }
            Policy::DenyAll => grants.denied = grants.asks.iter().map(|a| a.key.clone()).collect(),
            Policy::Ask => {
                let stored: BTreeMap<String, Stored> = std::fs::read(dir.join(FILE))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                for a in &grants.asks {
                    match stored.get(&a.key) {
                        Some(s) if s.hash == a.hash && s.allow => {
                            grants.allowed.insert(a.key.clone());
                        }
                        Some(s) if s.hash == a.hash => {
                            grants.denied.insert(a.key.clone());
                        }
                        _ => {}
                    }
                }
            }
        }
        grants
    }

    /// The rows nobody has answered.
    pub fn open(&self) -> Vec<PermissionRow> {
        self.asks
            .iter()
            .filter(|a| self.off_by(a).is_none())
            .filter(|a| !self.allowed.contains(&a.key) && !self.denied.contains(&a.key))
            .cloned()
            .collect()
    }

    /// Take the scopes of `off` away. The stored answers stay, for the day when they are on again.
    pub fn turn_off(&mut self, off: BTreeSet<SpaceScope>) {
        self.off = off;
    }

    /// Is this scope off in the settings?
    pub fn is_off(&self, scope: SpaceScope) -> bool {
        self.off.contains(&scope)
    }

    /// The scope that keeps this row off.
    fn off_by(&self, row: &PermissionRow) -> Option<SpaceScope> {
        row.scopes.iter().copied().find(|s| self.off.contains(s))
    }

    /// What a space hears about each scope: `off`, `granted`, `denied` or `not-asked`.
    pub fn scope_states(&self) -> serde_json::Value {
        let state = |scope: SpaceScope| {
            let mut rows = self
                .asks
                .iter()
                .filter(|a| a.scopes.contains(&scope))
                .peekable();
            match () {
                _ if self.off.contains(&scope) => "off",
                // A click of the user is what it needs, and no row.
                _ if scope == SpaceScope::Clipboard => "granted",
                _ if rows.peek().is_none() => "not-asked",
                _ if rows.any(|a| self.allowed(&a.key)) => "granted",
                _ => "denied",
            }
        };
        serde_json::Value::Array(
            crate::scopes::ALL
                .iter()
                .map(|i| serde_json::json!({"id": i.id, "state": state(i.scope)}))
                .collect(),
        )
    }

    /// Make every row open again, with the answer that counted until now.
    pub fn reopen(&mut self) {
        // The card does not show a row that is off, so its answer stays.
        let hidden: BTreeSet<String> = self
            .asks
            .iter()
            .filter(|a| self.off_by(a).is_some())
            .map(|a| a.key.clone())
            .collect();
        for row in &mut self.asks {
            row.answered = match () {
                _ if self.allowed.contains(&row.key) => Some(true),
                _ if self.denied.contains(&row.key) => Some(false),
                _ => None,
            };
        }
        self.allowed.retain(|key| hidden.contains(key));
        self.denied.retain(|key| hidden.contains(key));
    }

    /// Is one of these the answer to another ask than the open one of its key? A reload can change
    /// the asks while a card is on the screen.
    pub fn stale(&self, answers: &[Grant]) -> bool {
        let open = self.open();
        answers
            .iter()
            .any(|g| open.iter().any(|r| r.key == g.key && r.hash != g.hash))
    }

    #[cfg(feature = "engine")]
    /// Take the answers of a consent card. A row with no answer to exactly this ask is denied. With
    /// `remember` the answers go to `dir`, beside the ones already there.
    pub fn answer(&mut self, answers: &[Grant], remember: bool, dir: &Path) -> std::io::Result<()> {
        for row in self.open() {
            let allow = answers
                .iter()
                .any(|g| g.key == row.key && g.hash == row.hash && g.allow);
            if allow {
                self.allowed.insert(row.key);
            } else {
                self.denied.insert(row.key);
            }
        }
        // A space that does not start leaves the stored answers as they are. To keep a no to an older
        // version would also take away the question the next time.
        if !remember || self.refused_start() {
            return Ok(());
        }
        let stored: BTreeMap<&str, Stored> = self
            .asks
            .iter()
            .filter(|a| self.allowed.contains(&a.key) || self.denied.contains(&a.key))
            .map(|a| {
                let allow = self.allowed.contains(&a.key);
                (
                    a.key.as_str(),
                    Stored {
                        allow,
                        hash: a.hash.clone(),
                    },
                )
            })
            .collect();
        std::fs::create_dir_all(dir)?;
        crate::powers::write_atomic(&dir.join(FILE), &serde_json::to_vec_pretty(&stored)?)
    }

    /// Did the person say no to an older version?
    pub fn refused_start(&self) -> bool {
        self.denied.contains(OLDER)
    }

    pub fn allowed(&self, key: &str) -> bool {
        let row = || self.asks.iter().find(|a| a.key == key);
        self.allowed.contains(key)
            && (self.off.is_empty() || row().is_none_or(|a| self.off_by(a).is_none()))
    }

    /// Did the user allow exactly this ask? One with another hash is another ask.
    pub fn covers(&self, row: &PermissionRow) -> bool {
        self.allowed(&row.key)
            && self
                .asks
                .iter()
                .any(|a| a.key == row.key && a.hash == row.hash)
    }

    /// True when the manifest asks for this key. A call it does not cover says "add it", and a
    /// call the user refused says "it was denied".
    pub fn asked(&self, key: &str) -> bool {
        self.asks.iter().any(|a| a.key == key)
    }

    /// The part of `[web]` that the user granted, for the policy of a page.
    pub fn web(&self, web: &Web) -> Web {
        let keep = |kind: &str, origins: &[String]| {
            origins
                .iter()
                .filter(|o| self.allowed(&format!("web:{kind}:{o}")))
                .cloned()
                .collect()
        };
        Web {
            connect: keep("connect", &web.connect),
            resource: keep("resource", &web.resource),
            live: web.live && self.allowed(LIVE),
        }
    }

    /// For the inspector.
    pub fn report(&self) -> serde_json::Value {
        serde_json::Value::Array(
            self.asks
                .iter()
                .map(|a| {
                    let state = if self.off_by(a).is_some() {
                        "off"
                    } else if self.allowed.contains(&a.key) {
                        "allowed"
                    } else if self.denied.contains(&a.key) {
                        "denied"
                    } else {
                        "open"
                    };
                    serde_json::json!({"key": a.key, "text": a.text, "risk": a.risk, "state": state})
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Http, Proc};

    fn manifest() -> Manifest {
        let mut m = Manifest::default();
        m.permissions.http = Some(Http {
            hosts: vec!["api.example.com".into()],
        });
        m.permissions.proc.push(Proc {
            name: "get".into(),
            program: "kubectl".into(),
            args: vec!["get".into(), "pods|svc".into()],
            ..Default::default()
        });
        m
    }

    #[test]
    fn host_patterns() {
        let p = HostPattern::parse("*.example.com").unwrap();
        assert!(p.matches("a.example.com", 443, 443));
        assert!(!p.matches("example.com", 443, 443));
        assert!(!p.matches("badexample.com", 443, 443));
        assert!(!p.matches("a.example.com", 8443, 443));
        let p = HostPattern::parse("localhost:8080").unwrap();
        assert!(p.matches("LOCALHOST", 8080, 80) && p.local());
        assert!(!p.matches("localhost", 80, 80));
        assert!(HostPattern::parse("[::1]:9000").unwrap().local());
        assert!(HostPattern::parse("http://x").is_none());
        assert!(HostPattern::parse("*.com").is_none());
        assert!(HostPattern::parse("a b").is_none());
        for odd in [
            "127.1",
            "2130706433",
            "0x7f.0.0.1",
            "0177.0.0.1",
            "0",
            "a.0x7f",
            "*.0.1",
        ] {
            assert!(HostPattern::parse(odd).is_none(), "{odd}");
        }
        assert!(odd_number("127.0.0.1.") && !odd_number("127.0.0.1") && !odd_number("::1"));
        assert!(!odd_number("1.example.com") && !odd_number("0xyz"));
        assert!(!public("169.254.169.254".parse().unwrap()));
        assert!(!public("::ffff:10.0.0.1".parse().unwrap()));
        assert!(public("93.184.216.34".parse().unwrap()));
    }

    #[test]
    fn a_changed_ask_is_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = manifest();
        let me = Asker::default();
        let mut g = Grants::load(&m, dir.path(), Policy::Ask, &me);
        assert_eq!(g.open().len(), 2);
        let all: Vec<Grant> = g.open().iter().map(|r| r.answer(true)).collect();
        g.answer(&all, true, dir.path()).unwrap();
        assert!(g.open().is_empty() && g.allowed("proc:get"));

        let g = Grants::load(&m, dir.path(), Policy::Ask, &me);
        assert!(g.open().is_empty() && g.allowed("http:api.example.com"));

        // The same name with a wider expression is another ask.
        m.permissions.proc[0].args[1] = ".*".into();
        let g = Grants::load(&m, dir.path(), Policy::Ask, &me);
        assert!(g.stale(&all), "an answer to the old ask met the new one");
        assert_eq!(
            g.open().iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            vec!["proc:get"]
        );
        assert!(!g.allowed("proc:get"));
    }

    #[test]
    fn an_unanswered_row_is_denied_and_not_remembered_without_the_flag() {
        let dir = tempfile::tempdir().unwrap();
        let m = manifest();
        let me = Asker::default();
        let mut g = Grants::load(&m, dir.path(), Policy::Ask, &me);
        let rows = g.open();
        let get = rows.iter().find(|r| r.key == "proc:get").unwrap();
        g.answer(&[get.answer(true)], false, dir.path()).unwrap();
        assert!(g.allowed("proc:get") && !g.allowed("http:api.example.com") && g.open().is_empty());
        let again = Grants::load(&m, dir.path(), Policy::Ask, &me);
        assert_eq!(again.open().len(), 2);
    }
}
