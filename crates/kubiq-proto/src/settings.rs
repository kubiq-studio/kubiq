//! Application settings as they cross the bus: which half owns the schema, and the host's own record.
//!
//! View state is a different store — [`crate::projects::Scope`] and the preference messages. Settings
//! are how the application behaves. Two layers, because the host must never parse what it does
//! not own, and must parse what it does.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::assist::{AiProvider, AssistProvider};
use crate::connectors::{Connection, OauthApp, TrustedCert};
use crate::ids::SshProfileId;
use crate::projects::IndexLevel;
use crate::tools::ToolDef;

/// Which half owns the schema of a settings blob.
///
/// The Ui layer is opaque to the host: a string it writes down and hands back. The Host layer is
/// the host's to parse and act on. Harness definitions are neither — they belong to agent-manager.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingsLayer {
    /// Schema owned by the interface. The host stores the blob and never looks inside.
    Ui,
    /// Schema owned by the host. The host parses it; a blob it cannot read is an error, not a
    /// discarded default.
    Host,
}

/// The host-owned settings record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSettings {
    pub schema: u32,
    /// Whether an agent runs confined: a policy that grants its project's folder and its own
    /// throwaway configuration, and denies the rest of the machine.
    ///
    /// On, because an agent that edits files is exactly what a deny-by-default policy is for, and
    /// a default the user has to find is a default nobody has. Which harnesses opt out of it, and
    /// under which policy, belongs to the harness library rather than here — this is the one bit
    /// Kubiq owns, because Kubiq is what spawns the pane.
    #[serde(default = "isolate_agents_default")]
    pub isolate_agents: bool,
    /// Which backend answers a suggestion — a commit message the user asked Kubiq to write.
    ///
    /// [`AssistProvider::Off`] by default, and that default is today's behaviour: Kubiq calls no
    /// model at all, so an existing user's behaviour is unchanged by upgrading and nothing leaves
    /// the machine until they say so.
    #[serde(default)]
    pub assist: AssistProvider,
    /// Whether a conversation names itself once its agent has answered the opening prompt.
    ///
    /// On by default, and that default changes nothing on its own: naming runs through
    /// [`Self::assist`], which is [`AssistProvider::Off`] until a user picks a provider, so a host
    /// with no provider configured names nothing however this reads. It is a separate setting
    /// because the two questions are separate — a user may want a commit message written by hand
    /// on request and still not want every conversation to cost a call it did not ask for.
    #[serde(default = "auto_name_conversations_default")]
    pub auto_name_conversations: bool,
    /// Whether every hosted agent gets the `kubiq-figure` server, so it can draw a figure into its
    /// conversation. On by default. A change applies to the next launch.
    #[serde(default = "figures_default")]
    pub figures: bool,
    /// Which spaces run, and which parts of their API they have, for the application and for each
    /// project ([`crate::spaces`]).
    #[serde(default)]
    pub spaces: crate::spaces::SpaceSettings,
    /// The layout engine to prefer for a figure, by id. `None`, and an id this build does not
    /// have, use the first engine that supports the request.
    #[serde(default)]
    pub figure_layout: Option<String>,
    /// Whether an agent can open a canvas, a live page that a background agent writes. Off until its
    /// isolation is proven in the browser engine of each platform (`D295`).
    #[serde(default)]
    pub canvas: bool,
    /// Whether a conversation that was still open when Kubiq stopped — a quit, a crash, a kill —
    /// is brought back on its own at the next start, its chat tab reopened and its harness session
    /// loaded again.
    ///
    /// On by default. Only a conversation whose harness can load a past session
    /// ([`crate::work::WorkAgent::restorable`]) or one the user marked persistent is ever
    /// remembered; off, the chat tab still comes back but waits for the user to restore it.
    #[serde(default = "restore_conversations_default")]
    pub restore_conversations: bool,
    /// How many minutes a conversation may stay idle before the host unloads it: its harness
    /// stops, the transcript stays, and the next message starts the harness again on the same
    /// session. Sixty by default. `0` never unloads one.
    ///
    /// Only a conversation that has nothing left to do and that its harness can load again is
    /// unloaded. The coordinator owns that test.
    #[serde(default = "unload_idle_minutes_default")]
    pub unload_idle_minutes: u32,
    /// Which `$HOME` a confined agent runs with.
    ///
    /// [`AgentHome::Inherit`] by default, and that is not a soft default: a replaced home aims
    /// every toolchain grant the policy carries — `~/.cargo`, `~/.npm`, `~/.dotnet` — at an
    /// empty directory, so the agent holds `cargo` in its `PATH` and cannot build. Inheriting
    /// opens nothing on its own; only the paths the policy names are reachable inside it.
    #[serde(default)]
    pub agent_home: AgentHome,
    /// Directories a confined agent may reach beyond what its policy already grants.
    ///
    /// The escape hatch for a toolchain installed somewhere the policy does not expect — a
    /// relocated `CARGO_HOME`, an SDK on another volume, a vendored dependency tree outside
    /// the project. Empty by default, because a default nobody can explain is worse than a
    /// denial somebody can fix.
    #[serde(default)]
    pub extra_grants: Vec<Grant>,
    /// What to run for a harness, when the harness's own name is not what to run. Keyed by
    /// harness id; the value is a command line — a bare name (`claudex`), an absolute path
    /// (`/opt/bin/claude`, `C:\tools\claude.exe`) or a launcher and its arguments
    /// (`mise exec -- opencode`).
    ///
    /// **This is the one launch fact Kubiq owns**, and it is here rather than in the harness
    /// library because it is a property of this machine, not of the harness: the library says
    /// what a harness is called, the user says where this machine keeps it. The host splits the
    /// string, uses the first word as the program and puts the rest in front of the arguments
    /// the library composed. An id with no entry resolves exactly as before.
    #[serde(default)]
    pub agent_commands: BTreeMap<String, String>,
    /// ACP registry agents the user added as harnesses, by registry id. The host turns each into a
    /// harness from its cached copy of the registry and what it finds on this machine, so a
    /// restart needs no network call; an id it can no longer resolve is simply not offered.
    #[serde(default)]
    pub acp_agents: Vec<String>,
    /// Runnable tools defined for this machine — named commands the new-pane menu offers and
    /// [`Message::RunTool`] runs in a project's folder. Rides `SetSettings` whole like
    /// `search_excludes` above: nothing runs unattended from this list, so there is no
    /// concurrent writer for a UI write to clobber.
    ///
    /// [`Message::RunTool`]: crate::messages::Message::RunTool
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    /// Globs every project search and every filename index skip, whatever a project record says.
    /// How many days a conversation nobody marked persistent is kept before its record is
    /// collected. Thirty by default — long enough that last month's work is still there to go
    /// back to, short enough that the store is not a transcript of the year.
    ///
    /// `0` never collects, and that is a real answer rather than a degenerate one: a user who
    /// wants everything kept says so with a number, not by finding a switch somewhere else.
    ///
    /// A *persistent* conversation is exempt entirely, whatever this reads. Marking one is the
    /// user saying keep it, and a timer must not overrule that — such a conversation goes only by
    /// an explicit unmark or delete.
    #[serde(default = "retain_conversations_days_default")]
    pub retain_conversations_days: u32,
    #[serde(default = "search_excludes_default")]
    pub search_excludes: Vec<String>,
    /// External tools a search may fall back to, in the order they are tried, and only when the
    /// built-in walk could not answer. Empty means there is no fallback.
    #[serde(default = "search_fallbacks_default")]
    pub search_fallbacks: Vec<String>,
    /// The folder of the PostgreSQL client tools (`pg_dump`, `pg_restore`, `psql`) of each major
    /// version, keyed by the version: `"16"` → `/usr/lib/postgresql/16/bin`. A backup or restore
    /// looks here first, the newest version first, then in `PATH` and the install folders.
    #[serde(default)]
    pub pg_tool_dirs: BTreeMap<String, String>,
    /// How much of a project Kubiq indexes, for every project that does not say otherwise in its
    /// own record. `Light` by default: a content search that reads only the files that could
    /// match is what most projects want, and the symbol half costs a parse of every file.
    #[serde(default)]
    pub index_level: IndexLevel,
    /// The display word for a task at [`crate::work::Level::Mission`] — *mission*, *epic*, *user
    /// story*, whatever the user calls it. Display text alone: nothing but the interface reads it,
    /// and a project may override it in its own [`crate::projects::ProjectRecord::mission_term`].
    #[serde(default = "mission_term_default")]
    pub mission_term: String,
    /// The folder a clone lands in. `None` is the built-in default, which the host resolves — the
    /// contract does not name a path, and this one is no exception.
    #[serde(default)]
    pub projects_root: Option<String>,
    /// The folder an ephemeral clone lands in, and the only tree an ephemeral project may be
    /// deleted from. A second root rather than a flag on the first, because "may Kubiq remove this
    /// folder" is answered by where it is, not by what a record claims about it.
    #[serde(default)]
    pub ephemeral_root: Option<String>,

    /// The authenticated identities at external services — see [`crate::connectors`].
    ///
    /// **The host owns this field and the three below, and that is unlike everything above them.**
    /// They ride this record because it is already persisted, versioned and round-tripped, but the
    /// interface writes the whole blob back on `SetSettings`, and a flow completing while a
    /// settings dialog is open would otherwise be lost to that write. So the host discards whatever
    /// the interface sent for these four and keeps what is on disk. The rule is "the half that
    /// mutates a field owns it", and no other field here works that way.
    #[serde(default)]
    pub connections: Vec<Connection>,
    /// The named OAuth application registrations Kubiq authenticates *as*, where one was registered
    /// rather than built in. Keyed by id: one provider and one instance may carry several.
    #[serde(default)]
    pub oauth_apps: Vec<OauthApp>,
    /// Certificates the user has vouched for, keyed by origin. A second list rather than a field on
    /// a connection, which is what makes a pin instance-wide for free: two connections to one
    /// server find the same row.
    #[serde(default)]
    pub trusted_certs: Vec<TrustedCert>,
    /// The API providers assistance may be pointed at — see [`crate::assist`].
    ///
    /// Host-mutated for the same reason the three above are, and for one more of its own: a
    /// provider's key lives in the OS secret store under the record's id, so a record the
    /// interface wrote directly could name a key that was never filed. Every change comes in as
    /// `AddAiProvider`, `UpdateAiProvider` or `ForgetAiProvider`, which is what keeps a row and
    /// its key inseparable. **No key is ever on this record**, and none is ever in this file.
    #[serde(default)]
    pub ai_providers: Vec<AiProvider>,

    /// The remote hosts the interface knows how to reach, by name and address alone.
    ///
    /// **Deliberately not a token.** `Bus::register_remote`'s `Client` and the token that dials it
    /// live only in the window's own memory, never here — a bearer token is credential material
    /// exactly as `AGENTS.md` rules ("Accounts carry credential references, never credential
    /// material"), and this is a plaintext file on disk. The `connections`/`oauth_apps` precedent
    /// above keeps material off this record too, but by putting it in the OS-level `SecretStore`
    /// the harness library already has; a remote host's token has no such home to go to short of
    /// adding a keychain dependency this phase was told not to take on, so the honest answer is
    /// not to persist it at all. Reconnecting to a saved host asks for the token again, the same
    /// as the first dial did.
    ///
    /// **Why this field is UI-mutated, unlike the four above it.** Each of those exists because a
    /// background flow — a login polling a device code, a certificate confirmation, a provider's
    /// key being filed — can complete while a settings dialog sits open with a stale copy, so
    /// `Settings::set` re-overwrites them from disk on every `SetSettings`. Nothing here runs
    /// unattended: a saved host is added or
    /// forgotten only by a person editing this exact list on this exact settings page, so there is
    /// no concurrent writer for a UI write to clobber, and this rides `SetSettings` whole like
    /// `search_excludes` or `projects_root` above it.
    #[serde(default)]
    pub remote_hosts: Vec<SavedRemoteHost>,

    /// The SSH targets the interface knows how to dial, by address and auth method alone.
    ///
    /// Three things want this and none of them is the drone alone: a drone's carrier, a remote
    /// `kubiq-host` reached over a tunnel, and an ssh clone's credential callback. It is a list of
    /// *references* — a key's path rides the record, a passphrase never does, and the `has_*`
    /// flags on [`SshAuth`] are re-derived from the secret store on every write rather than
    /// believed from the blob that arrives.
    ///
    /// **UI-mutated, like [`Self::remote_hosts`] above and unlike [`Self::ai_providers`].**
    /// Nothing writes a profile unattended: a profile is added, edited or forgotten only by a
    /// person on this exact settings page, so there is no concurrent writer for a UI write to
    /// clobber and this rides `SetSettings` whole. What the host still owns is the *material* —
    /// it arrives only in a [`crate::messages::Secret`], and a profile that leaves this list has
    /// its secret pruned with it, so no key is ever stranded under an id nothing names.
    #[serde(default)]
    pub ssh_profiles: Vec<SshProfile>,

    /// The feedback intake URL the user set, overriding the one this build was compiled with.
    /// `None` is the compiled default (`crate::feedback`).
    ///
    /// **Host-mutated**, on `ai_providers`' footing: it changes only through
    /// `SetFeedbackSettings`, whose key half lives in the OS keychain beside it, so
    /// `Settings::set` keeps what is on disk over whatever a `SetSettings` blob carries.
    #[serde(default)]
    pub feedback_url: Option<String>,

    /// The ways this host serves remote clients from inside the running process — a desktop
    /// Kubiq in "drone mode" (`D232`). Each enabled one is started at boot and on every write
    /// that changes it; how each one is doing crosses as [`crate::messages::Message::DroneModeStatus`].
    ///
    /// **UI-mutated, except the token.** A mode is added, edited, enabled or forgotten only on the
    /// settings page, so it rides `SetSettings` whole like [`Self::remote_hosts`]; but an
    /// [`DroneModeKind::Http`] token is minted and rotated by the host, so `Settings::set` keeps
    /// the one on disk for a mode it already holds ([`Self::keep_drone_tokens`]).
    #[serde(default)]
    pub drone_modes: Vec<DroneMode>,

    /// Where a list of drones reachable over ssh is fetched from — the Remote section's
    /// **Settings** tab. `None` is unset. Stored only: nothing fetches it yet (`_docs/backlog.md`).
    ///
    /// **UI-mutated**, on [`Self::remote_hosts`]' footing: it rides `SetSettings` whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drone_list_url: Option<String>,

    /// The Send server a share goes to, as a base URL (`https://host[:port]`). `None` is
    /// [`crate::share::DEFAULT_SERVER`].
    ///
    /// **UI-mutated**, on [`Self::remote_hosts`]' footing: it rides `SetSettings` whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_server: Option<String>,

    /// The harness and model the definitions a fresh install starts with run on — what the
    /// onboarding's **Default agent** step picks. `None` is the step's "not configured": it is
    /// offered while this is unset, and the host seeds with the first harness it finds.
    ///
    /// **Host-mutated.** Written only by [`crate::messages::Message::SetDefaultAgent`], which also
    /// re-points the seeded definitions; it rides `SetSettings` as an echo of what the host said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<DefaultAgent>,
}

