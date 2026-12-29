//! `space.toml`: what a space is, what it runs, what it bundles and what it asks for.
//!
//! The format is version 1 (`manifest = 1`). An unknown key is an error, because a misspelt
//! permission that is ignored is a space that fails in a way nobody can read.

use std::collections::{BTreeMap, BTreeSet};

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
    /// Since API 0.7. An interface before 0.7 refuses a key that it does not know.
    #[serde(default, skip_serializing_if = "Ui::is_none")]
    pub ui: Ui,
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
    /// What the space belongs to. Since API 0.6.
    #[serde(default, skip_serializing_if = "Bound::is_project")]
    pub scope: Bound,
    /// What the build of Kubiq must have. Another build does not load the space. Since API 0.7.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<Need>,
}

/// A part that only some builds of Kubiq have.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Need {
    /// The interface draws on GPUI Fast (`D340`).
    GpuiFast,
}

/// What a running space belongs to.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Bound {
    /// The project that it opens in. `$project` is its folder, and the space closes with it.
    #[default]
    Project,
    /// The application. It runs once in a window, for each project and for none, and `$project`
    /// names nothing.
    App,
}

impl Bound {
    pub fn is_project(&self) -> bool {
        *self == Bound::Project
    }

    pub fn is_app(&self) -> bool {
        *self == Bound::App
    }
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
    /// The browser that draws the pages may use the graphics card, for WebGL. Since API 0.9.
    pub webgl: bool,
}

/// What the interface may run for the space.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Ui {
    /// A view in TSX may run inside Kubiq (`ui.nsh`).
    pub nsh: bool,
}

impl Ui {
    fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Permissions {
    pub http: Option<Http>,
    pub fs: Vec<Fs>,
    pub proc: Vec<Proc>,
    /// Since API 0.2.
    pub kubiq: Option<Kubiq>,
    // Since API 0.5. A key that is not set changes no text, so the answers of the user stay.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<Connection>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<Secret>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<Agents>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pick: Option<Pick>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<Shell>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tools>,
    // Since API 0.6.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub oidc: Vec<Oidc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
}

impl Permissions {
    /// The first table that API 0.5 brought.
    fn since_0_5(&self) -> Option<&'static str> {
        let message = |k: &Kubiq| k.agents == Some(AgentAccess::Message);
        [
            ("connections", !self.connections.is_empty()),
            ("secrets", !self.secrets.is_empty()),
            ("agents", self.agents.is_some()),
            ("pick", self.pick.is_some()),
            ("shell", !self.shell.is_empty()),
            ("tools", !self.tools.is_empty()),
            (
                "kubiq.agents = \"message\"",
                self.kubiq.as_ref().is_some_and(message),
            ),
        ]
        .into_iter()
        .find_map(|(name, set)| set.then_some(name))
    }
}

/// What the space may see and change of Kubiq itself. `projects` is the scope of the other two.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Kubiq {
    pub projects: Option<Scope>,
    pub tasks: Option<Access>,
    pub agents: Option<AgentAccess>,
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
pub enum AgentAccess {
    Read,
    /// Send a text to an agent that the user selected. It includes `read`. Since API 0.5.
    Message,
}

/// Requests with one kind of connection of the user. The user selects which one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    /// The id of a provider of Kubiq: `github`.
    pub provider: String,
    #[serde(default = "read")]
    pub access: Access,
    /// Anchored expressions. A path must match one of them. Without any, each path is good.
    #[serde(default)]
    pub paths: Vec<String>,
}

fn read() -> Access {
    Access::Read
}

/// A value that Kubiq keeps for the space, and that goes to the named hosts only.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub name: String,
    /// Each one is also in `[permissions.http].hosts`.
    pub hosts: Vec<String>,
    #[serde(default)]
    pub label: Option<String>,
    /// The value can go into the body too. A service can keep a body as a text and give it back in a
    /// later answer, so this is an ask of its own.
    #[serde(default)]
    pub body: bool,
}

/// A sign-in service. The user signs in there in the browser, and the answer comes to this machine.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Oidc {
    pub name: String,
    /// The hosts of the sign-in page, as in `[permissions.http]`.
    pub hosts: Vec<String>,
    /// Where the answer comes: `http://127.0.0.1/callback`, or with a port for a service that wants
    /// the exact address. Without a port each sign-in takes a free one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
}

