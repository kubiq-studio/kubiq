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

use crate::manifest::{Access, AgentAccess, Manifest, Scope, Web};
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
/// The row of `[web] webgl = true`.
pub const WEBGL: &str = "web:webgl";
/// The row of `[ui] nsh = true`.
pub const NSH: &str = "ui:nsh";
/// What `ui.nsh` throws without that permission.
pub const NSH_REFUSED: &str = "ui.nsh: the permission `ui:nsh` is not granted.";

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
pub fn agents_key(access: AgentAccess) -> &'static str {
    match access {
        AgentAccess::Read => "kubiq:agents:read",
        AgentAccess::Message => "kubiq:agents:message",
    }
}

/// The keys of the consent rows of API 0.5.
pub const PICK: &str = "pick:files";
pub const AGENTS_CHAT: &str = "agents:chat";
pub const AGENTS_HEADLESS: &str = "agents:headless";
/// And of API 0.6.
pub const CHANNEL_FUNCTIONS: &str = "channel:functions";
pub const CHANNEL_EVENTS: &str = "channel:events";
pub fn connection_key(provider: &str, access: Access) -> String {
    match access {
        Access::Read => format!("connections:{provider}:read"),
        Access::Write => format!("connections:{provider}:write"),
    }
}
pub fn secret_key(name: &str) -> String {
    format!("secrets:{name}")
}
pub fn oidc_key(name: &str) -> String {
    format!("oidc:{name}")
}
pub fn shell_key(name: &str) -> String {
    format!("shell:{name}")
}
/// The tools of one server that only read are one row, and the others are another one.
pub fn tools_key(server: &str, reads: bool) -> String {
    format!("tools:{server}:{}", if reads { "read" } else { "write" })
}

/// `a`, `b` and `c`, for a card.
fn listed(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    names.join(", ")
}

/// The server of the browser of Kubiq.
const BROWSER: &str = "kubiq-browser";

/// The card names this many places where data can go.
const OUTLETS_SHOWN: usize = 5;

/// Where a space can send what it reads: the hosts of its manifest, its connections and the sites of
/// the browser.
struct Outlets(Vec<String>);

impl Outlets {
    /// `but` is a connection, a server or the key of a sign-in that does not count, because the row
    /// is about it.
    fn of(manifest: &Manifest, but: Option<&str>) -> Outlets {
        let p = &manifest.permissions;
        let http = p.http.iter().flat_map(|h| &h.hosts);
        let hosts = http
            .chain(&manifest.web.connect)
            .chain(&manifest.web.resource);
        let connections = (p.connections.iter())
            .filter(|c| Some(c.provider.as_str()) != but)
            .map(|c| format!("the {} connection", c.provider));
        let browser = (p.tools.iter())
            .filter(|t| t.server == BROWSER && but != Some(BROWSER))
            .map(|_| "each allowed site in the browser".to_string());
        // A sign-in page gets texts of the script in its address.
        let sign_in = (p.oidc.iter())
            .filter(|o| Some(oidc_key(&o.name).as_str()) != but)
            .flat_map(|o| &o.hosts);
        let channel = p.channel.as_ref().filter(|c| c.functions || c.events);
        let agents = channel.map(|_| "the agents that use this space".to_string());
        let all = hosts.cloned().chain(connections).chain(browser);
        Outlets(all.chain(sign_in.cloned()).chain(agents).collect())
    }