/// The default agent's harness and model ([`HostSettings::default_agent`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultAgent {
    /// The library's harness id, e.g. `claude-code`.
    pub agent_type: String,
    /// The harness's own model id; `None` is the harness's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// One way of serving remote clients from this process (`D232`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DroneMode {
    /// Stable id, minted UI-side when the row is added — the [`SavedRemoteHost::id`] discipline.
    pub id: String,
    /// What the user called it.
    pub name: String,
    /// Whether it runs. Enabled modes start when the host does, desktop or headless.
    #[serde(default)]
    pub enabled: bool,
    pub kind: DroneModeKind,
}

/// What a [`DroneMode`] serves on. Tagged by `type`, so the TOML reads `type = "http"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum DroneModeKind {
    /// The base listener, `kubiq --serve`'s: `GET /attach` and `/tunnel` over TCP, TLS when both
    /// PEM paths are set.
    Http {
        /// An IP literal. Loopback by default — unlike `--serve`'s `0.0.0.0` (`D80`), a desktop
        /// must not expose itself because a box was ticked.
        #[serde(default = "drone_bind_default")]
        bind: String,
        /// `0` takes any free port.
        #[serde(default = "drone_port_default")]
        port: u16,
        /// PEM chain, leaf first. A path on the host's machine, as the user typed it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tls_cert: Option<String>,
        /// PEM private key, beside `tls_cert`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tls_key: Option<String>,
        /// `--tunnel-allow`'s values: empty is loopback only, `none` turns `/tunnel` off.
        #[serde(default)]
        tunnel_allow: Vec<String>,
        /// The bearer token a remote presents. Host-minted when empty, and kept on disk so a
        /// saved connect string survives a restart (`G169`). Credential material in a plaintext
        /// file, on `--serve`'s own footing: whoever reads it has the workbench.
        #[serde(default)]
        token: String,
    },
    /// A kind an edition registers by name (Studio's `rdp`), with a configuration the base never
    /// parses. The registered endpoint reads `config` with [`DroneModeKind::ext_config`].
    Ext {
        kind: String,
        #[serde(default)]
        config: serde_json::Map<String, serde_json::Value>,
    },
}