/// The parts of [`Oidc::redirect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    /// `127.0.0.1` or `localhost`.
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
}

impl Oidc {
    pub const REDIRECT: &str = "http://127.0.0.1/callback";

    pub fn redirect_text(&self) -> &str {
        self.redirect.as_deref().unwrap_or(Self::REDIRECT)
    }

    /// `None` for an address that is not on this machine or that is not plain.
    pub fn redirect(&self) -> Option<Redirect> {
        let rest = self.redirect_text().strip_prefix("http://")?;
        let (authority, path) = rest.split_at(rest.find('/')?);
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => {
                let digits = port.bytes().all(|b| b.is_ascii_digit());
                let number = port.parse::<u16>().ok().filter(|p| digits && *p >= 1024);
                (host, Some(number?))
            }
            None => (authority, None),
        };
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.');
        let good = matches!(host, "127.0.0.1" | "localhost")
            && path.len() <= 128
            && path.bytes().all(plain)
            && !path.split('/').any(|part| part == "." || part == "..");
        good.then(|| Redirect {
            host: host.into(),
            port,
            path: path.into(),
        })
    }
}

/// What the running space has for the agents of Kubiq.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Channel {
    /// Agents call functions of the space.
    pub functions: bool,
    /// The space sends events to the agents that subscribed.
    pub events: bool,
}

/// The start of agents. The table itself is the ask.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Agents {
    /// A chat that the user sees and answers.
    pub chat: bool,
    /// An agent with no tab. It ends with the space.
    pub headless: bool,
    /// The MCP servers that the space may give to an agent.
    pub mcps: Vec<String>,
    /// The agent definitions that the space may name.
    pub definitions: Vec<String>,
}

impl Default for Agents {
    fn default() -> Self {
        Agents {
            chat: true,
            headless: false,
            mcps: Vec::new(),
            definitions: Vec::new(),
        }
    }
}

/// Files that the user selects in a dialog, anywhere on the disk.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Pick {
    pub read: bool,
    /// Also write the ones that were not selected to save in.
    pub write: bool,
}

impl Default for Pick {
    fn default() -> Self {
        Pick {
            read: true,
            write: false,
        }
    }
}

/// One line of the shell. A parameter is a variable of that shell and never a part of the text.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Shell {
    pub name: String,
    pub command: String,
    /// An anchored expression for each parameter.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// For `shell.run` only.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// `shell.spawn` may start it too.
    #[serde(default)]
    pub stream: bool,
    /// As [`Proc::env`].
    #[serde(default)]
    pub env: Vec<String>,
}

/// Tools of one MCP server of Kubiq, each by its exact name.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tools {
    pub server: String,
    pub tools: Vec<String>,
}

/// The parameters of one `[[permissions.shell]]` row.
pub const SHELL_PARAMS_CAP: usize = 16;
/// The tools of one `[[permissions.tools]]` row, and the entries of the other lists of names.
pub const NAMES_CAP: usize = 32;

/// Servers that a space may not give to an agent: each one acts for the user or opens a way back
/// to the spaces.
pub const NO_MCPS: [&str; 4] = [
    "kubiq-spaces",
    "kubiq-mission",
    "kubiq-discovery",
    "kubiq-canvas-page",
];

/// Servers that a space may not call. They make no sense without a conversation, or they give more
/// than the card can say. `crate::tools::REFUSED` has the single tools of the other servers.
pub const NO_TOOLS: [&str; 12] = [
    "kubiq-spaces",
    "kubiq-ask",
    "kubiq-mission",
    "kubiq-discovery",
    "kubiq-canvas-page",
    "kubiq-remote",
    "kubiq-figure",
    "kubiq-canvas",
    "use-task",
    "kubiq-agents",
    "kubiq-projects",
    "kubiq-cli",
];

/// A plain name: the parts of a consent key and of a mark are made of it.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A name for a parameter of a shell line. Lower case only, so none is `PATH`, `IFS` or `LD_*`.
fn param_name(name: &str) -> bool {
    name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        // Programs read `http_proxy` and its family in lower case too, and npm reads its settings.
        && !name.ends_with("_proxy")
        && !name.starts_with("npm_")
        && !name.starts_with("pnpm_")
}