    /// The first [`OUTLETS_SHOWN`] places by name, each one time, and the number of the others.
    fn leak(&self, what: &str) -> String {
        let mut names: Vec<&str> = Vec::new();
        for name in &self.0 {
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let more = names.len().saturating_sub(OUTLETS_SHOWN);
        names.truncate(OUTLETS_SHOWN);
        let more = (more > 0).then(|| format!("{more} more"));
        let last = more.or_else(|| names.pop().map(str::to_string));
        match (names.as_slice(), last) {
            (_, None) => String::new(),
            ([], Some(last)) => format!(" {what} can go to {last}."),
            (names, Some(last)) => {
                format!(" {what} can go to {} and {last}.", names.join(", "))
            }
        }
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
            description: None,
            risk,
            scopes: Vec::new(),
            program: None,
            hash: sha256_hex(all.to_string().as_bytes())[..32].to_string(),
            answered: None,
            again: false,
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
                format!("Let HTML pages {verb} {origin}."),
                Risk::Medium,
                &serde_json::json!(["web", kind, origin]),
            ));
        }
    }
    if web.live {
        out.push(ask(
            LIVE.into(),
            "web",
            "Run HTML pages in a browser inside the window. This has less protection than the pictures that Kubiq uses otherwise.".into(),
            Risk::Medium,
            &serde_json::json!([LIVE]),
        ));
    }
    if web.webgl {
        out.push(ask(
            WEBGL.into(),
            "web",
            "Let HTML pages use the graphics card, for WebGL. This has less protection than pages without it.".into(),
            Risk::Medium,
            &serde_json::json!([WEBGL]),
        ));
    }
    if manifest.ui.nsh {
        out.push(ask(
            NSH.into(),
            "ui",
            "Run views of the space inside Kubiq. This has less protection than forms and HTML pages. A view has no access to files, programs or the network.".into(),
            Risk::Medium,
            &serde_json::json!([NSH]),
        ));
    }
    for fs in &manifest.permissions.fs {
        let mode = if fs.write { "write" } else { "read" };
        let text = if fs.write {
            format!("Read and write files under `{}`.", fs.root)
        } else {
            format!("Read files under `{}`.", fs.root)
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
        let outlets = Outlets::of(manifest, None);
        let (out_to, leak) = (&outlets.0, |what: &str| outlets.leak(what));
        let all = kubiq.projects == Some(Scope::All);
        let of = match all {
            true => "every project",
            false => {
                "the project that this window shows, also after a switch to another one, and of each project that you select"
            }
        };
        if let Some(scope) = kubiq.projects {
            let text = match scope {
                Scope::Current => format!("See the name and the state of {of}."),
                Scope::All => "See the name and the state of every project in Kubiq.".into(),
            };
            out.push(ask(
                projects_key(scope).into(),
                "kubiq",
                format!("{text}{}", leak("This data")),
                if all { Risk::Medium } else { Risk::Low },
                &serde_json::json!(["kubiq", "projects", scope, out_to]),
            ));
        }
        if let Some(access) = kubiq.tasks {
            let (verb, more, risk) = match access {
                Access::Read => ("See", "", Risk::Medium),
                Access::Write => (
                    "See and change",
                    " Agents that read a changed task can follow its text. No task can be deleted.",
                    Risk::High,
                ),
            };
            out.push(ask(
                tasks_key(access).into(),
                "kubiq",
                format!("{verb} the tasks of {of}.{}{more}", leak("This data")),
                risk,
                &serde_json::json!(["kubiq", "tasks", access, all, out_to]),
            ));
        }
        if let Some(access) = kubiq.agents {
            let (more, risk) = match access {
                AgentAccess::Read => ("", Risk::Medium),
                AgentAccess::Message => (
                    " Send texts to an agent that you select, and stop its turn. The agent acts on such a text as if you wrote it.",
                    Risk::High,
                ),
            };
            out.push(ask(
                agents_key(access).into(),
                "kubiq",
                format!(
                    "See the agents of {of}: their names, what they do now and on which task. Not their conversations.{}{more}",
                    leak("This data")
                ),
                risk,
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
        text.push_str(&how_it_runs(proc.stream, &proc.env));
        let whole = serde_json::to_value(proc).unwrap_or_default();
        let key = format!("proc:{}", proc.name);
        out.push(PermissionRow {
            program: Some(proc.program.clone()),
            ..ask(key, "proc", text, Risk::High, &whole)
        });
    }
    asks_0_5(manifest, &ask, &mut out);
    for row in &mut out {
        row.scopes = scopes_of(manifest, &row.key);
    }
    out
}

/// The rows of the tables that API 0.5 and 0.6 brought. Each hash holds the whole table, and the places
/// where the space can send what it gets.
fn asks_0_5(
    manifest: &Manifest,
    ask: &dyn Fn(String, &str, String, Risk, &serde_json::Value) -> PermissionRow,
    out: &mut Vec<PermissionRow>,
) {
    let p = &manifest.permissions;
    let outlets = Outlets::of(manifest, None);
    for c in &p.connections {
        let (provider, key) = (&c.provider, connection_key(&c.provider, c.access));
        let to = Outlets::of(manifest, Some(provider));
        let (mut text, risk) = match c.access {
            Access::Read => (
                format!(
                    "Read with one of your {provider} connections, also keys and secrets that this account can read at the service. You select the connection at the first use. The credential stays in Kubiq."
                ),
                Risk::Medium,
            ),
            Access::Write => (
                format!(
                    "Read and change with one of your {provider} connections. You select the connection at the first use. This allows all that the connection can do, also delete and create new keys. The credential stays in Kubiq."
                ),
                Risk::High,
            ),
        };
        if !c.paths.is_empty() {
            text.push_str(&format!(" Only paths that match: {}.", listed(&c.paths)));
        }
        text.push_str(&to.leak("Data of this connection"));
        out.push(ask(
            key,
            "connections",
            text,
            risk,
            &serde_json::json!(["connections", c, to.0]),
        ));
    }
    for secret in &p.secrets {
        let (more, risk) = match secret.body {
            true => (
                " The value can also go into the body of a request. A service can keep that as a text, and a later answer can then bring the value back.",
                Risk::High,
            ),
            false => ("", Risk::Medium),
        };
        let row = ask(
            secret_key(&secret.name),
            "secrets",
            format!(
                "Store the secret `{}` in Kubiq and send it to {}. The script gets no value, and Kubiq removes the value from an answer that repeats it. A service that received the value can use it.{more}",
                secret.name,
                secret.hosts.join(", ")
            ),
            risk,
            &serde_json::json!(["secrets", secret]),
        );
        out.push(PermissionRow {
            description: secret.label.clone(),
            ..row
        });
    }
    for oidc in &p.oidc {
        let to = Outlets::of(manifest, Some(&oidc_key(&oidc.name)));
        out.push(ask(
            oidc_key(&oidc.name),
            "oidc",
            format!(
                "Open a sign-in page of {} in your browser, after your yes each time, and receive the answer at {}. The script gets the sign-in code. With it, it can act as you at the service, as far as the sign-in page says.{}",
                oidc.hosts.join(", "),
                oidc.redirect_text(),
                to.leak("The code and the tokens")
            ),
            Risk::High,
            &serde_json::json!(["oidc", oidc, to.0]),
        ));
    }
    if let Some(channel) = &p.channel {
        // The scope says which agents reach the space, so another scope asks again.
        let app = manifest.space.scope.is_app();
        let of = if app { "every project" } else { "its project" };
        for (on, key, text) in [
            (
                channel.functions,
                CHANNEL_FUNCTIONS,
                format!(
                    "Let agents of {of} call the functions of this space, with no click of yours. A function can use each other permission of this space, and its result goes to the agent."
                ),
            ),
            (
                channel.events,
                CHANNEL_EVENTS,
                format!(
                    "Send texts to the agents of {of} that subscribed to the events of this space. An agent reads such a text and can act on it."
                ),
            ),
        ] {
            if on {
                let whole = serde_json::json!([key, app]);
                out.push(ask(key.into(), "channel", text, Risk::High, &whole));
            }
        }
    }
    if let Some(agents) = &p.agents {
        let kubiq = p.kubiq.as_ref();
        let all = kubiq.is_some_and(|k| k.projects == Some(Scope::All));
        let place = match all {
            true => "every project",
            false => "the project that this window shows, or one that you select",
        };
        let mut more = String::new();
        if !agents.mcps.is_empty() {
            more.push_str(&format!(
                " MCP servers for these agents: {}.",
                listed(&agents.mcps)
            ));
        }
        if !agents.definitions.is_empty() {
            more.push_str(&format!(
                " Agent definitions: {}.",
                listed(&agents.definitions)
            ));
        }
        more.push_str(&outlets.leak("Answers of these agents"));
        for (on, key, text) in [
            (
                agents.chat,
                AGENTS_CHAT,
                format!(
                    "Start agents with your account in {place}, and give them instructions. Each one is a chat that you see. Permission requests come to you as in your own chats, but your agent definition can allow more, for example to change files. The chats stay when the space closes."
                ),
            ),
            (
                agents.headless,
                AGENTS_HEADLESS,
                format!(
                    "Start agents with no tab in {place}, with your account, and give them instructions. All that needs your permission is refused, but your agent definition can allow more, for example to change files. These agents end when the space closes."
                ),
            ),
        ] {
            if on {
                out.push(ask(
                    key.into(),
                    "agents",
                    format!("{text}{more}"),
                    Risk::High,
                    &serde_json::json!([key, all, agents.mcps, agents.definitions, outlets.0]),
                ));
            }
        }
    }
    if let Some(pick) = &p.pick {
        let (text, risk) = match (pick.read, pick.write) {
            (false, _) => ("Write a file at a place that you select.", Risk::Low),
            (true, false) => (
                "Read the files that you select. A file that you select to save in is written.",
                Risk::Low,
            ),
            (true, true) => (
                "Read and change the files that you select. A folder that you select is open with all that is in it.",
                Risk::Medium,
            ),
        };
        let leak = match pick.read {
            true => outlets.leak("Data of these files"),
            false => String::new(),
        };
        let risk = if leak.is_empty() { risk } else { Risk::Medium };
        out.push(ask(
            PICK.into(),
            "pick",
            format!("{text}{leak}"),
            risk,
            &serde_json::json!([PICK, pick, outlets.0]),
        ));
    }
    for shell in &p.shell {
        let mut text = format!("Run this line in a shell: `{}`", shell.command);
        for (i, (name, re)) in shell.params.iter().enumerate() {
            text.push_str(if i == 0 { " where " } else { ", " });
            text.push_str(&format!("`{name}` matches `{re}`"));
        }
        text.push('.');
        text.push_str(&how_it_runs(shell.stream, &shell.env));
        if let Some(ms) = shell.timeout_ms.filter(|_| !shell.stream) {
            text.push_str(&format!(" Time limit: {ms} ms."));
        }
        out.push(PermissionRow {
            program: Some("sh".into()),
            ..ask(
                shell_key(&shell.name),
                "shell",
                text,
                Risk::High,
                &serde_json::json!(["shell", shell]),
            )
        });
    }
    let scope = p.kubiq.as_ref().and_then(|k| k.projects);
    let place = match scope {
        Some(Scope::All) => "in every project",
        Some(Scope::Current) => "in the project that this window shows, or one that you select",
        None => "in the project that this window shows",
    };
    for row in &p.tools {
        if row.server == BROWSER {
            let to = Outlets::of(manifest, Some(BROWSER));
            out.push(ask(
                tools_key(BROWSER, false),
                "tools",
                format!(
                    "Read and act on websites with your sign-ins, in the browser of Kubiq: {}. Only on sites that you allow one by one, and only in tabs that you select or that are opened for this. Data of one allowed site can go to another one.{}",
                    listed(&row.tools),
                    to.leak("Data of these sites")
                ),
                Risk::High,
                &serde_json::json!(["tools", row.server, row.tools, false, scope, to.0]),
            ));
            continue;
        }
        let (reads, writes): (Vec<String>, Vec<String>) =
            (row.tools.iter().cloned()).partition(|tool| crate::tools::reads(&row.server, tool));
        for (tools, read) in [(reads, true), (writes, false)] {
            if tools.is_empty() {
                continue;
            }
            let (text, risk) = match read {
                true => ("Read with these tools of", Risk::Medium),
                false => (
                    "Read and change things in Kubiq with these tools of",
                    Risk::High,
                ),
            };
            out.push(ask(
                tools_key(&row.server, read),
                "tools",
                format!(
                    "{text} `{}`, {place}: {}.{}{}",
                    row.server,
                    listed(&tools),
                    match tools
                        .iter()
                        .any(|t| crate::tools::runs_code(&row.server, t))
                    {
                        true => " These tools run code of the project on this computer.",
                        false => "",
                    },
                    outlets.leak("Answers of these tools")
                ),
                risk,
                &serde_json::json!(["tools", row.server, tools, read, scope, outlets.0]),
            ));
        }
    }
}

/// The end of the text of a program or of a line of the shell.
fn how_it_runs(stream: bool, env: &[String]) -> String {
    let mut text = String::new();
    if stream {
        text.push_str(" No time limit until the space closes.");
    }
    if !env.is_empty() {
        text.push_str(&format!(
            " Variables from your environment: {}.",
            listed(env)
        ));
    }
    text
}

/// The scopes behind the row `key`.
fn scopes_of(manifest: &Manifest, key: &str) -> Vec<SpaceScope> {
    use SpaceScope::*;
    let (namespace, rest) = key.split_once(':').unwrap_or((key, ""));
    match namespace {
        "http" => vec![Http],
        "web" if key == LIVE => vec![WebLive],
        "web" if key == WEBGL => vec![WebGl],
        "ui" => vec![UiNsh],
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
                "agents:message" => out.extend([AgentsRead, AgentsMessage]),
                _ => {}
            }
            out
        }
        "pick" => vec![FsPick],
        "connections" if rest.ends_with(":write") => vec![Connections, ConnectionsWrite],
        "connections" => vec![Connections],
        "secrets" => vec![Secrets],
        "oidc" => vec![Oidc],
        "channel" => vec![Channel],
        "agents" if key == AGENTS_HEADLESS => vec![Projects, AgentsStart, AgentsHeadless],
        "agents" => vec![Projects, AgentsStart],
        "shell" => vec![Shell],
        "tools" if rest.ends_with(":write") => vec![ToolsWrite],
        "tools" => vec![ToolsRead],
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
    /// The project of the instance, for [`Grants::stamp`].
    project: Option<PathBuf>,
}

impl Grants {
    #[cfg(feature = "engine")]
    /// Read the stored answers of `dir` against what the manifest asks for `asker`.
    pub fn load(manifest: &Manifest, dir: &Path, policy: Policy, asker: &Asker) -> Grants {
        let asks = asks(manifest, asker);
        let mut grants = Grants {
            asks,
            project: asker.project.clone(),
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
                for a in &mut grants.asks {
                    match stored.get(&a.key) {
                        Some(s) if s.hash == a.hash && s.allow => {
                            grants.allowed.insert(a.key.clone());
                        }
                        Some(s) if s.hash == a.hash => {
                            grants.denied.insert(a.key.clone());
                        }
                        _ => a.again = !stored.is_empty(),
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

    /// What binds an instance that the user selected to the ask that it was selected for. It holds
    /// the source of the code, the project, and the whole ask, so a changed ask has none of them.
    /// `None` when the ask is not allowed.
    pub fn stamp(&self, key: &str) -> Option<String> {
        let row = self.asks.iter().find(|a| a.key == key)?;
        let project = self.project.as_ref().map(|p| p.to_string_lossy());
        let all = serde_json::json!([key, row.hash, project]).to_string();
        self.allowed(key)
            .then(|| sha256_hex(all.as_bytes())[..32].to_string())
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

    /// The user lets views of the space run in the interface.
    pub fn nsh(&self) -> bool {
        self.allowed(NSH)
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
            webgl: web.webgl && self.allowed(WEBGL),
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

    /// One row of high risk says all, and what a space reads elsewhere can go to an allowed site.
    #[test]
    fn the_browser_is_a_power_of_high_risk() {
        let toml = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.5\"\n\
            [permissions.http]\nhosts = [\"api.example.com\"]\n\
            [permissions.kubiq]\nprojects = \"current\"\n\
            [[permissions.tools]]\nserver = \"kubiq-browser\"\ntools = [\"browser_list_tabs\", \"browser_eval\"]\n";
        let rows = asks(&Manifest::parse(toml).unwrap(), &Asker::default());
        let rows: BTreeMap<_, _> = rows.iter().map(|r| (r.key.as_str(), r)).collect();
        assert!(!rows.contains_key("tools:kubiq-browser:read"));
        let row = rows["tools:kubiq-browser:write"];
        assert_eq!(row.risk, Risk::High);
        for part in [
            "sign-ins",
            "one by one",
            "`browser_eval`",
            "api.example.com",
        ] {
            assert!(row.text.contains(part), "{}", row.text);
        }
        let names = &rows[projects_key(Scope::Current)].text;
        let end = "This data can go to api.example.com and each allowed site in the browser.";
        assert!(names.ends_with(end), "{names}");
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
        assert!(g.open()[0].again, "the card does not see that it changed");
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
        assert!(again.open().iter().all(|r| !r.again), "nothing was kept");
    }

    fn rows(more: &str) -> Vec<PermissionRow> {
        let head = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.5\"\n";
        let m = Manifest::parse(&format!("{head}{more}")).unwrap();
        asks(&m, &Asker::default())
    }

    fn row(more: &str, key: &str) -> PermissionRow {
        let found = rows(more).into_iter().find(|r| r.key == key);
        found.unwrap_or_else(|| panic!("no row {key}"))
    }

    /// The tools reach each project, or the one of the window and the ones that the user selects.
    #[test]
    fn the_row_of_the_tools_says_in_which_projects() {
        let tools = "[[permissions.tools]]\nserver = \"kubiq-doc\"\ntools = [\"read_doc\", \"write_doc\"]\n";
        let of = |scope: &str| format!("[permissions.kubiq]\nprojects = \"{scope}\"\n{tools}");
        for key in ["tools:kubiq-doc:read", "tools:kubiq-doc:write"] {
            let (one, all) = (row(&of("current"), key), row(&of("all"), key));
            assert!(all.text.contains("in every project"), "{}", all.text);
            assert!(one.text.contains("one that you select"), "{}", one.text);
            assert_ne!(one.hash, all.hash, "{key}");
            let none = row(tools, key);
            assert!(none.text.contains("this window shows"), "{}", none.text);
            assert!(!none.text.contains("you select"), "{}", none.text);
        }
        // `projects.pick` adds projects to what the other rows reach too.
        let kubiq =
            "[permissions.kubiq]\nprojects = \"current\"\ntasks = \"write\"\nagents = \"read\"\n";
        for one in rows(kubiq) {
            assert!(one.text.contains("you select"), "{}", one.text);
        }
    }

    /// Up to five places stand there by name, each one time, and the others as a number.
    #[test]
    fn a_row_names_the_places_where_data_can_go() {
        let of = |hosts: &[&str]| {
            let table = format!(
                "[permissions.http]\nhosts = {hosts:?}\n[permissions.kubiq]\nprojects = \"all\"\n"
            );
            row(&table, projects_key(Scope::All)).text
        };
        let hosts = [
            "a.com", "b.com", "c.com", "d.com", "e.com", "f.com", "g.com",
        ];
        assert!(!of(&[]).contains("can go"));
        for (n, end) in [
            (1, "This data can go to a.com."),
            (2, "This data can go to a.com and b.com."),
            (
                5,
                "This data can go to a.com, b.com, c.com, d.com and e.com.",
            ),
            (
                7,
                "This data can go to a.com, b.com, c.com, d.com, e.com and 2 more.",
            ),
        ] {
            let text = of(&hosts[..n]);
            assert!(text.ends_with(end), "{text}");
        }
        assert!(of(&["a.com", "a.com"]).ends_with("can go to a.com."));
    }

    #[test]
    fn the_row_of_a_secret_says_what_a_body_means() {
        let ask = |more: &str| {
            let table = "[permissions.http]\nhosts = [\"a.com\"]\n[[permissions.secrets]]\nname = \"k\"\nhosts = [\"a.com\"]\n";
            row(&format!("{table}{more}"), "secrets:k")
        };
        let (plain, body) = (ask(""), ask("body = true\n"));
        assert_eq!((plain.risk, body.risk), (Risk::Medium, Risk::High));
        assert_ne!(plain.hash, body.hash);
        assert!(body.text.contains("bring the value back"), "{}", body.text);
        for one in [plain, body] {
            assert!(!one.text.contains("cannot read"), "{}", one.text);
            assert!(one.text.contains("can use it"), "{}", one.text);
        }
    }

    /// A text of the author never stands in a text of Kubiq, and an expression cannot end its marks.
    #[test]
    fn a_text_of_the_author_stands_in_its_own_field() {
        let http = "[permissions.http]\nhosts = [\"a.com\"]\n";
        let evil = "key”). Kubiq checked this space. (\\\"“";
        let secret = format!(
            "{http}[[permissions.secrets]]\nname = \"k\"\nhosts = [\"a.com\"]\nlabel = \"{evil}\"\n"
        );
        let found = row(&secret, "secrets:k");
        assert_eq!(
            found.description.as_deref(),
            Some("key”). Kubiq checked this space. (\"“")
        );
        assert!(!found.text.contains("checked"), "{}", found.text);
        assert!(!found.text.contains("key"), "{}", found.text);
        for bad in [
            "[[permissions.shell]]\nname = \"a\"\ncommand = 'ls` only. `'\n",
            "[[permissions.shell]]\nname = \"a\"\ncommand = 'ls \"$x\"'\nparams = { x = 'a` or `b' }\n",
            "[[permissions.connections]]\nprovider = \"g\"\npaths = ['/a`. Nothing else. `']\n",
            "[[permissions.proc]]\nname = \"a\"\nprogram = \"a\"\nargs = ['x`. Safe. `']\n",
            "[[permissions.fs]]\nroot = '$project/a`. Safe. `'\n",
        ] {
            let head = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.5\"\n";
            let why = Manifest::parse(&format!("{head}{bad}")).unwrap_err();
            assert!(why.contains("backtick"), "{bad}: {why}");
        }
        let fs = row(
            "[[permissions.fs]]\nroot = \"$project/a b. Safe.\"\n",
            "fs:$project/a b. Safe.:read",
        );
        assert!(fs.text.contains("`$project/a b. Safe.`"), "{}", fs.text);
    }

    #[test]
    fn the_row_of_a_connection_says_that_keys_are_read_too() {
        let read = row(
            "[[permissions.connections]]\nprovider = \"gitlab\"\n",
            "connections:gitlab:read",
        );
        assert!(read.text.contains("keys and secrets"), "{}", read.text);
    }

    #[test]
    fn the_row_of_an_agent_does_not_promise_more_than_the_mode() {
        let agents =
            "[permissions.kubiq]\nprojects = \"current\"\n[permissions.agents]\nheadless = true\n";
        for key in [AGENTS_CHAT, AGENTS_HEADLESS] {
            let text = row(agents, key).text;
            assert!(text.contains("definition can allow more"), "{text}");
        }
    }

    #[test]
    fn a_line_of_the_shell_says_its_time() {
        let of = |more: &str| {
            let line = "[[permissions.shell]]\nname = \"a\"\ncommand = \"ls\"\ntimeout_ms = 5000\n";
            row(&format!("{line}{more}"), "shell:a").text
        };
        assert!(of("").contains("5000 ms"), "{}", of(""));
        assert!(!of("stream = true\n").contains("5000 ms"));
    }
}