impl DroneModeKind {
    /// An [`Self::Ext`] configuration as the edition's own type. `None` for [`Self::Http`].
    pub fn ext_config<T: serde::de::DeserializeOwned>(&self) -> Option<Result<T, String>> {
        match self {
            Self::Http { .. } => None,
            Self::Ext { config, .. } => Some(
                serde_json::from_value(serde_json::Value::Object(config.clone()))
                    .map_err(|error| error.to_string()),
            ),
        }
    }
}

/// How one [`DroneMode`] is doing, as [`crate::messages::Message::DroneModeStatus`] carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DroneModeState {
    Stopped,
    Starting,
    Serving {
        /// Where it is bound, as the endpoint words it (`127.0.0.1:7420`).
        addr: String,
        /// What to paste on the other end — for `http`, `http[s]://<ip>:<port>?token=<token>`.
        connect_string: String,
        /// Windows attached through it right now.
        clients: u32,
    },
    Failed {
        reason: String,
    },
}

fn drone_bind_default() -> String {
    "127.0.0.1".to_string()
}

fn drone_port_default() -> u16 {
    7420
}

/// One SSH target: enough to dial it, never enough to unlock it.
///
/// The passphrase or password lives in the OS secret store under the profile's `id`, never in
/// this file — the rule `AGENTS.md` states as "accounts carry credential references, never
/// credential material", and this is a plaintext file on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshProfile {
    /// Stable id, minted UI-side when the row is added. The name and the address are the user's
    /// and change; this is what the secret store references.
    pub id: SshProfileId,
    /// What the user called it. Freely renamable, and shown instead of the address wherever
    /// there is room for only one string.
    pub name: String,
    /// The hostname or address to dial. For [`SshAuth::ConfigAlias`] this is the alias in the
    /// user's `~/.ssh/config`, and the three fields below are left to that file.
    pub host: String,
    /// The port, `22` unless the user said otherwise. Ignored for [`SshAuth::ConfigAlias`].
    #[serde(default = "ssh_port_default")]
    pub port: u16,
    /// The remote user. Empty means "whatever `ssh` would pick" — the local username, or what
    /// the config file says.
    #[serde(default)]
    pub user: String,
    /// How the connection authenticates.
    #[serde(default)]
    pub auth: SshAuth,
    /// A command to run on the far side as soon as an interactive terminal to this profile
    /// opens, after which the session stays at a login shell. `None` runs nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_command: Option<String>,
    /// Whether this profile is offered as a terminal (the "+" menu and the row's "Open
    /// terminal"). Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal_enabled: bool,
    /// What else this connection is used for, beside the terminal above — the Remote section's
    /// per-connection checkboxes. The defaults are what every profile did before they existed.
    #[serde(default, skip_serializing_if = "SshFeatures::is_default")]
    pub features: SshFeatures,
}