/// The variables in lower case that a shell line names, and if each one is inside double quotes.
/// A text in single quotes names none. The text of `$(…)` and of backticks is a line of its own, so
/// the quotes around it do not count.
pub(crate) fn shell_names(command: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut chars = command.chars().peekable();
    let (mut single, mut double) = (false, false);
    // What was open around each `(` and each backtick, with the character that ends it.
    let mut around: Vec<(char, bool)> = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double => single = !single,
            _ if single => {}
            '"' => double = !double,
            '\\' => {
                chars.next();
            }
            ')' | '`' if !double && around.last().is_some_and(|(end, _)| *end == c) => {
                double = around.pop().is_some_and(|(_, double)| double);
            }
            '`' => around.push(('`', std::mem::take(&mut double))),
            '(' if !double => around.push((')', false)),
            '$' if chars.next_if_eq(&'(').is_some() => {
                around.push((')', std::mem::take(&mut double)));
            }
            '$' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    // `${#name}` is the length of it, and `${!name}` the variable that it names.
                    chars.next_if(|c| matches!(c, '#' | '!'));
                }
                let mut name = String::new();
                while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    name.push(c);
                }
                let first = name.trim_start_matches('_').chars().next();
                if first.is_some_and(|c| c.is_ascii_lowercase()) {
                    out.push((name, double));
                }
            }
            _ => {}
        }
    }
    out
}

/// Where a shell line reads a value as code again, also inside double quotes: `eval`, a second shell,
/// and arithmetic, in which some shells run what an index holds.
pub(crate) fn shell_reads_again(command: &str) -> Option<&'static str> {
    if command.contains("$((") {
        return Some("$((");
    }
    let mut words = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '`' | '"'))
        .filter(|w| !w.is_empty())
        .peekable();
    while let Some(word) = words.next() {
        let shell = matches!(
            word.rsplit('/').next(),
            Some("sh" | "bash" | "dash" | "zsh" | "ksh")
        );
        if word == "eval" {
            return Some("eval");
        }
        if shell && words.peek().is_some_and(|next| *next == "-c") {
            return Some("sh -c");
        }
    }
    None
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
/// A line of the shell can be a pipeline.
pub const COMMAND_CHARS: usize = 1_000;
/// The rows of one consent card. Nobody reads more, and a long card hides what matters.
pub const MAX_ASKS: usize = 64;

/// True for a character that a person cannot see, or that changes the order of what they see.
/// Such a character lets the text of an ask say one thing and mean another.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                // Letters that are empty.
                | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}' | '\u{2800}'
                | '\u{17b4}' | '\u{17b5}'
                // Each one selects a form of the character before it.
                | '\u{180b}'..='\u{180f}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{e0100}'..='\u{e01ef}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

pub const RESERVED: &str = "space.name `Kubiq` is the name of the application. Use another name.";

/// Is this the name of the application? A dialog has the name of its space in the title, so such a
/// name would make it one of Kubiq.
pub fn reserved(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("kubiq")
}