/// An [`SshProfile`]'s feature switches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshFeatures {
    /// Whether the profile is offered to carry a drone (the connect modal's SSH list). On by
    /// default: every profile was, before this switch.
    #[serde(default = "ssh_drone_default")]
    pub drone: bool,
    /// Whether what runs over the connection survives a dropped link: the terminal attaches a
    /// `tmux` (or `screen`) session named after the profile, and a drone picked with this profile
    /// starts on the `Session` lifetime with [`Self::linger_secs`]. Off by default.
    #[serde(default)]
    pub persistent: bool,
    /// How long a persistent drone outlives a dropped link, in seconds — the `--linger` the
    /// connect modal starts from. `None` is the lifetime's own (ten minutes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linger_secs: Option<u64>,
}

fn ssh_drone_default() -> bool {
    true
}

impl Default for SshFeatures {
    fn default() -> Self {
        SshFeatures {
            drone: ssh_drone_default(),
            persistent: false,
            linger_secs: None,
        }
    }
}

impl SshFeatures {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl SshProfile {
    /// A copy under a fresh id, named "<name> copy". **No secret is copied**: the `has_*` flag is
    /// cleared, since the material is filed against the original's id and the clone has none.
    pub fn cloned(&self) -> Self {
        let mut copy = self.clone();
        copy.id = SshProfileId::generate();
        copy.name = format!("{} copy", self.name);
        match &mut copy.auth {
            SshAuth::KeyFile { has_passphrase, .. } => *has_passphrase = false,
            SshAuth::Password { has_password } => *has_password = false,
            SshAuth::Agent | SshAuth::ConfigAlias => {}
        }
        copy
    }
}

/// How an [`SshProfile`] authenticates.
///
/// Each variant's `has_*` flag is written by the host from the secret store, not by the
/// interface: the interface is never sent the material, so it cannot be the half that says
/// whether there is any.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshAuth {
    /// The running `ssh-agent`, which is what an already-working setup usually is. Nothing to
    /// store and nothing to ask for.
    #[default]
    Agent,
    /// A private key on this machine. The path is a reference and rides the record; the
    /// passphrase, if the key has one, goes to the secret store.
    KeyFile {
        /// The key file, absolute or `~`-prefixed as the user typed it.
        path: String,
        /// Whether a passphrase is filed for it. Host-derived.
        #[serde(default)]
        has_passphrase: bool,
    },
    /// A password. Never on this record, and never in `argv` — OpenSSH reads one from
    /// `/dev/tty`, so it reaches `ssh` through an askpass helper or not at all.
    Password {
        /// Whether a password is filed. Host-derived.
        #[serde(default)]
        has_password: bool,
    },
    /// Defer wholly to the user's `~/.ssh/config`: `host` is an alias there and every other
    /// field on the record is ignored. The escape hatch for a setup Kubiq should not try to
    /// re-describe — jump hosts, certificates, per-host identity files.
    ConfigAlias,
}

impl SshAuth {
    /// Whether this variant has a secret filed for it, whichever one it is.
    pub fn has_secret(&self) -> bool {
        match self {
            Self::KeyFile { has_passphrase, .. } => *has_passphrase,
            Self::Password { has_password } => *has_password,
            Self::Agent | Self::ConfigAlias => false,
        }
    }

    /// Whether this variant can have a secret at all. An [`Self::Agent`] definition with a
    /// passphrase filed against it is a leak, not a feature, so the host prunes one.
    pub fn takes_secret(&self) -> bool {
        matches!(self, Self::KeyFile { .. } | Self::Password { .. })
    }

    /// Restamp the host-derived flag from what the secret store actually holds.
    pub fn set_has_secret(&mut self, filed: bool) {
        match self {
            Self::KeyFile { has_passphrase, .. } => *has_passphrase = filed,
            Self::Password { has_password } => *has_password = filed,
            Self::Agent | Self::ConfigAlias => {}
        }
    }
}

fn ssh_port_default() -> u16 {
    22
}

/// Which `$HOME` a confined agent runs with.
///
/// The three answers are "mine", "a fresh one" and "a named one I keep". Only the first works
/// with a toolchain out of the box; the other two are for a user who wants an agent kept away
/// from their own dotfiles and is willing to populate a home to get there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentHome {
    /// The user's own home, unreplaced. Paths are still restricted to what the policy grants.
    #[default]
    Inherit,
    /// A scratch home per run, discarded with it. Nothing an agent leaves behind survives —
    /// and nothing it needs is there to begin with.
    Ephemeral,
    /// A home kept under Kubiq's own state, by name, so a second run finds what the first left.
    Named(String),
}

/// One directory a confined agent may reach, and whether it may write there.
///
/// A reference, like everything else on this record: a path the host resolves, never its
/// contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The directory, absolute or `~`-prefixed as the user typed it.
    pub path: String,
    /// Whether the agent may write there. Read-only is the safer half of the choice and the
    /// one a shared cache usually wants.
    #[serde(default)]
    pub write: bool,
}

/// One remembered remote host: enough to offer a reconnect, never enough to perform one alone.
///
/// The bearer token lives in the OS keychain under the entry's `id`, never in this file.
/// Reconnecting from this record means the interface still has to unlock one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRemoteHost {
    /// Stable id, minted UI-side on first save. The name and address are the user's and change;
    /// this is what the secret store and the live-connection table reference.
    #[serde(default)]
    pub id: String,
    /// What the user called it. Freely renamable, and shown instead of the
    /// address wherever there is room for only one string.
    pub name: String,
    /// `host:port`, exactly as typed or pasted — the same shape
    /// `state::remote::with_default_port` already normalises for a live dial.
    pub address: String,
    /// `http` (plaintext upgrade) or `https` (TLS). Defaults to `http` for records
    /// written before the scheme was captured.
    #[serde(default)]
    pub scheme: RemoteScheme,
    /// Only meaningful for `https`: skip chain validation. The first dial accepts any key and
    /// records it as [`Self::tls_pin`]; from then on the host is pinned (`D228`). The panel shows
    /// it as untrusted until it is.
    #[serde(default)]
    pub trust_insecure: bool,
    /// The `https` key this host is pinned to: lowercase hex SHA-256 of the leaf certificate's
    /// DER `SubjectPublicKeyInfo`. When set, only that key is accepted and the chain is ignored;
    /// a different key is refused outright. Recorded on the first dial of a `trust_insecure`
    /// host, cleared when the address changes or the trust flag is unticked. Public, not a secret — `None` for every record
    /// written before pinning existed.
    #[serde(default)]
    pub tls_pin: Option<String>,
    /// Bumped by every deliberate change to [`Self::tls_pin`] — learned, replaced, forgotten,
    /// cleared by an address or trust change. The host keeps the on-disk pin over a blob carrying
    /// an older or equal revision ([`HostSettings::keep_newer_pins`]), so a window writing a stale
    /// copy of `remote_hosts` cannot erase or roll back a pin another window filed.
    #[serde(default)]
    pub tls_pin_rev: u64,
    /// What carries the frames to this host: a socket Kubiq dials, or an `ssh` it spawns.
    ///
    /// The discriminant rather than a second list, because everything around a saved host —
    /// the Hosts section, the picker, Disconnect, the live-connection table — is about a host
    /// and not about how its bytes arrive (`D116`). Defaults to [`RemoteCarrier::Socket`], which
    /// is what every record written before a drone existed is.
    #[serde(default)]
    pub carrier: RemoteCarrier,
    /// The ports this host's link forwards while it is attached — each one a local listener the
    /// window opens and carries over the tunnel channel ([`crate::tunnel`], beside the bus, `D227`) to the far side. Empty for every record
    /// written before tunnels existed.
    #[serde(default)]
    pub tunnels: Vec<TunnelSpec>,
    /// A ceiling on tunnel traffic over this link, in bytes per second, shared by every stream.
    /// `None` is unlimited.
    #[serde(default)]
    pub tunnel_rate_bps: Option<u64>,
}

/// One forwarded port on a saved remote host: `local_port` here reaches `host:port` there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelSpec {
    /// Stable id, minted UI-side on first save, the [`SavedRemoteHost::id`] discipline.
    pub id: String,
    pub kind: TunnelKind,
    /// The port the window listens on, on loopback.
    pub local_port: u16,
    /// Where the drone dials, resolved on the far machine — `localhost` is the drone's own.
    pub host: String,
    pub port: u16,
    /// [`TunnelKind::Http`] only: the upstream speaks TLS, so plain HTTP on the local port is
    /// wrapped before it reaches it. With `host` and `port`, the parts of
    /// [`Self::remote_url`] — the URL is what the form shows, these three are what is stored.
    #[serde(default)]
    pub upstream_tls: bool,
    /// With `upstream_tls`: skip the upstream's certificate check.
    #[serde(default)]
    pub insecure: bool,
    /// Whether the window opens this listener on attach. A disabled spec is kept, not forwarded.
    #[serde(default)]
    pub enabled: bool,
    /// [`TunnelKind::Http`] only: send the upstream's own `Host` (and `Origin` / `Referer`)
    /// instead of the browser's `localhost` ones. On unless turned off.
    #[serde(default = "tunnel_rewrite_host_default")]
    pub rewrite_host: bool,
    /// [`TunnelKind::Http`] only, with `rewrite_host`: the `Host` sent upstream instead of the
    /// URL's — a virtual host behind an address. `None` (or blank) uses [`Self::remote_authority`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_rewrite: Option<String>,
    /// [`TunnelKind::Http`] only: replace the upstream's origin with the local one in response
    /// bodies whose `Content-Type` matches [`Self::content_types`]. Off for a record that never
    /// set it; a spec the form creates starts with it on.
    #[serde(default)]
    pub rewrite_content: bool,
    /// The `Content-Type` patterns `rewrite_content` processes; `*` matches any run of characters.
    #[serde(default = "TunnelSpec::default_content_types")]
    pub content_types: Vec<String>,
}

fn tunnel_rewrite_host_default() -> bool {
    true
}