/// Why `text` cannot be shown to a person as it is, or `None`.
fn unreadable(text: &str, max: usize) -> Option<String> {
    if let Some(c) = text.chars().find(|c| hidden(*c)) {
        return Some(format!(
            "holds the hidden character U+{:04X}. Remove it.",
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
    /// Why this build cannot run the space, or `None`. `[ui] nsh = true` counts as a need too, so a
    /// manifest that does not name it is not loaded either.
    pub fn unmet(&self) -> Option<&'static str> {
        let fast = self.space.requires.contains(&Need::GpuiFast) || self.ui.nsh;
        if fast && !cfg!(feature = "gpui-fast") {
            Some("This space requires Kubiq on GPUI Fast. This build uses the stock GPUI.")
        } else if self.ui.nsh && !cfg!(feature = "nsh") {
            Some("This space requires NSH views. This build of Kubiq does not have them.")
        } else {
            None
        }
    }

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
        if reserved(&self.space.name) {
            out.push(RESERVED.into());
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
        for c in &self.permissions.connections {
            for re in &c.paths {
                texts.push(("permissions.connections.paths".into(), re, ASK_CHARS));
            }
        }
        for secret in &self.permissions.secrets {
            if let Some(label) = &secret.label {
                texts.push(("permissions.secrets.label".into(), label, NAME_CHARS));
            }
        }
        for oidc in &self.permissions.oidc {
            for host in &oidc.hosts {
                texts.push(("permissions.oidc.hosts".into(), host, ASK_CHARS));
            }
        }
        for shell in &self.permissions.shell {
            texts.push((
                "permissions.shell.command".into(),
                &shell.command,
                COMMAND_CHARS,
            ));
            for re in shell.params.values() {
                texts.push(("permissions.shell.params".into(), re, ASK_CHARS));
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
            // The card shows these texts between backticks, so one of them cannot end that.
            if key.starts_with("permissions.")
                && key != "permissions.secrets.label"
                && text.contains('`')
            {
                out.push(format!(
                    "{key}: `{}` holds a backtick, which would end the text on the card. Write `$(…)` in a command, and `\\x60` in an expression.",
                    shown(text).replace('`', "'")
                ));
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
            })
            + self.permissions.connections.len()
            + self.permissions.secrets.len()
            + self.permissions.oidc.len()
            + self.permissions.channel.as_ref().map_or(0, |c| {
                usize::from(c.functions) + usize::from(c.events)
            })
            + self.permissions.agents.as_ref().map_or(0, |a| {
                usize::from(a.chat) + usize::from(a.headless)
            })
            + usize::from(self.permissions.pick.is_some())
            + self.permissions.shell.len()
            // One row for the tools that only read, and one for the others.
            + 2 * self.permissions.tools.len();
        self.check_0_5(&mut out);
        self.check_oidc(&mut out);
        self.check_channel(&mut out);
        self.check_ui(&mut out);
        self.check_webgl(&mut out);
        self.check_bound(&mut out);
        if let Some(kubiq) = &self.permissions.kubiq {
            if kubiq.projects.is_none() {
                out.push("permissions.kubiq: `projects` is missing. Write `projects = \"current\"` or `projects = \"all\"`. It sets the projects that are allowed.".into());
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
                "The manifest has {rows} permissions. The limit is {MAX_ASKS}."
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
        let mut names = BTreeSet::new();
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
            check_env(
                &format!("permissions.proc.{}", proc.name),
                &proc.env,
                &mut out,
            );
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

    /// `scope = "app"` came with API 0.6, and such a space has no project.
    fn check_bound(&self, out: &mut Vec<String>) {
        if !self.space.scope.is_app() {
            return;
        }
        let api = self.space.api.as_deref().and_then(crate::api::wanted);
        if let Some((major, minor)) = api.filter(|api| *api < (0, 6)) {
            out.push(format!(
                "space.scope `app` needs API 0.6, and space.api is `{major}.{minor}`."
            ));
        }
        for fs in &self.permissions.fs {
            if fs.root == "$project" || fs.root.starts_with("$project/") {
                out.push(format!(
                    "permissions.fs: root `{}` names nothing, because a space with `scope = \"app\"` has no project. Write `$home/…` or an absolute path.",
                    fs.root
                ));
            }
        }
    }

    /// `[ui]` and `requires` came with API 0.7.
    fn check_ui(&self, out: &mut Vec<String>) {
        let api = self.space.api.as_deref().and_then(crate::api::wanted);
        let Some((major, minor)) = api.filter(|api| *api < (0, 7)) else {
            return;
        };
        for (key, set) in [
            ("ui.nsh", self.ui.nsh),
            ("space.requires", !self.space.requires.is_empty()),
        ] {
            if set {
                out.push(format!(
                    "{key} needs API 0.7, and space.api is `{major}.{minor}`."
                ));
            }
        }
    }

    /// `[web] webgl` came with API 0.9.
    fn check_webgl(&self, out: &mut Vec<String>) {
        let api = self.space.api.as_deref().and_then(crate::api::wanted);
        if self.web.webgl
            && let Some((major, minor)) = api.filter(|api| *api < (0, 9))
        {
            out.push(format!(
                "web.webgl needs API 0.9, and space.api is `{major}.{minor}`."
            ));
        }
    }

    /// The table for agents, since API 0.6.
    fn check_channel(&self, out: &mut Vec<String>) {
        let Some(channel) = &self.permissions.channel else {
            return;
        };
        let api = self.space.api.as_deref().and_then(crate::api::wanted);
        if let Some((major, minor)) = api.filter(|api| *api < (0, 6)) {
            out.push(format!(
                "permissions.channel needs API 0.6, and space.api is `{major}.{minor}`."
            ));
        }
        if !channel.functions && !channel.events {
            out.push(
                "permissions.channel: write `functions = true`, `events = true` or both.".into(),
            );
        }
    }

    /// The table for a sign-in, since API 0.6.
    fn check_oidc(&self, out: &mut Vec<String>) {
        let rows = &self.permissions.oidc;
        let api = self.space.api.as_deref().and_then(crate::api::wanted);
        if let Some((major, minor)) = api.filter(|api| *api < (0, 6) && !rows.is_empty()) {
            out.push(format!(
                "permissions.oidc needs API 0.6, and space.api is `{major}.{minor}`."
            ));
        }
        let mut names = BTreeSet::new();
        for row in rows {
            let name = shown(&row.name);
            if !plain_name(&row.name) {
                out.push(format!(
                    "permissions.oidc: `{name}` is not a name. Use letters, digits, `-`, `_` and `.`, 64 at most."
                ));
            } else if !names.insert(&row.name) {
                out.push(format!("permissions.oidc: `{name}` is there twice."));
            }
            if row.hosts.is_empty() || row.hosts.len() > NAMES_CAP {
                out.push(format!(
                    "permissions.oidc: `hosts` of `{name}` must have from 1 to {NAMES_CAP} entries."
                ));
            }
            for host in &row.hosts {
                if crate::grants::HostPattern::parse(host).is_none() {
                    out.push(format!(
                        "permissions.oidc: `{}` of `{name}` is not a host. Write `login.example.com` or `*.example.com`.",
                        shown(host)
                    ));
                }
            }
            if row.redirect().is_none() {
                out.push(format!(
                    "permissions.oidc: `redirect` of `{name}` must be `http://127.0.0.1` or `http://localhost`, with no port or one from 1024, and a plain path. Example: `http://localhost:8765/callback`."
                ));
            }
        }
    }

    /// The tables that API 0.5 brought.
    fn check_0_5(&self, out: &mut Vec<String>) {
        let p = &self.permissions;
        let api = self.space.api.as_deref().and_then(crate::api::wanted);
        if let Some(name) = p.since_0_5()
            && let Some(api) = api.filter(|api| *api < (0, 5))
        {
            out.push(format!(
                "permissions.{name} needs API 0.5, and space.api is `{}.{}`.",
                api.0, api.1
            ));
        }
        // A name is a part of a key of the consent card. It must be plain and used once.
        let mut names = BTreeSet::new();
        let mut name = |table: &str, name: &str, out: &mut Vec<String>| {
            if !plain_name(name) {
                out.push(format!(
                    "permissions.{table}: `{}` is not a name. Use letters, digits, `-`, `_` and `.`, 64 at most.",
                    shown(name)
                ));
            } else if !names.insert(format!("{table}:{name}")) {
                out.push(format!("permissions.{table}: `{name}` is there twice."));
            }
        };
        for c in &p.connections {
            name("connections", &c.provider, out);
            if c.paths.len() > NAMES_CAP {
                out.push(format!(
                    "permissions.connections: `paths` of `{}` has more than {NAMES_CAP} entries.",
                    shown(&c.provider)
                ));
            }
            for re in &c.paths {
                if let Err(e) = arg_pattern(re) {
                    out.push(format!(
                        "permissions.connections: `{re}` is not a regular expression: {e}"
                    ));
                }
            }
        }
        for secret in &p.secrets {
            name("secrets", &secret.name, out);
            if secret.hosts.is_empty() {
                out.push(format!(
                    "permissions.secrets: `{}` names no host. A secret goes to the hosts in `hosts` only.",
                    shown(&secret.name)
                ));
            }
            let http = p.http.iter().flat_map(|h| &h.hosts);
            let http: BTreeSet<&String> = http.collect();
            for host in secret.hosts.iter().filter(|h| !http.contains(h)) {
                out.push(format!(
                    "permissions.secrets: the host `{}` of `{}` is not in `[permissions.http].hosts`. Add it there too.",
                    shown(host),
                    shown(&secret.name)
                ));
            }
        }
        if let Some(agents) = &p.agents {
            if !agents.chat && !agents.headless {
                out.push("permissions.agents: `chat` or `headless` must be true. Remove the table when no agent is started.".into());
            }
            if !p.kubiq.as_ref().is_some_and(|k| k.projects.is_some()) {
                out.push("permissions.agents needs `projects` in `[permissions.kubiq]`. It sets the projects where an agent can start.".into());
            }
            for (key, list) in [("mcps", &agents.mcps), ("definitions", &agents.definitions)] {
                if list.len() > NAMES_CAP {
                    out.push(format!(
                        "permissions.agents: `{key}` has more than {NAMES_CAP} entries."
                    ));
                }
                for one in list {
                    name(&format!("agents.{key}"), one, out);
                }
            }
            for no in agents.mcps.iter().filter(|m| NO_MCPS.contains(&m.as_str())) {
                out.push(format!(
                    "permissions.agents: not allowed in a space: the server `{no}` for an agent."
                ));
            }
        }
        if p.pick.as_ref().is_some_and(|p| p.write && !p.read) {
            out.push("permissions.pick: `write = true` needs `read = true`.".into());
        }
        for shell in &p.shell {
            name("shell", &shell.name, out);
            let at = format!("permissions.shell.{}", shown(&shell.name));
            check_env(&at, &shell.env, out);
            if shell.command.trim().is_empty() {
                out.push(format!("{at}: `command` is empty."));
            }
            if shell.params.len() > SHELL_PARAMS_CAP {
                out.push(format!(
                    "{at}: `params` has more than {SHELL_PARAMS_CAP} entries."
                ));
            }
            for (param, re) in &shell.params {
                if !param_name(param) {
                    out.push(format!(
                        "{at}: `{}` cannot be a parameter. Use lower-case letters, digits and `_`, and not a name that ends with `_proxy` or starts with `npm_` or `pnpm_`.",
                        shown(param)
                    ));
                }
                if let Err(e) = arg_pattern(re) {
                    out.push(format!("{at}: `{re}` is not a regular expression: {e}"));
                }
            }
            let used: BTreeSet<String> = (shell_names(&shell.command).into_iter())
                .map(|(name, _)| name)
                .collect();
            // A program could read it as a setting, and the line does not show that.
            for param in shell.params.keys().filter(|p| !used.contains(*p)) {
                out.push(format!(
                    "{at}: `{0}` is in `params`, and the command does not use it. Write `\"${0}\"` in the command, or remove it.",
                    shown(param)
                ));
            }
            for name in used.iter().filter(|n| !shell.params.contains_key(*n)) {
                out.push(format!(
                    "{at}: the command uses `${name}`, and `params` has no such name. Add it with its expression."
                ));
            }
        }
        for row in &p.tools {
            name("tools", &row.server, out);
            let server = shown(&row.server);
            if NO_TOOLS.contains(&row.server.as_str()) {
                out.push(format!(
                    "permissions.tools: not allowed in a space: the server `{server}`."
                ));
            }
            if row.tools.is_empty() || row.tools.len() > NAMES_CAP {
                out.push(format!(
                    "permissions.tools: `{server}` must name from 1 to {NAMES_CAP} tools, each by its exact name."
                ));
            }
            for tool in &row.tools {
                name(&format!("tools.{server}"), tool, out);
                if let Some(why) = crate::tools::refused(&row.server, tool) {
                    out.push(format!(
                        "permissions.tools: not allowed in a space: `{}` of `{server}`: {why}.",
                        shown(tool)
                    ));
                }
            }
        }
    }
}

/// A text of the author inside a message about it.
fn shown(text: &str) -> String {
    text.chars().filter(|c| !hidden(*c)).take(64).collect()
}

fn check_env(at: &str, env: &[String], out: &mut Vec<String>) {
    if env.len() > PROC_ENV_CAP {
        out.push(format!("{at}: `env` has more than {PROC_ENV_CAP} names."));
    }
    for name in env.iter().filter(|n| !env_name(n)) {
        out.push(format!(
            "{at}: not allowed in `env`: `{}`. A name ends with one of {}, or is one of {}.",
            shown(name),
            ENV_LAST_WORDS.map(|w| format!("_{w}")).join(", "),
            ENV_NAMES.join(", ")
        ));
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
    use super::*;

    #[test]
    fn webgl_came_with_0_9() {
        let read = |api: &str| {
            Manifest::parse(&format!(
                "manifest = 1\n[space]\nid = \"a.b\"\nname = \"N\"\nversion = \"0.1.0\"\napi = \"{api}\"\n\
                 entry = \"src/main.ts\"\n[web]\nwebgl = true\n"
            ))
        };
        assert!(read("0.9").unwrap().web.webgl);
        assert!(format!("{:?}", read("0.8").unwrap_err()).contains("web.webgl needs API 0.9"));
    }

    #[test]
    fn a_space_has_a_few_tags_and_one_side_to_open_on() {
        let head = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\n";
        let read = |more: &str| Manifest::parse(&format!("{head}{more}"));
        let plain = read("").unwrap();
        assert!(plain.space.pane.is_centre() && plain.space.tags.is_empty());
        // A key that is not set changes no text, so the answers of the user stay.
        let text = serde_json::to_string(&plain).unwrap();
        assert!(!text.contains("tags") && !text.contains("pane"));
        assert!(plain.space.scope.is_project() && !text.contains("scope"));

        let full = read("tags = [\"docker\", \"logs\"]\npane = \"right\"").unwrap();
        assert_eq!(full.space.tags, ["docker", "logs"]);
        assert_eq!(full.space.pane, Pane::Right);
        assert!(read("pane = \"top\"").is_err());
        assert!(read("tags = [\" \"]").is_err());
        let many = vec!["\"t\""; TAGS_CAP + 1].join(", ");
        assert!(read(&format!("tags = [{many}]")).is_err());
    }

    fn asks(more: &str) -> Result<Manifest, String> {
        let head = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.5\"\n";
        Manifest::parse(&format!("{head}{more}"))
    }

    #[test]
    fn each_table_of_0_5_reads_and_an_older_space_may_not_have_it() {
        let all = "[permissions.kubiq]\nprojects = \"current\"\nagents = \"message\"\n[permissions.agents]\nheadless = true\nmcps = [\"kubiq-kb\"]\n[permissions.pick]\n[permissions.http]\nhosts = [\"api.a.com\"]\n[[permissions.secrets]]\nname = \"key\"\nhosts = [\"api.a.com\"]\n[[permissions.connections]]\nprovider = \"github\"\n[[permissions.shell]]\nname = \"log\"\ncommand = 'git log -n \"$count\" | head'\nparams = { count = \"[0-9]+\" }\n[[permissions.tools]]\nserver = \"kubiq-kb\"\ntools = [\"read_kb_document\"]\n";
        let m = asks(all).unwrap();
        let agents = m.permissions.agents.as_ref().unwrap();
        assert!(agents.chat && agents.headless);
        assert_eq!(m.permissions.connections[0].access, Access::Read);
        assert!(
            m.permissions
                .pick
                .as_ref()
                .is_some_and(|p| p.read && !p.write)
        );
        for table in [
            "[permissions.pick]\n",
            "[permissions.kubiq]\nprojects = \"all\"\nagents = \"message\"\n",
            "[[permissions.connections]]\nprovider = \"github\"\n",
        ] {
            let text = format!(
                "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.4\"\n{table}"
            );
            let why = Manifest::parse(&text).unwrap_err();
            assert!(why.contains("needs API 0.5"), "{why}");
        }
    }

    #[test]
    fn a_bad_ask_of_0_5_is_refused() {
        for (text, want) in [
            (
                "[[permissions.secrets]]\nname = \"k\"\nhosts = [\"a.com\"]\n",
                "is not in",
            ),
            (
                "[[permissions.secrets]]\nname = \"k}}\"\nhosts = []\n",
                "is not a name",
            ),
            (
                "[[permissions.connections]]\nprovider = \"g\"\npaths = [\"a)|(?:b\"]\n",
                "not a regular",
            ),
            (
                "[[permissions.connections]]\nprovider = \"g\"\n[[permissions.connections]]\nprovider = \"g\"\naccess = \"write\"\n",
                "there twice",
            ),
            ("[permissions.agents]\n", "needs `projects`"),
            (
                "[permissions.agents]\nmcps = [\"kubiq-spaces\"]\n",
                "for an agent",
            ),
            ("[permissions.agents]\nchat = false\n", "must be true"),
            (
                "[permissions.pick]\nread = false\nwrite = true\n",
                "needs `read",
            ),
            (
                "[[permissions.tools]]\nserver = \"kubiq-kb\"\ntools = [\"*\"]\n",
                "is not a name",
            ),
            (
                "[[permissions.tools]]\nserver = \"kubiq-kb\"\ntools = []\n",
                "from 1 to",
            ),
            (
                "[[permissions.tools]]\nserver = \"kubiq-remote\"\ntools = [\"a\"]\n",
                "not allowed in a space",
            ),
            (
                "[[permissions.shell]]\nname = \"a\"\ncommand = 'echo $x'\n",
                "uses `$x`",
            ),
            (
                "[[permissions.shell]]\nname = \"a\"\ncommand = 'echo \"${x:-1}\"'\n",
                "uses `$x`",
            ),
            (
                "[[permissions.shell]]\nname = \"a\"\ncommand = 'a'\nparams = { PATH = \".*\" }\n",
                "cannot be a parameter",
            ),
            (
                "[[permissions.shell]]\nname = \"a\"\ncommand = 'a'\nparams = { https_proxy = \".*\" }\n",
                "cannot be a parameter",
            ),
            (
                "[[permissions.shell]]\nname = \"a\"\ncommand = \"a\\nb\"\n",
                "hidden character",
            ),
            (
                "[[permissions.shell]]\nname = \"a\"\ncommand = 'a'\nenv = [\"LD_PRELOAD\"]\n",
                "not allowed in `env`",
            ),
        ] {
            let why = asks(text).unwrap_err();
            assert!(why.contains(want), "{text}: {why}");
        }
    }

    #[test]
    fn a_sign_in_service_has_hosts_and_an_address_on_this_machine() {
        let read = |api: &str, more: &str| {
            Manifest::parse(&format!(
                "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"{api}\"\n[[permissions.oidc]]\nname = \"idp\"\n{more}"
            ))
        };
        let of = |redirect: &str| {
            let more = format!("hosts = [\"login.a.com\"]\nredirect = \"{redirect}\"\n");
            read("0.6", &more).map(|m| m.permissions.oidc[0].redirect().unwrap())
        };
        let usual = read("0.6", "hosts = [\"login.a.com\"]\n").unwrap();
        let usual = usual.permissions.oidc[0].redirect().unwrap();
        assert_eq!((usual.port, usual.path.as_str()), (None, "/callback"));
        let fixed = of("http://localhost:8765/a/b").unwrap();
        assert_eq!((fixed.host.as_str(), fixed.port), ("localhost", Some(8765)));
        for bad in [
            "https://127.0.0.1/a",
            "http://a.com/a",
            "http://127.0.0.1",
            "http://127.0.0.1:80/a",
            "http://127.0.0.1:+8765/a",
            "http://127.0.0.1:/a",
            "http://x@127.0.0.1/a",
            "http://127.0.0.1/a?b=c",
            "http://127.0.0.1/a#b",
            "http://127.0.0.1/../a",
        ] {
            assert!(of(bad).unwrap_err().contains("`redirect`"), "{bad}");
        }
        assert!(read("0.6", "hosts = []\n").unwrap_err().contains("from 1"));
        let old = read("0.5", "hosts = [\"login.a.com\"]\n").unwrap_err();
        assert!(old.contains("needs API 0.6"), "{old}");
    }

    #[test]
    fn the_names_of_a_shell_line_are_found() {
        let names = |c: &str| shell_names(c);
        assert_eq!(
            names("a \"$x\" $y '$z' \\$w $PATH ${n} ${#m} \"'$q'\""),
            [
                ("x", true),
                ("y", false),
                ("n", false),
                ("m", false),
                ("q", true)
            ]
            .map(|(n, d)| (n.to_string(), d))
        );
    }

    #[test]
    fn the_name_of_the_application_is_not_one_of_a_space() {
        let of = |name: &str| {
            Manifest::parse(&format!(
                "manifest = 1\n[space]\nid = \"a.b\"\nname = \"{name}\"\nversion = \"1.0.0\"\n"
            ))
        };
        for name in ["Kubiq", "KUBIQ", " kubiq "] {
            assert!(of(name).unwrap_err().contains(RESERVED), "{name}");
        }
        of("Kubiq board").unwrap();
    }

    #[test]
    fn a_character_that_nobody_sees_is_hidden() {
        for c in "\u{3164}\u{115f}\u{1160}\u{ffa0}\u{2800}\u{034f}\u{fe0f}\u{e0101}\u{e0041}\u{180b}\u{202e}".chars() {
            assert!(hidden(c), "U+{:04X}", c as u32);
        }
        for c in "aÜ概한ａ⠁👍 ".chars() {
            assert!(!hidden(c), "{c}");
        }
        let toml = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\u{3164}\"\nversion = \"1\"\n";
        assert!(
            Manifest::parse(toml)
                .unwrap_err()
                .contains("hidden character")
        );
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