impl TunnelSpec {
    /// The content types a fresh spec rewrites: the textual formats a URL is written into.
    /// `text/event-stream` matches `text/*` but is never held (it never ends).
    pub fn default_content_types() -> Vec<String> {
        [
            "text/*",
            "application/javascript",
            "application/x-javascript",
            "application/ecmascript",
            "application/json",
            "application/*+json",
            "application/xml",
            "application/*+xml",
            "image/svg+xml",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    }

    /// The upstream's origin, `https://api.x` or `http://10.0.0.1:8080` — the port left off when
    /// it is the scheme's, a v6 address bracketed.
    pub fn remote_origin(&self) -> String {
        let scheme = if self.upstream_tls { "https" } else { "http" };
        format!("{scheme}://{}", self.remote_authority())
    }

    /// `host[:port]` as a `Host` header names the upstream: the scheme's port left off.
    pub fn remote_authority(&self) -> String {
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let default_port = if self.upstream_tls { 443 } else { 80 };
        if self.port == default_port {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    /// The upstream as the form shows it: [`Self::remote_origin`] with a trailing `/`.
    pub fn remote_url(&self) -> String {
        if self.host.is_empty() || self.port == 0 {
            return String::new();
        }
        format!("{}/", self.remote_origin())
    }

    /// Read `http[s]://host[:port][/]` into `upstream_tls`, `host` and `port`. No scheme is
    /// `http`; no port is the scheme's. A path, query or credentials are refused: a tunnel
    /// forwards a whole origin.
    pub fn set_remote_url(&mut self, url: &str) -> Result<(), String> {
        let (tls, host, port) = parse_remote_url(url)?;
        self.upstream_tls = tls;
        self.host = host;
        self.port = port;
        Ok(())
    }
}

/// [`TunnelSpec::set_remote_url`]'s parser: `(tls, host, port)`, the host unbracketed.
pub fn parse_remote_url(url: &str) -> Result<(bool, String, u16), String> {
    let url = url.trim();
    let (tls, rest) = match url.split_once("://") {
        Some((scheme, rest)) => match scheme.to_ascii_lowercase().as_str() {
            "http" => (false, rest),
            "https" => (true, rest),
            other => return Err(format!("{other}:// is not http:// or https://")),
        },
        None => (false, url),
    };
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if !path.is_empty() && path != "/" {
        return Err(format!(
            "{url}: a tunnel forwards a whole origin, without a path"
        ));
    }
    if authority.contains('@') {
        return Err(format!("{url}: credentials do not belong in the URL"));
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (addr, after) = v6
                .split_once(']')
                .ok_or_else(|| format!("{url}: an unclosed ["))?;
            match after {
                "" => (addr, None),
                p => (
                    addr,
                    Some(
                        p.strip_prefix(':')
                            .ok_or_else(|| format!("{url}: text after ]"))?,
                    ),
                ),
            }
        }
        None if authority.matches(':').count() > 1 => {
            return Err(format!("{url}: an IPv6 address goes in brackets, [::1]"));
        }
        None => match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        },
    };
    if host.is_empty() {
        return Err(if url.is_empty() {
            "the remote URL is empty".to_string()
        } else {
            format!("{url}: no host")
        });
    }
    let port = match port {
        None => {
            if tls {
                443
            } else {
                80
            }
        }
        Some(p) => match p.parse::<u16>() {
            Ok(p) if p != 0 => p,
            _ => return Err(format!("{url}: {p} is not a port")),
        },
    };
    Ok((tls, host.to_ascii_lowercase(), port))
}

/// What a [`TunnelSpec`] forwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelKind {
    /// Raw bytes, both ways, untouched.
    #[default]
    Tcp,
    /// HTTP, so the `Host` header and the host-bearing response headers can be rewritten, the
    /// upstream wrapped in TLS, and response bodies of textual types rewritten.
    Http,
    /// A standard HTTP forward proxy on `local_port`: each request names its own destination
    /// (`CONNECT host:port`, or an absolute `http://` URI), dialled on the far machine under its
    /// allow list. `host` and `port` are unused.
    Proxy,
    /// A kind a newer build wrote that this one does not know. Inert: kept so the file still
    /// loads, never forwarded and never offered in the form.
    #[serde(other)]
    Unknown,
}

/// How a saved remote host's frames are carried.
///
/// Both ends speak the same length-prefixed MessagePack; what differs is what the bytes travel
/// over and what failing to reach the far end looks like.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum RemoteCarrier {
    /// A TCP socket Kubiq dials, with [`SavedRemoteHost::scheme`] deciding whether TLS wraps it
    /// and [`SavedRemoteHost::address`] naming where. What a `kubiq --serve` host is.
    #[default]
    Socket,
    /// An `ssh` Kubiq spawns, whose standard input and output are the stream. The address and
    /// scheme are unused; the profile says where to connect and the root says which folder the
    /// drone serves.
    Ssh {
        /// The [`SshProfile`] to dial with. A record naming a profile the user has since
        /// deleted cannot connect, and says so rather than falling back to another.
        profile: SshProfileId,
        /// The folder on the far machine the drone is launched against, as the user typed it.
        /// Empty means the drone's own default — the login directory.
        #[serde(default)]
        root: String,
        /// Whether the drone detaches, and for how long it survives a dropped link. Defaults to
        /// [`DronePreset::Attached`], which is the only shape a record from before phase 7 could
        /// have meant.
        #[serde(default)]
        preset: DronePreset,
        /// Where the drone binary sits on the far machine, if it is not on the remote `PATH` —
        /// either typed once by hand, or the cache path phase 9's deployer wrote back after it
        /// last uploaded one. `remote_command` runs this in place of the bare `kubiq-drone` when
        /// set. `None` is a bare `PATH` lookup, which is every record from before a deployer
        /// existed.
        #[serde(default)]
        drone_path: Option<String>,
        /// How long, in seconds, a detached drone outlives a dropped link before it kills its
        /// panes and exits — this connection's idle timeout, passed as `--linger` on every dial
        /// and re-asserted on every reattach. `None` is the preset's own: ten minutes for
        /// [`DronePreset::Session`], forever for [`DronePreset::Managed`]. Unread for
        /// [`DronePreset::Attached`], which has nothing to outlive the link with. A project
        /// origin's own `linger_secs` wins over it.
        #[serde(default)]
        linger_secs: Option<u64>,
    },
    /// A drone already listening on a Unix socket on this machine — `kubiq-drone --listen`, say.
    /// Kubiq connects the path and speaks the drone handshake on it; nothing is spawned. The
    /// address and scheme are unused. Dialling on a platform without Unix sockets fails with a
    /// sentence, the record still loads.
    Unix {
        /// The socket path, as the entry that created it wrote it.
        path: String,
        /// What the listening drone does when the link drops. Informational here: Kubiq neither
        /// launches nor stops this drone, so the preset only records how it was started.
        #[serde(default)]
        preset: DronePreset,
    },
}

/// The drone's lifetime, picked once on the connect path and carried on the saved host.
///
/// Two axes — does the drone detach, and what `--linger` does it launch with — collapse to three
/// presets rather than staying two knobs, because the useful combinations are exactly these three
/// and the fourth (detach with `--linger 0`) is just [`Self::Attached`] with an extra hop: it would
/// still die the moment this window's `ssh` line drops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DronePreset {
    /// `--stdio`, no socket: the drone is this session's `ssh` and nothing survives it. What the
    /// interface has always done, and still the right shape for a one-off look at a machine.
    #[default]
    Attached,
    /// Detaches with the default ten-minute linger. A dropped link — a laptop's Wi-Fi, a closed
    /// lid — is outlived; Kubiq quitting for the day is not, so the drone still cleans up after
    /// itself rather than becoming a thing the user has to remember is running.
    Session,
    /// Detaches with `--linger never`: a managed drone, meant to survive this Kubiq closing
    /// entirely. `--list` and the Drones settings section are how it is found again, and `--stop`
    /// is the only thing that ends it short of the far machine going down.
    Managed,
}

/// Which protocol a saved remote host dials with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteScheme {
    /// Plaintext TCP + HTTP upgrade. What the host has always spoken.
    #[default]
    Http,
    /// TLS first, then the same HTTP upgrade inside it. Needs a server cert on the host.
    Https,
}

/// The shape this host writes and understands.
///
/// A record from an older schema still parses — every field added since carries a default — and
/// only a *newer* one is refused, because that is the one this build cannot be trusted to read.
///
/// Six because an [`OauthApp`] gained an id and a name. A build that predates them reads such a
/// record without complaint and drops both on the next write, which would strand the client
/// secrets filed under those ids — so the refusal a newer schema earns is exactly what is wanted.
///
/// Seven adds [`HostSettings::remote_hosts`]. A build that predates it reads such a record fine —
/// the field defaults to empty — but would silently drop every saved host on its next write, which
/// is exactly the "an older build should not overwrite a newer field with nothing" case the schema
/// bump exists to prevent.
///
/// Eight adds [`HostSettings::agent_home`] and [`HostSettings::extra_grants`], and earns the bump
/// for the same reason: an older build drops both on its next write, and the one it would drop
/// silently is the grant list a user added to make their toolchain reachable — a setting whose
/// absence shows up as a build failing inside an agent, nowhere near this file.
///
/// Nine adds [`HostSettings::assist`], and earns the bump on the same footing: an older build
/// reads the record fine — the field defaults to off — but drops it on its next write, silently
/// reverting a user's provider choice to calling no model at all.
///
/// Ten adds [`HostSettings::ai_providers`] and gives [`AssistProvider`] its `Api` variant. This is
/// the strongest case in the list: an older build drops the provider records on its next write and
/// **strands their keys in the OS secret store**, filed under ids nothing on disk names any more —
/// a leak of exactly the kind a keychain exists to prevent. It also cannot read `assist` at all
/// when the variant is `Api`, which by the rule above is a refusal rather than a silent default.
///
/// Eleven adds [`HostSettings::agent_commands`]. An older build drops the overrides on its next
/// write, and every harness they pointed at goes back to being looked up by its own name — a
/// harness that is only reachable through one stops starting until it is set again.
///
/// Twelve adds [`HostSettings::auto_name_conversations`]. It defaults to on, so an older build
/// dropping it on its next write turns automatic naming back on for a user who had switched it
/// off — a setting that reverts to *calling a model* rather than to not calling one, which is the
/// direction that costs something.
///
/// Thirteen adds [`HostSettings::retain_conversations_days`], and it is the sharpest case yet. The
/// field decides when a conversation nobody marked persistent has its record collected, and it
/// defaults to thirty days. An older build dropping it returns a user who asked for `0` — never
/// collect — or for a longer window to that default, and the next collector run then deletes
/// records they had said to keep. Every other field on this record reverts a *setting*; this one
/// reverts and then deletes the user's own data, which is why the guard matters here even though
/// the field is additive and defaulted.
///
/// Fourteen widens [`SavedRemoteHost`] with `id`, `scheme` and `trust_insecure`. An older build
/// drops all three on its next write — saved hosts lose their keychain linkage, scheme and
/// trust flag — so the bump refuses rather than silently downgrading them.
///
/// Fifteen adds [`HostSettings::tools`]. An older build drops the rows on its next write, and
/// the new-pane menu goes back to offering shells and harnesses only until they are set again.
///
/// Sixteen adds [`HostSettings::ssh_profiles`], and earns the bump on `ai_providers`' footing
/// rather than `tools`': an older build drops the rows on its next write and **strands their
/// passphrases in the OS secret store**, filed under ids nothing on disk names any more. The
/// profiles themselves are re-typable; a secret nothing can reach to delete is not.
///
/// Seventeen adds [`SavedRemoteHost::carrier`]. An older build drops it on its next write and
/// every saved drone silently becomes a socket host pointed at an address it never had — a row
/// that looks connectable and cannot connect, which is worse than one that is gone.
///
/// Eighteen adds [`DronePreset`] to [`RemoteCarrier::Ssh`]. Additive on the same footing as
/// fourteen's trio: an older build drops the field on its next write and every saved drone comes
/// back as [`DronePreset::Attached`] — a real answer, the one every record before this schema
/// already meant, rather than a guess. What is lost is only the *choice*, not a fact the record
/// needs to stay correct, which is why this earns the bump on the lighter footing rather than
/// fourteen's or sixteen's: nothing is stranded in the keychain, and nothing a user set reverts to
/// the wrong direction — it reverts to the one shape that was always safe to assume.
///
/// Nineteen adds `drone_path` to [`RemoteCarrier::Ssh`]. An older build drops it on its next
/// write and a drone deployed off the remote `PATH` goes back to a bare `kubiq-drone` lookup that
/// cannot find it — on the same lighter footing as eighteen: what reverts is a location phase 9's
/// deployer can re-learn and re-save on the next connect, not a fact stranded anywhere a user
/// cannot get back.
///
/// Twenty adds [`RemoteCarrier::Unix`]. An older build cannot parse the new `kind`, so the whole
/// record would fail to load and be moved aside as corrupt; the bump makes it refuse the file and
/// leave it intact instead.
///
/// Twenty-one adds [`HostSettings::feedback_url`]. An older build drops it on its next write and
/// reports go back to the compiled destination while the key override in the keychain stays —
/// a pair that no longer matches, which is the silent half-revert the bump exists to refuse.
///
/// Twenty-two adds [`HostSettings::acp_agents`]. An older build drops the list on its next write
/// and every registry agent the user added stops being offered as a harness.
///
/// Twenty-three adds [`HostSettings::restore_conversations`]. It defaults to on, so an older build
/// dropping it turns automatic restore back on for a user who had switched it off.
///
/// Twenty-four adds [`SavedRemoteHost::tunnels`] and [`SavedRemoteHost::tunnel_rate_bps`]. An
/// older build drops both on its next write, and every forwarded port a user set up is gone — on
/// seventeen's footing: lost configuration, re-typable, with nothing stranded in the keychain.
///
/// Twenty-five adds [`SavedRemoteHost::tls_pin`]. An older build drops it on its next write, and
/// the host it pinned goes back to accepting any certificate on the next click — the direction
/// that costs something, since the pin is the only thing standing between that host and a
/// man in the middle.
///
/// Twenty-six adds `linger_secs` to [`RemoteCarrier::Ssh`]. An older build drops it on its next
/// write and the drone goes back to its preset's own linger — eighteen's lighter footing: the
/// choice is lost, never a fact, and what it reverts to is the shape that was always meant.
///
/// Twenty-seven adds [`HostSettings::drone_modes`] (`D232`). An older build drops the list on its
/// next write: every drone mode is gone, its token with it, and a remote holding the old connect
/// string is refused once a newer build mints a fresh one — lost configuration, nothing stranded.
///
/// Twenty-eight adds [`HostSettings::figures`] and [`HostSettings::figure_layout`]. An older build
/// drops both on its next write: agents get the figure tool again, with the default engine.
///
/// Twenty-nine adds [`HostSettings::canvas`]. An older build drops it on its next write, and the
/// canvas is off again.
///
/// Thirty adds [`HostSettings::unload_idle_minutes`]. An older build drops it on its next write,
/// and a user who had set another time, or never, goes back to one hour.
///
/// Thirty-one adds `own_cli` to a connection (`D308`). An older build drops it on its next write,
/// and the connection silently signs in as whoever the user's own Azure CLI is signed in as.
///
/// Thirty-two adds [`HostSettings::spaces`]. An older build drops it on its next write, and each
/// space and each scope that the user turned off is on again.
pub const HOST_SETTINGS_SCHEMA: u32 = 32;

fn figures_default() -> bool {
    true
}

fn isolate_agents_default() -> bool {
    true
}

fn auto_name_conversations_default() -> bool {
    true
}

fn restore_conversations_default() -> bool {
    true
}

fn unload_idle_minutes_default() -> u32 {
    60
}

fn retain_conversations_days_default() -> u32 {
    30
}

/// Kept consistent with [`crate::files::WALK_SKIP`] and [`crate::files::LIST_HIDE`] — these are
/// globs for `ignore`'s `Override`, not bare name tests, so a leaf like `.gitkeep` still matches
/// wherever it sits.
fn search_excludes_default() -> Vec<String> {
    [
        "node_modules",
        ".git",
        "target",
        "dist",
        "build",
        ".venv",
        "__pycache__",
        ".cache",
        ".direnv",
        ".DS_Store",
        ".gitkeep",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn search_fallbacks_default() -> Vec<String> {
    ["ag", "grep"].into_iter().map(String::from).collect()
}

fn mission_term_default() -> String {
    "Mission".to_string()
}

impl HostSettings {
    /// Keep the host's token for every [`DroneModeKind::Http`] mode `held` (on disk) already has
    /// under the same id: the token is host-minted and host-rotated, and a window's copy is as old
    /// as its settings page. A mode the host has never seen keeps whatever the blob carries —
    /// empty, so the host mints one, or a token the user pasted.
    pub fn keep_drone_tokens(&mut self, held: &[DroneMode]) {
        for mode in &mut self.drone_modes {
            let DroneModeKind::Http { token, .. } = &mut mode.kind else {
                continue;
            };
            let disk = held.iter().find_map(|disk| match &disk.kind {
                DroneModeKind::Http { token, .. } if disk.id == mode.id && !token.is_empty() => {
                    Some(token)
                }
                _ => None,
            });
            if let Some(disk) = disk {
                token.clone_from(disk);
            }
        }
    }

    /// Mint a token for every [`DroneModeKind::Http`] mode that has none, with `mint`. Says
    /// whether anything changed, so the caller writes only then.
    pub fn mint_drone_tokens(&mut self, mut mint: impl FnMut() -> String) -> bool {
        let mut changed = false;
        for mode in &mut self.drone_modes {
            if let DroneModeKind::Http { token, .. } = &mut mode.kind
                && token.is_empty()
            {
                *token = mint();
                changed = true;
            }
        }
        changed
    }

    /// Merge the key pins of an incoming blob against what is on disk (`held`), per saved host:
    /// for the same id at the same address, the on-disk pin stands unless the incoming one
    /// carries a strictly newer [`SavedRemoteHost::tls_pin_rev`]. A moved address takes the
    /// incoming record's (a pin belongs to an address). `remote_hosts` is otherwise the
    /// interface's to write whole; this is the one field a stale window must not roll back.
    pub fn keep_newer_pins(&mut self, held: &[SavedRemoteHost]) {
        for host in &mut self.remote_hosts {
            let Some(disk) = held
                .iter()
                .find(|disk| !disk.id.is_empty() && disk.id == host.id)
            else {
                continue;
            };
            if disk.address == host.address && host.tls_pin_rev <= disk.tls_pin_rev {
                host.tls_pin = disk.tls_pin.clone();
                host.tls_pin_rev = disk.tls_pin_rev;
            }
        }
    }
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            schema: HOST_SETTINGS_SCHEMA,
            isolate_agents: isolate_agents_default(),
            assist: AssistProvider::default(),
            auto_name_conversations: auto_name_conversations_default(),
            figures: figures_default(),
            spaces: Default::default(),
            figure_layout: None,
            canvas: false,
            restore_conversations: restore_conversations_default(),
            unload_idle_minutes: unload_idle_minutes_default(),
            agent_home: AgentHome::default(),
            extra_grants: Vec::new(),
            agent_commands: BTreeMap::new(),
            acp_agents: Vec::new(),
            tools: Vec::new(),
            retain_conversations_days: retain_conversations_days_default(),
            search_excludes: search_excludes_default(),
            search_fallbacks: search_fallbacks_default(),
            pg_tool_dirs: BTreeMap::new(),
            index_level: IndexLevel::default(),
            mission_term: mission_term_default(),
            projects_root: None,
            ephemeral_root: None,
            connections: Vec::new(),
            oauth_apps: Vec::new(),
            trusted_certs: Vec::new(),
            ai_providers: Vec::new(),
            remote_hosts: Vec::new(),
            ssh_profiles: Vec::new(),
            feedback_url: None,
            drone_modes: Vec::new(),
            drone_list_url: None,
            share_server: None,
            default_agent: None,
        }
    }
}
