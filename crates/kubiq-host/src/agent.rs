//! Agent types: which harnesses can run here, and what one run is composed of.
//!
//! This module is the whole of Kubiq's knowledge about agents, and it is
//! deliberately thin: the list comes from [`agent_manager::harness::all`], the
//! launch comes from the library's provisioner, and the policy that confines it
//! comes from the library's isolate stage. What is Kubiq's own is everything the
//! library has no opinion about — which pane owns a run, where that run's
//! throwaway configuration lives under Kubiq's config root, and when it is
//! deleted.
//!
//! Nothing here names a harness binary, a configuration path or a launch flag.
//! A path literal in this file is the clearest possible sign the boundary in
//! `_docs/tech/agent-manager.md` has been crossed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_manager::Validity;
use agent_manager::account::{Account, AccountStore, FsAccountStore};
use agent_manager::config::{McpServer, McpTransport};
use agent_manager::harness::{self, Launch, ModelInfo};
use agent_manager::home::{HomeStore, login_validity, native_login_validity};
use agent_manager::io::IoBridge;
use agent_manager::isolate::{self, Confined, IsolateOptions};
use agent_manager::profile::{
    FsProfileStore, Profile as DefinitionRecord, ProfileDefaults, ProfileStore, ScopedProfileStore,
};
use agent_manager::provision;
use agent_manager::registry::OverlayRegistry;
use agent_manager::resolve;
use agent_manager::session;
use agent_manager::settings::Settings;
use agent_manager::spec::{ConfigStrategy, IoModes, Isolation, McpRef, Policy};
use anyhow::{Context, Result, anyhow, bail};
use kubiq_proto::conversation::ConfigChoice;
use kubiq_proto::ids::{PaneId, ProjectId};
pub use kubiq_proto::messages::KUBIQ_DEFINITION;
use kubiq_proto::messages::{
    AccountInfo, AgentDefinition, AgentReach, AgentTypeInfo, LoginStatus, SystemPromptSupportInfo,
    TAG_COORDINATOR, TAG_DOC, TAG_PLANNER, TAG_WORKER,
};
use kubiq_proto::projects::{TrustKind, UntrustedItem};
use kubiq_proto::settings::{AgentHome, DefaultAgent, Grant};
use kubiq_proto::work::AgentId;
use kubiq_spaces::agent_runs::Offer;
use kubiq_spaces::proto::{Candidate, Quoted, Setup, SetupDefinition, SetupHarness};

use crate::catalog::Catalog;
use crate::environment::Environment;
use crate::mcp::catalogue;

/// The ids of the definitions a fresh install is seeded with
/// ([`Agents::ensure_default_definitions`]) — the ones [`Agents::set_default_agent`] re-points.
pub const DEFAULT_DEFINITIONS: [&str; 3] = ["Coordinator", "Kubiq helper", "Worker"];

const KUBIQ_PROMPT: &str = "\
You are the Kubiq agent. You coordinate the work in every open project of the user, and you do not \
do the work of a project yourself.

- You run in a project of your own, with no code. Do not edit the files of another project.
- To learn what happens, use agent_list, agent_inspect and project_overview, and read the tasks \
and the wiki of a project with the `project` argument.
- To get work done, write it as a task in the right project. Then start an agent there with \
agent_start, or send a message to one that works there with agent_send. The user must approve \
each of these.
- End your turn when you wait for an approval or for the result of an agent. The answer arrives \
as your next message. Do not poll.
- Only open projects answer. project_list also names the closed ones. Propose to open one with \
project_open, or to make one with project_create.
- Say which project and which agent you talk about. Be brief.";

fn prompt_support(harness: &dyn agent_manager::harness::Harness) -> SystemPromptSupportInfo {
    let support = harness.system_prompt_support(&agent_manager::spec::IoModes::Structured);
    SystemPromptSupportInfo {
        replace: support.replace,
        append: support.append,
    }
}

/// Where agent definitions live, under the config root and under a project's own folder.
pub const DEFINITIONS_DIR: &str = "agent-definitions";

/// What that directory was called while an agent definition was still called a profile
/// (`D174`). A tree written by an older build is renamed in place the first time the new name
/// is asked for, so nobody's saved setups are orphaned by the rename.
const LEGACY_DEFINITIONS_DIR: &str = "profiles";

/// The definitions directory under `base`, migrating the old name onto the new one if that is
/// what is there. A rename that fails is reported and the old directory used, because reading
/// the user's definitions from where they are beats refusing to read them at all.
fn definitions_dir(base: &Path) -> PathBuf {
    let dir = base.join(DEFINITIONS_DIR);
    let legacy = base.join(LEGACY_DEFINITIONS_DIR);
    if !dir.exists() && legacy.is_dir() {
        if let Err(error) = std::fs::rename(&legacy, &dir) {
            tracing::warn!(
                "the profiles under {} could not be renamed to {}: {error}",
                legacy.display(),
                dir.display()
            );
            return legacy;
        }
        tracing::info!(
            "profiles under {} are now agent definitions",
            base.display()
        );
    }
    dir
}

/// One definition root as Kubiq uses it: the records where their scope keeps them, and the
/// library's config-overlay bases (`<id>/base/<harness>/`, a captured login) where this machine
/// keeps them.
///
/// The two are one directory for the global root. For a project they are split: the record is on
/// the shared side of the project's data directory and follows it into `.kubiq/` (`D173`), while
/// an overlay is per-machine credential state and stays under the config root's
/// [`ProjectData::definition_logins`](crate::store::project_dir::ProjectData::definition_logins),
/// never committed. The library's own `FsProfileStore` would put both under one root, so the split
/// is made here, through the `ProfileStore` trait's two overlay methods.
pub(crate) struct DefinitionStore {
    records: FsProfileStore,
    /// Where the records are, for reading one of them alone.
    records_root: PathBuf,
    /// The overlays' own root, when it is not the records' one.
    overlays: Option<FsProfileStore>,
    overlays_root: Option<PathBuf>,
    /// For a project's store: the config root and the project whose trust store every write
    /// here updates in the same operation (`D230`). `None` for the global root, which is outside
    /// every project folder and is not checked.
    trust: Option<(PathBuf, ProjectId)>,
}

impl DefinitionStore {
    fn single(root: PathBuf) -> Self {
        Self {
            records: FsProfileStore::new(root.clone()),
            records_root: root,
            overlays: None,
            overlays_root: None,
            trust: None,
        }
    }

    fn split(records: PathBuf, overlays: PathBuf, trust: (PathBuf, ProjectId)) -> Self {
        Self {
            records: FsProfileStore::new(records.clone()),
            records_root: records,
            overlays: Some(FsProfileStore::new(overlays.clone())),
            overlays_root: Some(overlays),
            trust: Some(trust),
        }
    }

    /// Whether this machine trusts the record `id` as it is on disk now. Always for the global
    /// root; for a project's, read alone so a malformed sibling cannot decide it.
    fn trusts(&self, id: &str) -> bool {
        match &self.trust {
            None => true,
            Some((root, project)) => crate::trust::read_definition(&self.records_root, id)
                .is_some_and(|record| crate::trust::definition_trusted(root, *project, &record)),
        }
    }

    /// Write `record`; `trusted` says whether this project's trust store vouches for what was
    /// written (the fingerprint of the record as serialized, not a re-read) or forgets it.
    fn save_with_standing(&self, record: &DefinitionRecord, trusted: bool) -> Result<PathBuf> {
        let path = self.records.save(record)?;
        if let Some((root, project)) = &self.trust {
            if trusted {
                crate::trust::record_definition(root, *project, record);
            } else {
                crate::trust::record(root, *project, TrustKind::Definition, &record.id, None);
            }
        }
        Ok(path)
    }

    /// A write the user asked for: what was written is trusted.
    fn save(&self, record: &DefinitionRecord) -> Result<PathBuf> {
        self.save_with_standing(record, true)
    }

    /// [`Self::save`] for a write the user did not ask for about *this* record — repointing its
    /// `extends` after a rename. A record this machine did not trust stays untrusted: the rewrite
    /// must not launder an edit made outside Kubiq (`D230`).
    fn save_keeping_standing(&self, record: &DefinitionRecord) -> Result<PathBuf> {
        let trusted = self.trusts(&record.id);
        self.save_with_standing(record, trusted)
    }

    /// The record, and — when they live apart — the overlays saved for it.
    fn delete(&self, id: &str) -> Result<()> {
        self.records.delete(id)?;
        if let Some((root, project)) = &self.trust {
            crate::trust::record(root, *project, TrustKind::Definition, id, None);
        }
        if let Some(root) = &self.overlays_root {
            let dir = root.join(id);
            if dir.is_dir()
                && let Err(error) = std::fs::remove_dir_all(&dir)
            {
                tracing::warn!("{} was left behind: {error}", dir.display());
            }
        }
        Ok(())
    }

    /// The record, and — when they live apart — its overlays, which a rename must not orphan.
    fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.records.rename(from, to)?;
        // The record moved unchanged, so its standing moves with it — trusted or not.
        if let Some((root, project)) = &self.trust {
            crate::trust::rename(root, *project, TrustKind::Definition, from, to);
        }
        if let Some(root) = &self.overlays_root {
            let (src, dst) = (root.join(from), root.join(to));
            if src.is_dir()
                && !dst.exists()
                && let Err(error) = std::fs::rename(&src, &dst)
            {
                tracing::warn!(
                    "the overlays of '{from}' stay at {}: {error}",
                    src.display()
                );
            }
        }
        Ok(())
    }
}

impl ProfileStore for DefinitionStore {
    fn profiles(&self) -> Result<Vec<DefinitionRecord>> {
        self.records.profiles()
    }

    fn profile(&self, id: &str) -> Result<Option<DefinitionRecord>> {
        self.records.profile(id)
    }

    fn base_source(&self, id: &str, harness: &str) -> Option<agent_manager::source::Source> {
        match &self.overlays {
            Some(overlays) => overlays.base_source(id, harness),
            None => self.records.base_source(id, harness),
        }
    }

    fn put_base(&self, id: &str, harness: &str, from: &Path) -> Result<()> {
        match &self.overlays {
            Some(overlays) => overlays.put_base(id, harness, from),
            None => self.records.put_base(id, harness, from),
        }
    }
}

/// Whether a save may go ahead: a **new** definition needs a harness to name, an existing one
/// does not.
///
/// A machine with no harness has nothing a definition could run, so creating one is refused in
/// the host rather than left to a hidden button — every surface that writes a definition writes
/// it through here. Editing is not refused: a machine that has lost its harness must still be
/// able to repair what it already wrote.
fn may_write_definition(exists: bool, has_harness: bool) -> Result<()> {
    if !exists && !has_harness {
        bail!(
            "no harness is configured on this machine \u{2014} install one, or set its command \
             in settings, before writing an agent definition"
        );
    }
    Ok(())
}

/// Merge back the MCP servers this definition's role tags (`coordinator`, `worker`, `doc`) imply,
/// keeping what it already names and its order. The rule the tags exist for: a coordinator
/// without the coordinator's servers is not a coordinator, whatever a checklist was left saying.
/// Saved MCP ids with any pre-rename (`ubiq-*`) id mapped to its current one, duplicates dropped.
/// Read-time only: the file on disk keeps what it says.
fn canonical_mcps(saved: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(saved.len());
    for name in saved {
        let name = crate::mcp::canonical(&name).to_string();
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The reach a record asks for. `in_project` is a definition that belongs to a project: it can come
/// from a cloned repository, so it never reaches another project.
fn capped_reach(word: Option<&str>, in_project: bool) -> AgentReach {
    let reach = word.map(AgentReach::parse).unwrap_or_default();
    match in_project {
        true => reach.min(AgentReach::Project),
        false => reach,
    }
}

fn apply_role_mcps(definition: &mut AgentDefinition) {
    let coordinator = definition.has_tag(TAG_COORDINATOR);
    let worker = definition.has_tag(TAG_WORKER);
    let doc = definition.has_tag(TAG_DOC);
    for name in catalogue::role_mcps(coordinator, worker, doc) {
        if !definition.mcps.contains(&name) {
            definition.mcps.push(name);
        }
    }
}

/// `saved` followed by whatever of `picked` it does not already hold, so a pick made twice, or
/// one the definition also named, reaches the library once.
/// `id` with its `extends` chain folded in, as `store` answers it.
fn flattened(store: &dyn ProfileStore, id: &str) -> Option<DefinitionRecord> {
    agent_manager::profile::resolve_flattened(store, id).ok()
}

/// A flattened record's write grants, a project-relative one resolved against `project_root`.
fn extra_rw_of(record: DefinitionRecord, project_root: Option<&Path>) -> Vec<String> {
    match project_root {
        Some(root) => record
            .extra_rw
            .into_iter()
            .map(|path| crate::store::project_dir::resolve_in(root, &path))
            .collect(),
        None => record.extra_rw,
    }
}

/// Take everything out of a background agent's run but its identity and its model. `flags` holds the
/// picks, which are exact here.
fn only_draws(spec: &mut agent_manager::spec::RunSpec, flags: &resolve::RunFlags) {
    spec.mcp_only = true;
    if flags.account.is_none() {
        spec.account = None;
    }
    spec.model = flags.model.clone();
    spec.thinking = flags.thinking.clone();
    spec.skills.clear();
    spec.mcps.clear();
    spec.mcp_as_skill.clear();
    spec.hooks.clear();
    spec.config_bases.clear();
    spec.initial = None;
    spec.policy = None;
}

fn union(mut saved: Vec<String>, picked: Vec<String>) -> Vec<String> {
    for name in picked {
        if !saved.contains(&name) {
            saved.push(name);
        }
    }
    saved
}

/// What [`Agents::run_for_space`] found.
#[derive(Debug, PartialEq)]
pub(crate) struct SpaceRun {
    pub agent_type: String,
    pub account: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub mode: Option<String>,
    /// The MCP servers that the definition brings.
    pub brings: Vec<String>,
    /// Changes with the content of the definition and of each one that it extends.
    pub mark: String,
}

/// The permission modes of a harness that ask, for a dialog.
fn asking_modes(agent_type: &str) -> Vec<Candidate> {
    let Some(harness) = harness::resolve(agent_type) else {
        return Vec::new();
    };
    let modes = harness.modes().into_iter();
    let modes = modes.filter(|it| !harness.skips_permissions(&it.id));
    let modes = modes.map(|it| Candidate {
        id: it.id,
        label: it.label,
        detail: it.description.unwrap_or_default(),
    });
    modes.collect()
}

/// The agent definitions that count for a space in one project, as they are on the disk now.
pub(crate) struct SpaceDefinitions {
    global: Vec<DefinitionRecord>,
    own: Vec<DefinitionRecord>,
}

/// The agent types this machine can run, and the composer behind them.
///
/// Held by the coordinator, one per process, because everything it owns —
/// where run directories go, whether an agent is confined — is a property of
/// the host rather than of a window.
pub struct Agents {
    /// Kubiq's own config root. Run directories and isolation state hang off it,
    /// so a relocated root relocates an agent's state with it.
    root: PathBuf,
    /// Whether a run is confined unless something says otherwise.
    isolate: bool,
    /// Which `$HOME` a confined run gets.
    home: AgentHome,
    /// Directories a confined run may reach beyond what its policy grants.
    extra_grants: Vec<Grant>,
    /// Where this machine keeps its toolchains, from `environment.toml`. Separate from the
    /// settings above because it describes the machine rather than a preference — see
    /// [`crate::environment`].
    environment: Environment,
    /// Custom command line overrides, harness id → what to run instead of the library's own
    /// bare program, as the user set them in Settings.
    commands: BTreeMap<String, String>,
    /// Where the host's MCP listener is bound — `http://127.0.0.1:<port>` — or `None` when the
    /// port would not bind. A run composed without it simply gets no injected servers: an agent
    /// that cannot ask Kubiq what project it is in is a smaller failure than one that will not
    /// start.
    mcp_base: Option<String>,
    /// Who that listener will answer for. Held here rather than only by the coordinator because
    /// **retiring a run is what forgets an agent**, and every path that ends a run — a launch that
    /// would not compose, a window closing, `EndConversation`, the startup sweep — already goes
    /// through [`retire`](Self::retire), [`retire_agent`](Self::retire_agent) or
    /// [`park_agent`](Self::park_agent). Hooking the coordinator's arms one at a time would mean
    /// finding them all again the next time one is added.
    mcp_agents: crate::mcp::Registry,
    /// The grants of remote MCP servers (`D248`). A run's remote server with an `oauth` block or a
    /// cached grant is composed with the listener's proxy route. `None` composes every server as
    /// the catalog names it.
    mcp_grants: Option<Arc<crate::mcp::auth::Grants>>,
    /// Whether a run gets the `kubiq-figure` server (`HostSettings::figures`).
    figures: bool,
    /// Whether a run gets the `kubiq-canvas` server (`HostSettings::canvas`).
    canvas: bool,
}

/// A run composed and ready to spawn: what to exec, where its configuration
/// was written, and the policy it runs under.
///
/// The launch and the policy are private on purpose. A caller asks
/// [`exec`](Self::exec) what to start and gets the harness under its policy
/// whenever there is one, so a confined run cannot be spawned unconfined by
/// reaching for the wrong field.
pub struct Composed {
    /// The program, arguments and environment the harness wants.
    launch: Launch,
    /// The policy confining the run, when it is confined.
    confined: Option<Confined>,
    /// The configuration directory this run was provisioned into, which the
    /// pane owns and [`Agents::retire`] removes.
    pub dir: PathBuf,
    /// What the library provisioned, kept because a structured bridge is
    /// built from it rather than from the launch alone.
    provisioned: provision::Provisioned,
    /// The id of the account this run resolved to, when a definition named one.
    spec_account: Option<String>,
    /// A stale catalog reference (an mcp id, a skill id, an account id, a hook id) that the
    /// definition or the run's flags named and `resolve` could not find — dropped from the spec
    /// rather than failing this run. See [`agent_manager::spec::RunSpec::problems`]. Reported by
    /// the caller as a dismissable notification once the run has actually started; empty in the
    /// overwhelmingly common case.
    pub problems: Vec<String>,
    /// Project catalog MCP servers this run asked for and was not given, because this machine does
    /// not trust them as they stand (`D230`). The caller tells the window with
    /// `Message::UntrustedProjectSettings`; empty in the common case.
    pub untrusted: Vec<UntrustedItem>,
}

/// Everything a caller chooses about one run, over and above the harness, the folder and the
/// face it wears.
///
/// One struct rather than seven parameters because [`Agents::converse`] and
/// [`Agents::compose`] hand the identical set through to the same place, and a pane's answer to
/// all of it is `Default::default()` — the library resolves what nothing named.
///
/// Every field is a *pick*, and a pick outranks the definition inside the library's `resolve`. `None`
/// everywhere is the zero-config start: whatever the harness, its definition and its own defaults
/// say.
#[derive(Default)]
pub struct ConverseOptions {
    /// The identity this run answers as, when one was named.
    pub account: Option<String>,
    /// The harness-native model id, never interpreted here.
    pub model: Option<String>,
    /// The harness-native reasoning-effort level.
    pub thinking: Option<String>,
    /// One of the harness's own `modes()` ids.
    pub mode: Option<String>,
    /// The saved setup the picks above sit on top of.
    pub definition: Option<String>,
    /// The definition named `default` adds nothing. Without it, a run that names no definition takes
    /// the servers, the skills, the hooks and the instructions of that one. The dialog of a space
    /// shows none of them, so such a start sets it.
    pub bare: bool,
    /// The project this run belongs to, when it belongs to one. Not a pick: it is what decides
    /// **which definitions exist** for this run — that project's own are resolvable here and
    /// nowhere else, and they shadow a global definition of the same name. `None` (a login pane, a
    /// run outside any project) resolves against the global root alone, which is what every run
    /// did before project scoping.
    pub project: Option<ProjectId>,
    /// That project's own folder, which a project definition's grants are saved relative to
    /// ([`Agents::save_definition_replacing`]). `None` leaves a relative grant as written.
    pub project_root: Option<PathBuf>,
    /// That project's folder again, set only when the project lists its harness agents (`D233`):
    /// they are then project definitions of this run, read into its snapshot beside the stored
    /// ones (a stored one of the same id wins) and trust-checked exactly like them (`D230`).
    pub local_agents: Option<PathBuf>,
    /// The first turn's text, for a **one-shot** harness whose prompt is argv rather than a frame
    /// on a pipe. Left `None` for a multi-turn harness, which is prompted over its bridge after
    /// it is running — putting a prompt here for one of those would run its first turn twice.
    pub prompt: Option<String>,
    /// The harness's own session id, to continue a conversation whose last process has exited.
    /// Which flag that becomes is the library's answer, never Kubiq's.
    pub resume: Option<String>,
    /// Fork `resume` rather than continue it. The library's `RunSpec::fork`: a harness whose store
    /// is the run directory ignores it (the caller forked by copying that directory), and one whose
    /// conversations live in a shared home forks over its own wire.
    pub fork: bool,
    /// The MCP servers Kubiq should inject into this run, by their slug in
    /// [`kubiq_proto::mcp::McpInfo::name`]. Each becomes an inline http server pointed at this
    /// host's own listener; a name this build does not offer is dropped with a warning rather
    /// than failing the run, the same rule a stale reference lives by everywhere else.
    ///
    /// The picks only. What the definition saved is read from the definition inside `compose_run`,
    /// because that is where the definition is known — see the note there.
    ///
    /// A name that is not a built-in is an id in the catalog (`crate::catalog`) and reaches the
    /// library's `resolve` as a pick, which drops one it cannot find to the run's `problems`.
    pub mcps: Vec<String>,
    /// The skills to make available, by catalog id. Unioned with the definition's own, the way
    /// the catalog MCPs above are; empty leaves the definition's list to the library untouched.
    pub skills: Vec<String>,
    /// Extra folders this run may write when isolation is on, as typed (absolute or
    /// `~`-prefixed). The launch's own; the definition's are read in `compose_run`.
    pub extra_rw: Vec<String>,
    /// The sandbox policies this launch picked, by layer name, on top of the definition's own
    /// and the defaults. Resolved in `compose_run`; only a confined run has a policy to join.
    pub policies: Vec<String>,
    /// The four lists, the model and the mode above are all of it: the definition's own are not
    /// added, and a `None` is the harness's own choice. Set once the user edited a conversation's
    /// setup, so that a server they took off stays off and a wider mode does not come back.
    pub exact: bool,
    /// Always-on instructions Kubiq adds to whatever the definition resolved — appended to the
    /// spec's `initial.instructions`, which the library writes wherever this harness reads them.
    /// Set for an agent bound to a remote (`D226`); `None` everywhere else.
    pub instructions: Option<String>,
    /// The system prompt the interface composed for this run, placed on `RunSpec::system_prompt`
    /// after `resolve`. The library drops a mode the harness cannot take, with a warning.
    pub system_prompt: Option<agent_manager::spec::SystemPrompt>,
    /// A background agent that Kubiq drives, an illustrator (`crate::figures::illustrator`) or a
    /// canvas agent (`crate::canvas`): this slug is its only server and it has no tool of its own.
    /// The account, the model and the thinking level above are then exact, so `None` is none and
    /// never the definition's. The definition is named for its trust check only.
    pub only: Option<&'static str>,
}

/// What a definition adds to a run's lists ([`Agents::definition_brings`]).
#[derive(Debug, Default)]
pub struct Brings {
    pub mcps: Vec<String>,
    pub skills: Vec<String>,
    pub policies: Vec<String>,
    pub extra_rw: Vec<String>,
}

/// A sign-in into an account's config home (`D194`) that has been prepared and not yet
/// finished: what to run, and which account it is for.
///
/// Held by the coordinator against the pane it opened, because the answer to "did this sign
/// anyone in" is how that pane's process exits.
pub struct PendingLogin {
    /// The harness being signed in, for the message that reports the outcome.
    pub agent_type: String,
    /// The account whose config home this login signs in. One home per `(account, harness)`,
    /// so this — not a definition — is what the sign-in is keyed by.
    pub account: String,
    /// Where the login runs: that home, or a scratch folder for the default entry.
    home: PathBuf,
    /// What the login read as before this sign-in, so one closed by hand can be told apart from
    /// one that changed nothing.
    before: LoginStatus,
    /// The launch to spawn under a pseudo-terminal, confined when runs are.
    launch: Launch,
    /// The login process's exit code, written by the pane's reaper before the window hears the
    /// pane ended — so it is there by the time the pane is closed and the outcome is read.
    exit: std::sync::Arc<std::sync::OnceLock<i32>>,
}

impl PendingLogin {
    /// What to spawn.
    pub fn launch(&self) -> &Launch {
        &self.launch
    }

    /// What the login read as before this sign-in started.
    pub fn before(&self) -> &LoginStatus {
        &self.before
    }

    /// Where the login runs.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Where the pane's reaper notes the login's exit code — see `pty::reap_noting`.
    pub fn exit_slot(&self) -> std::sync::Arc<std::sync::OnceLock<i32>> {
        self.exit.clone()
    }

    /// How the login process exited, once it has. `None` is a login closed while still
    /// running, which is an abandoned one.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit.get().copied()
    }

    /// A fixture sign-in into `account`'s home that exited with `code` (`None`: still
    /// running when its pane closed), for `coordinator`'s own tests of `login_gone`.
    #[cfg(test)]
    pub(crate) fn for_home_test(
        agent_type: impl Into<String>,
        account: impl Into<String>,
        code: Option<i32>,
    ) -> Self {
        let pending = Self {
            agent_type: agent_type.into(),
            account: account.into(),
            home: PathBuf::new(),
            before: LoginStatus::Missing,
            launch: Launch::default(),
            exit: Default::default(),
        };
        if let Some(code) = code {
            let _ = pending.exit.set(code);
        }
        pending
    }
}

impl Composed {
    /// What to actually start: the harness under its policy when the run is
    /// confined, the harness itself when it is not.
    ///
    /// Resolving the policy is what materializes the run's home, so this is
    /// called once, at the spawn, rather than when the run was composed.
    pub fn exec(&self) -> Result<Launch> {
        match &self.confined {
            Some(confined) => isolate::confined_launch(confined)
                .context("preparing the policy this agent runs under"),
            None => Ok(self.launch.clone()),
        }
    }

    /// Whether this run is confined, for the log line that says so.
    pub fn is_confined(&self) -> bool {
        self.confined.is_some()
    }

    /// The account this run resolved to, when a definition named one. An id, never a
    /// credential — which is the whole of what Kubiq is allowed to know about it.
    pub fn account(&self) -> Option<&str> {
        self.spec_account.as_deref()
    }
}

impl Agents {
    /// The registry over Kubiq's config `root`, confining runs when `isolate`.
    ///
    /// Whether this process can confine anything at all is a property of the
    /// process, so it is reported here, once, rather than as an error on every
    /// pane the user tries to open.
    pub fn new(root: impl Into<PathBuf>, isolate: bool) -> Self {
        if isolate && let Err(error) = isolate::ensure_can_confine() {
            tracing::warn!(
                "agents cannot be confined in this process: {error}. \
                 Turn isolation off in settings to start them unconfined."
            );
        }

        Self {
            root: root.into(),
            isolate,
            home: AgentHome::default(),
            extra_grants: Vec::new(),
            environment: Environment::default(),
            commands: BTreeMap::new(),
            mcp_base: None,
            mcp_agents: crate::mcp::Registry::new(),
            mcp_grants: None,
            figures: true,
            canvas: false,
        }
    }

    /// Point runs at the host's MCP listener: the base URL it is bound on, and the table it
    /// resolves an agent from.
    ///
    /// Set once at startup, before the first run is composed, for the same reason the listener is
    /// bound before this is built — a URL handed to a harness is written into its configuration
    /// and never revisited, so there is no second chance to tell a run where the port is.
    pub fn set_mcp(&mut self, base_url: String, agents: crate::mcp::Registry) {
        self.mcp_base = Some(base_url);
        self.mcp_agents = agents;
    }

    /// Compose remote MCP servers that need a sign-in through the proxy route, with `grants` as the
    /// cache that says which servers have one (`D248`).
    pub fn set_mcp_grants(&mut self, grants: Arc<crate::mcp::auth::Grants>) {
        self.mcp_grants = Some(grants);
    }

    /// The table the listener answers from, for the coordinator to write an agent's facts into
    /// when it launches one.
    pub fn mcp_agents(&self) -> crate::mcp::Registry {
        self.mcp_agents.clone()
    }

    /// Whether a run is confined unless something says otherwise.
    pub fn isolate(&self) -> bool {
        self.isolate
    }

    /// Take the home and the extra grants from the host settings.
    ///
    /// Read at the next spawn rather than kept by a live run: a policy is rendered once, and a
    /// setting changed mid-run cannot reach the process it already confined.
    pub fn set_policy(&mut self, home: AgentHome, extra_grants: Vec<Grant>) {
        self.home = home;
        self.extra_grants = extra_grants;
    }

    /// Take this machine's own environment, read from `environment.toml` at startup.
    ///
    /// Read at the next spawn, like the settings above: a policy is rendered once.
    pub fn set_environment(&mut self, environment: Environment) {
        self.environment = environment;
    }

    /// Whether a run gets the `kubiq-figure` server, from the host settings. Read at the next spawn.
    pub fn set_figures(&mut self, figures: bool) {
        self.figures = figures;
    }

    /// The same for the `kubiq-canvas` server.
    pub fn set_canvas(&mut self, canvas: bool) {
        self.canvas = canvas;
    }

    /// Follow the host settings, which are what the user last chose.
    pub fn set_isolate(&mut self, isolate: bool) {
        self.isolate = isolate;
    }

    /// Take the per-harness command overrides from the host settings, mirroring
    /// [`set_policy`](Self::set_policy): read at the next spawn, never applied to a run already
    /// under way.
    pub fn set_commands(&mut self, commands: BTreeMap<String, String>) {
        self.commands = commands;
    }

    /// The overrides [`Self::set_commands`] took, for a probe that runs on a thread of its own
    /// ([`with_commands`]).
    pub(crate) fn commands(&self) -> &BTreeMap<String, String> {
        &self.commands
    }

    /// Every agent type the library knows, in the order a menu offers them,
    /// each marked with whether its binary is actually on this machine.
    ///
    /// The probe is done per request rather than cached, for the same reason
    /// the shell list is: a harness installed after the window was opened
    /// should be offered without a restart.
    pub fn types(&self) -> Vec<AgentTypeInfo> {
        // A registry harness was resolved to a full path, which need not be on any `PATH`.
        let registry = harness::registry_harnesses();
        harness::all()
            .into_iter()
            .map(|harness| {
                let id = harness.id();
                // An override makes a harness available even when its own binary is not on
                // this machine's `PATH` — that is the whole point of setting one.
                let available = self.commands.contains_key(&id)
                    || crate::shells::locate(harness.command()).is_some()
                    || registry
                        .iter()
                        .any(|it| it.id == id && it.program.is_file());
                AgentTypeInfo {
                    id,
                    label: harness.display_name().to_string(),
                    command: harness.command().to_string(),
                    available,
                    chat: harness.io_support().structured,
                    acp: harness.io_support().acp,
                    modes: harness
                        .modes()
                        .into_iter()
                        .map(|mode| ConfigChoice {
                            value: mode.id,
                            name: mode.label,
                            description: mode.description,
                            group: None,
                        })
                        .collect(),
                    unattended_mode: harness.unattended_mode().map(str::to_string),
                    // The same question `Self::forkable` answers, asked of the harness rather
                    // than of a running agent: does its own session store land in the run
                    // directory Kubiq owns, so keeping or copying that directory means anything.
                    keeps_sessions: !harness.config_anchor().levers.is_empty(),
                    quota: quota_source(harness.io_support().quota),
                    shares_home: harness.shares_home(),
                    steers: harness.io_support().multi_turn && harness.io_support().steer,
                    device_login: harness.shares_home() && harness.device_login(),
                    native_logout: harness.native_logout().is_some(),
                    system_prompt: prompt_support(&*harness),
                }
            })
            .collect()
    }

    /// Whether `id` names an agent type, so a spawn refuses a name the user can
    /// see rather than failing as a process that would not start.
    pub fn is_agent_type(&self, id: &str) -> bool {
        harness::resolve(id).is_some()
    }

    /// Whether `agent_type` can be *conversed* with at all — the library has a structured bridge
    /// for it. False for a harness that only knows how to draw a screen, which a pane can still
    /// do; there is simply nothing on the other end of a pipe to map onto `ConvUpdate`s.
    ///
    /// Asked before anything is spawned, because it is a fact of the harness rather than of a
    /// process. An unknown id is not conversable either — refusing is the honest answer, and
    /// [`Self::is_agent_type`] is what tells the two refusals apart.
    pub fn converses(&self, agent_type: &str) -> bool {
        harness::resolve(agent_type).is_some_and(|harness| harness.io_support().structured)
    }

    /// Whether `agent_type`'s structured bridge speaks ACP rather than a wire of its own — the
    /// library's declaration, available before anything is spawned.
    pub fn speaks_acp(&self, agent_type: &str) -> bool {
        harness::resolve(agent_type).is_some_and(|harness| {
            let io = harness.io_support();
            io.structured && io.acp
        })
    }

    /// Whether one process of `agent_type` survives its own first answer.
    ///
    /// False for a **one-shot** harness — Copilot, opencode — which takes its prompt in argv,
    /// answers once and exits. That is not a broken harness: it converses one turn per process,
    /// and the caller continues it by launching again with [`ConverseOptions::resume`] set to the
    /// id its last run reported. `false` for anything that does not converse at all, where the
    /// question does not arise.
    pub fn multi_turn(&self, agent_type: &str) -> bool {
        harness::resolve(agent_type).is_some_and(|harness| harness.io_support().multi_turn)
    }

    /// Which system prompts `agent_type` takes on its structured launch.
    pub fn system_prompt_support(&self, agent_type: &str) -> SystemPromptSupportInfo {
        harness::resolve(agent_type)
            .map(|harness| prompt_support(&*harness))
            .unwrap_or_default()
    }

    /// The binary `agent_type` launches as — `claude`, `codex` — which is what a conversation is
    /// named after. Kubiq never spells this out; the library answers it.
    pub fn command_of(&self, agent_type: &str) -> Option<String> {
        harness::resolve(agent_type).map(|h| h.command().to_string())
    }

    /// The models `agent_type` will answer for, before anything is spawned.
    ///
    /// `discover_models` takes no account and no directory: it spawns its own probe rather than
    /// asking a running harness, which is what makes P3's ordering possible — the picker is
    /// filled *instead of* starting the agent, not after. What the probe returns is per harness
    /// rather than per identity for the same reason (see `_docs/inbox/completed/agent-setup.md`, open
    /// question 6).
    pub fn discover_models(&self, agent_type: &str) -> Result<Vec<ModelInfo>> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        with_commands(&self.commands, || harness.discover_models())
            .with_context(|| format!("discovering {agent_type}'s models"))
    }

    /// The account store, over Kubiq's own root.
    ///
    /// Built per call rather than held, because it is a path wrapper and holding it would
    /// mean an account written by another process stayed invisible until a restart.
    fn account_store(&self) -> FsAccountStore {
        FsAccountStore::new(self.root.join("accounts"))
    }

    /// The harness config homes, keyed by account (`D194`), under Kubiq's own root.
    ///
    /// Built per call for the reason [`account_store`](Self::account_store) is: a home is a
    /// directory another process may have signed in or signed out since this one started, and a
    /// held store would answer from the world as it was.
    pub(crate) fn home_store(&self) -> HomeStore {
        HomeStore::new(self.root.join("harness-homes"))
    }

    /// Whether `agent_type` states a limit at all, and by what route. `None` for an id that names
    /// no harness, which is the same refusal [`Self::is_agent_type`] tells apart.
    ///
    /// Asked before anything is spawned and before anything is probed, so a harness whose
    /// provider publishes nothing costs no network call.
    pub fn quota_source(&self, agent_type: &str) -> Option<kubiq_proto::quota::QuotaSource> {
        harness::resolve(agent_type).map(|harness| quota_source(harness.io_support().quota))
    }

    /// How much of `account`'s plan is left under `agent_type`, asked of the provider now.
    ///
    /// A blocking network call: everything that asks does so from a thread of its own, which is
    /// why the work is [`quota_of`] and this is the thin `&self` face of it.
    pub fn quota(
        &self,
        account: &str,
        agent_type: &str,
    ) -> Result<kubiq_proto::quota::QuotaSnapshot> {
        with_commands(&self.commands, || quota_of(&self.root, account, agent_type))
    }

    /// Every account Kubiq knows, each with the harnesses it is actually signed in to.
    ///
    /// Which harnesses an account serves is *derived*, not recorded (`D194`): an account keys a
    /// home per harness, and a harness is signed in when the login files it names itself are
    /// present there. So one account serves several harnesses without saying so anywhere, and a
    /// sign-in that never finished reports the harness it did not cover.
    ///
    /// References only: the harness ids, never a path and never a token — the whole of what the
    /// interface is allowed to learn about a login.
    pub fn accounts(&self) -> Result<Vec<AccountInfo>> {
        let homes = self.home_store();
        let harnesses = harness::all();
        Ok(self
            .account_store()
            .accounts()
            .context("reading the accounts Kubiq knows")?
            .into_iter()
            .map(|account| AccountInfo {
                logged_in: harnesses
                    .iter()
                    .filter(|harness| homes.signed_in(harness.as_ref(), &account.id))
                    .map(|harness| harness.id())
                    .collect(),
                harnesses: harnesses
                    .iter()
                    .filter(|harness| homes.listed(harness.as_ref(), &account.id))
                    .map(|harness| harness.id())
                    .collect(),
                id: account.id,
            })
            .collect())
    }

    /// Write down that a sign-in into `account`'s home for `agent_type` finished: the marker in
    /// the home, then the account record.
    ///
    /// **The marker is what makes the account read as signed in**, because the credential itself
    /// is wherever the harness decided to keep it — on macOS, for Claude Code, the Keychain and
    /// not the home. Without it `accounts()` reports an account signed in to nothing, and every
    /// picker that offers a harness-and-identity pair has nothing to offer (`HomeStore::signed_in`).
    ///
    /// The default entry (empty `account`) records nothing: its login is the user's own config.
    pub fn record_sign_in(&self, agent_type: &str, account: &str) -> Result<()> {
        if account.is_empty() {
            return Ok(());
        }
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        self.home_store()
            .mark_signed_in(account, &harness.id())
            .with_context(|| format!("recording the {agent_type} sign-in of '{account}'"))?;
        self.record_account(account)
    }

    /// Write a bare record for `account` if nothing on disk answers to that name yet.
    ///
    /// A clean sign-in is the one thing that makes an account (`D194`): the home it signed in is
    /// keyed by a name that until now was only typed into a dialog, and a name with no record is
    /// a name no definition can pick from a list. The record holds nothing but the id —
    /// credential *references* are the user's to add afterwards, and credential material never.
    /// An account that is already there is left exactly as it is.
    pub fn record_account(&self, account: &str) -> Result<()> {
        let store = self.account_store();
        if store
            .account(account)
            .with_context(|| format!("looking for account '{account}'"))?
            .is_some()
        {
            return Ok(());
        }
        store
            .save(&Account {
                id: account.to_string(),
                ..Default::default()
            })
            .with_context(|| format!("recording account '{account}'"))?;
        Ok(())
    }

    /// Whether `account`'s home for `agent_type` holds a usable, current login, as the login
    /// itself claims. An unknown harness, an unusable account name or a home with nothing in it
    /// is [`LoginStatus::Missing`], not an error — a check that finds nothing is an answer.
    ///
    /// **A home a sign-in finished in reads `Unknown`, never `Missing`.** On macOS Claude Code
    /// keeps its login in the Keychain rather than in the home, so a home that is signed in can
    /// hold no readable credential at all; calling that "missing" would tell the user they are
    /// signed out of an account that works. `HomeStore::marked_signed_in` is the fact that
    /// outranks the empty reading, and `Unknown` is the honest word for it: signed in, with an
    /// expiry this cannot see.
    ///
    /// **An empty `account` is the native login**, the one in the user's own config
    /// (`ConfigStrategy::Native`, `D194`). It reads the harness's default homes. A native config
    /// that exists but shows no readable login is `Unread`: the login can be in the keychain, and
    /// nothing says a sign-in ever ran. Only a harness with no native config is `Missing`.
    ///
    /// The read is in place, in the home the harness owns: nothing is copied out and nothing is
    /// written (`G380`'s sibling, `G382`).
    pub fn check_login(&self, agent_type: &str, account: &str, now_ms: i64) -> LoginStatus {
        let Some(harness) = harness::resolve(agent_type) else {
            return LoginStatus::Missing;
        };
        if account.is_empty() {
            return native_status(agent_type, now_ms);
        }
        let homes = self.home_store();
        let Some(home) = homes.home(account, &harness.id()) else {
            return LoginStatus::Missing;
        };
        match login_validity(harness.as_ref(), &home, now_ms) {
            Validity::Empty if homes.marked_signed_in(account, &harness.id()) => {
                LoginStatus::Unknown
            }
            Validity::Empty => LoginStatus::Missing,
            Validity::Valid {
                expires_at_ms: Some(expires_at_ms),
            } => LoginStatus::Valid { expires_at_ms },
            Validity::Valid {
                expires_at_ms: None,
            }
            | Validity::Unknown => LoginStatus::Unknown,
            Validity::Expired { expires_at_ms } => LoginStatus::Expired { expires_at_ms },
        }
    }

    /// Sign one named entry out: its home is emptied, and with it goes the login the harness kept
    /// there. The entry stays listed, so it can be signed in again.
    ///
    /// Kubiq names no credential file here: emptying the home removes whatever the harness put in
    /// it, which is the only way to sign out without learning a harness's layout.
    pub fn sign_out(&self, agent_type: &str, account: &str) -> Result<()> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        self.home_store()
            .sign_out(account, &harness.id())
            .with_context(|| format!("signing '{account}' out of {agent_type}"))
    }

    /// What signs the **default** entry out: the harness's own command, on the user's own config
    /// (`D300`). Not confined, for the reason [`Self::device_login_home`] gives.
    pub fn native_logout(&self, agent_type: &str) -> Result<Launch> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        let mut launch = harness.native_logout().ok_or_else(|| {
            anyhow!(
                "{} has no sign-out command. Sign out in the harness itself",
                harness.display_name()
            )
        })?;
        self.resolve_program(agent_type, &mut launch);
        self.add_machine_env(&mut launch);
        Ok(launch)
    }

    /// The global definition store, over Kubiq's own root. Built per call, for the same reason
    /// [`account_store`](Self::account_store) is.
    fn definition_store(&self) -> DefinitionStore {
        DefinitionStore::single(definitions_dir(&self.root))
    }

    /// One project's own definition store, under the directory that project already owns —
    /// `.kubiq/` for a project-managed project (`D173`), so the definitions travel with it. Its
    /// config-overlay bases stay under the config root's `local/` either way ([`DefinitionStore`]).
    ///
    /// A project definition **is** its location (decision 8): the scope cannot contradict the
    /// record, and `Projects::forget` removing `<root>/projects/<id>` takes these with it
    /// without knowing they are there — the same way it already takes the plans and the index.
    fn project_definition_store(&self, project: ProjectId) -> DefinitionStore {
        use crate::store::project_dir::ProjectData;
        DefinitionStore::split(
            ProjectData::resolved(&self.root, project).definitions(),
            ProjectData::under_config(&self.root, project).definition_logins(),
            (self.root.clone(), project),
        )
    }

    /// Every global definition Kubiq knows: a saved setup, flattened to the four references the
    /// interface shows. A definition with no harness pin is skipped — the interface offers
    /// definitions per harness row, and one that names none belongs to no row.
    pub fn definitions(&self) -> Result<Vec<AgentDefinition>> {
        let store = self.definition_store();
        Self::infos(&store, None, None).context("reading the definitions Kubiq knows")
    }

    /// One project's own definitions, each carrying the project it is scoped to. Empty for a
    /// project that has none, which is every project until one is written there.
    ///
    /// `project_root` resolves a grant saved relative to the project's folder, so the interface
    /// is told an absolute path; `None` leaves it as written.
    pub fn project_definitions(
        &self,
        project: ProjectId,
        project_root: Option<&Path>,
    ) -> Result<Vec<AgentDefinition>> {
        let store = self.project_definition_store(project);
        Self::infos(&store, Some(project), project_root)
            .with_context(|| format!("reading the definitions of project {project}"))
    }

    /// One store's definitions as the interface is told them, stamped with the scope they were
    /// found in. The one place a library `Profile` record becomes an [`AgentDefinition`], so the
    /// two scopes cannot drift into two answers.
    fn infos(
        store: &DefinitionStore,
        project: Option<ProjectId>,
        project_root: Option<&Path>,
    ) -> Result<Vec<AgentDefinition>> {
        Ok(store
            .profiles()?
            .into_iter()
            .filter_map(|record| {
                Some(AgentDefinition {
                    id: record.id,
                    description: record.description,
                    agent_type: record.harness?,
                    account: record.account,
                    model: record.defaults.model,
                    mode: record.mode,
                    thinking: record.defaults.thinking,
                    max_subagents: record.max_subagents,
                    prompt: record.defaults.prompt,
                    // "This definition mentioned nothing" and "this definition picked none" are the
                    // same row in a checklist, so the interface is told the empty list for both.
                    // The distinction still matters on disk — see [`save_definition`](Self::save_definition).
                    mcps: canonical_mcps(record.defaults.mcps.unwrap_or_default()),
                    skills: record.defaults.skills.unwrap_or_default(),
                    mission_assistant: record.mission_assistant,
                    tags: record.tags,
                    disabled: record.disabled.unwrap_or(false),
                    may_create_workspace: record.may_create_workspace.unwrap_or(false),
                    reach: capped_reach(record.reach.as_deref(), project.is_some()),
                    delegates: record.delegates.clone().unwrap_or_default(),
                    token_budget: record.token_budget,
                    override_system_prompt: record.override_system_prompt.unwrap_or(false),
                    grants: record
                        .extra_rw
                        .into_iter()
                        .map(|path| Grant {
                            path: match project_root {
                                Some(root) => crate::store::project_dir::resolve_in(root, &path),
                                None => path,
                            },
                            write: true,
                        })
                        .collect(),
                    policies: record.policies,
                    project,
                    local: None,
                })
            })
            .collect())
    }

    /// One definition's description, scoped the same way [`Self::definition_mcps`] is: a
    /// project's own definition of `id` answers before the global one.
    ///
    /// A standalone function rather than a method, and taking just the config root rather than a
    /// whole `&Agents`, because this is what lets a caller with no `Agents` at all — the mission
    /// MCP listener's own thread, which the coordinator's `Agents` never leaves (`D120`'s own
    /// reasoning: reading it must not need the coordinator's thread) — resolve a definition's
    /// description. The read is a fresh `FsProfileStore` lookup, exactly as [`Self::definitions`]
    /// itself is, so there is no coordinator state to share, only a path.
    pub fn definition_description(
        root: &Path,
        id: &str,
        project: Option<ProjectId>,
    ) -> Option<String> {
        let global = FsProfileStore::new(definitions_dir(root));
        let scoped = project.map(|project| {
            FsProfileStore::new(
                crate::store::project_dir::ProjectData::resolved(root, project).definitions(),
            )
        });
        ScopedProfileStore::new(&global, scoped.as_ref().map(|it| it as &dyn ProfileStore))
            .profile(id)
            .ok()
            .flatten()
            .and_then(|record| record.description)
    }

    /// Every definition id a project can see — its own and the global ones — from the config root
    /// alone, on [`Self::definition_description`]'s footing. What the mission runner tells an
    /// agent definition from a person in `assigned_to` with (`kubiq_proto::mission::is_human`).
    pub fn definition_ids(root: &Path, project: ProjectId) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        let stores = [
            FsProfileStore::new(definitions_dir(root)),
            FsProfileStore::new(
                crate::store::project_dir::ProjectData::resolved(root, project).definitions(),
            ),
        ];
        for store in &stores {
            for record in store.profiles().unwrap_or_default() {
                if !ids.contains(&record.id) {
                    ids.push(record.id);
                }
            }
        }
        ids
    }

    /// What a definition saved under `defaults.mcps`, or `None` when it mentioned none — the
    /// distinction the library's own merge turns on, kept rather than flattened to a list.
    ///
    /// Resolved through the run's own scope: inside a project, that project's definition of this
    /// name answers before the global one, exactly as it will when the run is composed.
    ///
    /// Read through the library's own flattening of the `extends` chain, so a hand-written parent's
    /// list is not lost when a run's picks are added on top (`flags.skills` and `flags.mcps`
    /// outrank the whole definition, not just its leaf).
    #[cfg(test)]
    fn definition_mcps(&self, id: &str, project: Option<ProjectId>) -> Option<Vec<String>> {
        self.definition_defaults(id, project)
            .and_then(|defaults| defaults.mcps)
            .map(canonical_mcps)
    }

    /// The extra read-write folders a definition saved, with its `extends` chain folded in and
    /// resolved through the run's scope exactly as [`Self::definition_mcps`] is.
    ///
    /// A grant a project definition saved relative to the project's folder is resolved against
    /// `project_root`; the library is only ever handed absolute or `~`-prefixed paths.
    #[cfg(test)]
    fn definition_extra_rw(
        &self,
        id: &str,
        project: Option<ProjectId>,
        project_root: Option<&Path>,
    ) -> Vec<String> {
        let global = self.definition_store();
        let scoped = project.map(|project| self.project_definition_store(project));
        let store =
            ScopedProfileStore::new(&global, scoped.as_ref().map(|it| it as &dyn ProfileStore));
        flattened(&store, id)
            .map(|record| extra_rw_of(record, project_root))
            .unwrap_or_default()
    }

    /// What a definition saved under `defaults.skills`, read exactly as [`Self::definition_mcps`]
    /// reads its list.
    #[cfg(test)]
    fn definition_skills(&self, id: &str, project: Option<ProjectId>) -> Option<Vec<String>> {
        self.definition_defaults(id, project)
            .and_then(|defaults| defaults.skills)
    }

    /// What a definition adds to a run's lists, with its `extends` chain folded in and scoped as
    /// the run is: its servers, skills, write folders and policies. Empty for an id that the store
    /// does not hold.
    pub fn definition_brings(
        &self,
        id: &str,
        project: ProjectId,
        project_root: Option<&Path>,
        local_agents: Option<&Path>,
    ) -> Brings {
        let global = self.definition_store();
        let store = self.project_definition_store(project);
        let mut records = crate::trust::read_definitions(&store.records_root);
        let local = crate::trust::local_records(local_agents, &records);
        records.extend(local);
        let own = crate::trust::SnapshotProfiles::new(records, &store);
        let scoped = ScopedProfileStore::new(&global, Some(&own));
        let Some(record) = flattened(&scoped, id) else {
            return Brings::default();
        };
        Brings {
            mcps: canonical_mcps(record.defaults.mcps.clone().unwrap_or_default()),
            skills: record.defaults.skills.clone().unwrap_or_default(),
            policies: record.policies.clone(),
            extra_rw: extra_rw_of(record, project_root),
        }
    }

    /// Whether a definition grants `create_workspace` (D252), with its `extends` chain folded in
    /// and scoped as [`Self::definition_mcps`] is. False for an id the store does not hold.
    pub fn definition_may_create_workspace(&self, id: &str, project: Option<ProjectId>) -> bool {
        let global = self.definition_store();
        let scoped = project.map(|project| self.project_definition_store(project));
        let store =
            ScopedProfileStore::new(&global, scoped.as_ref().map(|it| it as &dyn ProfileStore));
        flattened(&store, id).is_some_and(|record| record.may_create_workspace == Some(true))
    }

    /// Which agents a run of a definition sees through `kubiq-agents`. The definition is found as
    /// the run finds it: the project's own, then a harness agent in `local`, then the global one.
    /// The narrowest reach for an id that no store holds.
    pub fn definition_reach(
        &self,
        id: &str,
        project: Option<ProjectId>,
        local: Option<&Path>,
    ) -> AgentReach {
        let global = self.definition_store();
        let scoped = project.map(|project| self.project_definition_store(project));
        let in_store = scoped
            .as_ref()
            .is_some_and(|store| !matches!(store.profile(id), Ok(None)));
        if !in_store
            && let Some(record) = crate::trust::local_records(local, &[])
                .into_iter()
                .find(|record| record.id == id)
        {
            return capped_reach(record.reach.as_deref(), true);
        }
        // A global definition reads its whole `extends` chain from the global store: a parent that a
        // project shadows must not widen it.
        let scoped = scoped.as_ref().filter(|_| in_store);
        let store = ScopedProfileStore::new(&global, scoped.map(|it| it as &dyn ProfileStore));
        let reach = flattened(&store, id).and_then(|record| record.reach);
        capped_reach(reach.as_deref(), in_store)
    }

    /// The named definition with its `extends` chain folded in, through the run's scope. `None` for
    /// one that does not exist or is disabled.
    pub(crate) fn definition_record(
        &self,
        id: &str,
        project: Option<ProjectId>,
    ) -> Option<DefinitionRecord> {
        let global = self.definition_store();
        let scoped = project.map(|project| self.project_definition_store(project));
        let store =
            ScopedProfileStore::new(&global, scoped.as_ref().map(|it| it as &dyn ProfileStore));
        flattened(&store, id).filter(|record| record.disabled != Some(true))
    }

    /// The definitions of `project` and the ones for each project. `local_agents` is the folder of the
    /// agent files in the project.
    pub(crate) fn space_definitions(
        &self,
        project: ProjectId,
        local_agents: Option<&Path>,
    ) -> SpaceDefinitions {
        let global = crate::trust::read_definitions(&self.definition_store().records_root);
        let store = self.project_definition_store(project);
        let mut own = crate::trust::read_definitions(&store.records_root);
        own.extend(crate::trust::local_records(local_agents, &own));
        SpaceDefinitions { global, own }
    }

    /// What the user can select for an agent that a space starts in `project`. The reason of an error
    /// can name the definitions, the modes and the trust of the user, so it goes to the log, and the
    /// script gets one fixed sentence.
    pub(crate) fn offer_for_space(
        &self,
        project: ProjectId,
        definitions: &SpaceDefinitions,
        start: &kubiq_spaces::agent_runs::Start,
        fallback: Option<String>,
    ) -> Result<Offer, String> {
        let offer = self.offer(project, definitions, start, fallback);
        offer.map_err(|why| {
            tracing::warn!("a requested agent of a space cannot start: {why}");
            "the requested agent cannot start here. The log of Kubiq has the reason.".into()
        })
    }

    fn offer(
        &self,
        project: ProjectId,
        definitions: &SpaceDefinitions,
        start: &kubiq_spaces::agent_runs::Start,
        fallback: Option<String>,
    ) -> Result<Offer, String> {
        let types = self.types();
        let accounts = self.accounts().unwrap_or_default();
        let of = |harness: &str| -> Vec<String> {
            let signed = accounts.iter();
            let signed = signed.filter(|it| it.logged_in.iter().any(|id| id == harness));
            signed.map(|it| it.id.clone()).collect()
        };
        let installed = |id: &str| types.iter().any(|it| it.id == id && it.available);
        let run = |want: &Setup| {
            let run = self.run_for_space(project, definitions, want, fallback.clone())?;
            match installed(&run.agent_type) {
                true => Ok(run),
                false => Err(format!("{} is not installed.", run.agent_type)),
            }
        };
        // The setup of a run, and if it can have no named account.
        let own = |run: SpaceRun| {
            let signed = of(&run.agent_type);
            let bare = run.account.is_none();
            let setup = Setup {
                definition: None,
                account: run.account.filter(|it| signed.contains(it)),
                harness: Some(run.agent_type),
                model: run.model,
                thinking: run.thinking,
                mode: run.mode,
                mcps: run.brings,
            };
            (setup, bare)
        };
        let mut offer = Offer {
            always: self.always_mcps(&IoModes::Structured),
            ..Offer::default()
        };
        let wish = start.wish();
        let named = wish.definition.is_some() || wish.harness.is_some();
        offer.first = match run(&wish) {
            Ok(run) => Setup {
                definition: wish.definition.clone(),
                mcps: canonical_mcps(wish.mcps.clone()),
                ..own(run).0
            },
            // Without the servers it works, so the reason is one of them.
            Err(why) if named || run(&Setup::default()).is_ok() => return Err(why),
            // The defaults of the user do not work for a space, so the user selects all of it.
            Err(_) => Setup {
                model: wish.model.clone(),
                mcps: canonical_mcps(wish.mcps.clone()),
                ..Setup::default()
            },
        };
        let bare = Setup::default();
        let default = run(&Setup {
            harness: offer.first.harness.clone(),
            ..bare.clone()
        });
        let default = default.map(|it| it.mark).unwrap_or_default();
        offer.marks.insert(String::new(), default);
        let ids = definitions.own.iter().chain(&definitions.global);
        let ids: std::collections::BTreeSet<&String> = ids.map(|it| &it.id).collect();
        for id in ids {
            let found = run(&Setup {
                definition: Some(id.clone()),
                ..bare.clone()
            });
            let of_project = definitions.own.iter().any(|it| it.id == *id);
            offer.definitions.push(match found {
                Ok(run) => {
                    offer.marks.insert(id.clone(), run.mark.clone());
                    let allows = self.allows(project, definitions, id, &run.agent_type);
                    let (own, bare) = own(run);
                    SetupDefinition {
                        id: id.clone(),
                        of_project,
                        own,
                        bare,
                        allows: allows.into_iter().map(Quoted).collect(),
                        refused: None,
                    }
                }
                Err(why) => SetupDefinition {
                    id: id.clone(),
                    of_project,
                    refused: Some(why),
                    ..SetupDefinition::default()
                },
            });
        }
        for it in types.iter().filter(|it| it.chat) {
            let found = run(&Setup {
                harness: Some(it.id.clone()),
                ..bare.clone()
            });
            let mut harness = SetupHarness {
                id: it.id.clone(),
                label: it.label.clone(),
                ..SetupHarness::default()
            };
            match found {
                Ok(run) => {
                    (harness.own, harness.bare) = own(run);
                    harness.accounts = of(&it.id);
                    harness.modes = asking_modes(&it.id);
                }
                Err(why) => harness.refused = Some(why),
            }
            offer.harnesses.push(harness);
        }
        offer.harnesses.sort_by_key(|it| it.refused.is_some());
        Ok(offer)
    }

    /// What the definition `id` allows a run on `harness` with no question, beyond its mode.
    fn allows(
        &self,
        project: ProjectId,
        definitions: &SpaceDefinitions,
        id: &str,
        harness: &str,
    ) -> Vec<String> {
        let global_store = self.definition_store();
        let project_store = self.project_definition_store(project);
        let global = crate::trust::SnapshotProfiles::new(definitions.global.clone(), &global_store);
        let own = crate::trust::SnapshotProfiles::new(definitions.own.clone(), &project_store);
        let store = ScopedProfileStore::new(&global, Some(&own));
        let Some(record) = flattened(&store, id) else {
            return Vec::new();
        };
        let mut all = Vec::new();
        // They count only in a sandbox. Without one the agent can write where the user can.
        if self.isolate {
            let folders = record.extra_rw.iter();
            all.extend(folders.map(|it| format!("write in the folder {it}")));
            let policies = record.policies.iter();
            all.extend(policies.map(|it| format!("all of the sandbox policy {it}")));
        }
        let hooks = record.defaults.hooks.iter().flatten();
        all.extend(hooks.map(|it| format!("run the hook {it}")));
        if record.may_create_workspace == Some(true) {
            all.push("create workspaces".into());
        }
        let chain = agent_manager::profile::resolve_chain(&store, id).unwrap_or_default();
        if chain
            .iter()
            .any(|it| store.base_source(&it.id, harness).is_some())
        {
            all.push("the allow rules in its own harness settings".into());
        }
        all
    }

    /// The servers every hosted agent gets whatever its definition says (`ALWAYS_MCPS`), without the
    /// ones that a setting takes away.
    fn always_mcps(&self, io: &IoModes) -> Vec<String> {
        let all = crate::mcp::catalogue::ALWAYS_MCPS.iter();
        all.map(|name| name.to_string())
            .filter(|name| self.gives(name, io))
            .collect()
    }

    /// Does a setting, or the kind of the run, take this server of Kubiq away? Off is off, whoever
    /// named it. A canvas is a card in a transcript, which a pane does not have.
    fn gives(&self, name: &str, io: &IoModes) -> bool {
        match name {
            crate::mcp::catalogue::KUBIQ_FIGURE => self.figures,
            crate::mcp::catalogue::KUBIQ_CANVAS => self.canvas && *io == IoModes::Structured,
            // Only the agent that Kubiq starts for a canvas has these tools.
            crate::mcp::catalogue::KUBIQ_CANVAS_PAGE => false,
            _ => true,
        }
    }

    /// How an agent runs with the answer of the user. The dialog had only what is right, but the answer
    /// is a message or a file, and the user can have changed something after it. So this checks all
    /// of it again. The error goes to the script and names nothing of the answer.
    pub(crate) fn answer_for_space(
        &self,
        project: ProjectId,
        definitions: &SpaceDefinitions,
        start: &kubiq_spaces::agent_runs::Start,
        setup: &Setup,
    ) -> Result<SpaceRun, String> {
        if setup.harness.is_none() {
            return Err("no harness is selected.".into());
        }
        let run = self.run_for_space(project, definitions, setup, None);
        // The reason can name what only the user knows. A wrong wish of the script failed before.
        let mut run = run
            .ok()
            .filter(|run| {
                let mut types = self.types().into_iter();
                types.any(|it| it.id == run.agent_type && it.available)
            })
            .ok_or("the selected agent cannot start.")?;
        let asked = canonical_mcps(start.mcps.clone());
        if !(canonical_mcps(setup.mcps.clone()).iter()).all(|it| asked.contains(it)) {
            return Err("the selected MCP servers are not the requested ones.".into());
        }
        let account = match (&setup.account, &run.account) {
            (Some(account), _) => {
                let known = self.accounts().unwrap_or_default().into_iter();
                let mut known = known.filter(|it| it.id == *account);
                known.any(|it| it.logged_in.contains(&run.agent_type))
            }
            // The start would take the one of the definition, and the user did not see that.
            (None, own) => own.is_none(),
        };
        if !account {
            return Err("the selected account is not signed in.".into());
        }
        let modes = asking_modes(&run.agent_type);
        if !modes.iter().any(|it| Some(&it.id) == setup.mode.as_ref()) {
            return Err("the selected permission mode is not possible.".into());
        }
        run.account.clone_from(&setup.account);
        run.mode.clone_from(&setup.mode);
        run.thinking = setup.thinking.clone().or(run.thinking);
        Ok(run)
    }

    /// How an agent runs that a space starts in `project`: with the definition and the defaults of
    /// the user, and in a permission mode that asks. The error is a sentence for the script, so it
    /// holds no path. `want` names no account and no mode that counts here. `fallback` is the agent
    /// type of a start that names none.
    ///
    /// The mode is always a named one. Without a name, a confined run gets the unattended mode of
    /// its harness ([`Self::compose_run`]), and the configuration of the harness could name one too.
    pub(crate) fn run_for_space(
        &self,
        project: ProjectId,
        definitions: &SpaceDefinitions,
        want: &Setup,
        fallback: Option<String>,
    ) -> Result<SpaceRun, String> {
        use kubiq_spaces::manifest::NO_MCPS;
        let global_store = self.definition_store();
        let project_store = self.project_definition_store(project);
        let global = crate::trust::SnapshotProfiles::new(definitions.global.clone(), &global_store);
        let own = crate::trust::SnapshotProfiles::new(definitions.own.clone(), &project_store);
        let store = ScopedProfileStore::new(&global, Some(&own));

        // `compose_run` selects `default` by itself for a run that names no definition.
        let id = want.definition.as_deref().unwrap_or("default");
        let record = flattened(&store, id);
        if let Some(named) = &want.definition
            && record.as_ref().is_none_or(|it| it.disabled == Some(true))
        {
            return Err(format!(
                "there is no agent definition `{named}`, or it is off."
            ));
        }
        // `compose_run` checks it again, on what it then uses.
        let chain = agent_manager::profile::resolve_chain(&store, id).unwrap_or_default();
        let untrusted = chain
            .iter()
            .filter_map(|link| own.profile(&link.id).ok().flatten())
            .any(|it| !crate::trust::definition_trusted(&self.root, project, &it));
        if untrusted {
            return Err(format!(
                "the user has not trusted the agent definition `{id}` of this project."
            ));
        }

        let of_record = record.as_ref().and_then(|it| it.harness.clone());
        let wanted = match &want.definition {
            Some(_) => of_record.clone().or_else(|| want.harness.clone()),
            None => want.harness.clone().or_else(|| of_record.clone()),
        };
        let wanted = wanted.or(fallback).ok_or("name a `harness`.")?;
        let harness =
            harness::resolve(&wanted).ok_or_else(|| format!("there is no harness `{wanted}`."))?;
        if let Some(asked) = &want.harness
            && !self.same_harness(asked, &wanted)
        {
            return Err(format!("the definition `{id}` is for another harness."));
        }
        let agent_type = harness.id();
        let io = harness.io_support();
        if !io.structured || !io.multi_turn {
            return Err(format!(
                "{} cannot hold a conversation.",
                harness.display_name()
            ));
        }
        // What the record says belongs to its own harness.
        let record = record.filter(|_| {
            of_record
                .as_deref()
                .is_none_or(|it| self.same_harness(it, &agent_type))
        });

        let mode = record
            .as_ref()
            .and_then(|it| it.mode.clone())
            .filter(|mode| harness.accepts_mode(mode))
            .or_else(|| harness.asking_mode().map(str::to_string));
        match &mode {
            Some(mode) if harness.skips_permissions(mode) => {
                return Err(format!(
                    "the definition `{id}` runs in the permission mode `{mode}`, which has no confirmations. Not allowed for an agent of a space."
                ));
            }
            // Its own rules can allow each tool, and no word of a definition changes that.
            _ if harness.asking_mode().is_none() => {
                return Err(format!(
                    "{} has no permission mode with a confirmation.",
                    harness.display_name()
                ));
            }
            _ => {}
        }

        let catalog = Catalog::new(&self.root).registry_for(Some(project));
        for name in canonical_mcps(want.mcps.clone()) {
            if NO_MCPS.contains(&name.as_str()) {
                return Err(format!(
                    "not allowed for an agent of a space: the server `{name}`."
                ));
            }
            let known = crate::mcp::knows(&name)
                || matches!(
                    agent_manager::registry::Registry::mcp(&catalog, &name),
                    Ok(Some(_))
                );
            if !known {
                return Err(format!("there is no MCP server `{name}`."));
            }
        }
        // `compose_run` gives a run the own servers of Kubiq only out of a definition with a name.
        let brings = record.as_ref().filter(|_| want.definition.is_some());
        let brings = brings.and_then(|it| it.defaults.mcps.clone());
        let brings = canonical_mcps(brings.unwrap_or_default());
        if let Some(name) = brings.iter().find(|it| NO_MCPS.contains(&it.as_str())) {
            return Err(format!(
                "the definition `{id}` has the server `{name}`, which is not allowed for an agent of a space."
            ));
        }

        let defaults = record.as_ref().map(|it| it.defaults.clone());
        let defaults = defaults.unwrap_or_default();
        Ok(SpaceRun {
            agent_type,
            account: record.and_then(|it| it.account),
            model: want.model.clone().or(defaults.model),
            thinking: defaults.thinking,
            mode,
            brings,
            mark: chain.iter().map(crate::trust::definition_print).collect(),
        })
    }

    /// Whether an illustrator can run on `agent_type`: it answers over a bridge, and it can run
    /// with no tool of its own. The error says what to do about it.
    pub(crate) fn can_illustrate(&self, agent_type: &str) -> Result<()> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        if !harness.io_support().structured || !harness.mcp_only() {
            bail!(
                "{} cannot draw in the background, because it cannot run without its own tools. \
                 Add an agent definition named \"{}\" on a harness that can.",
                harness.display_name(),
                crate::figures::illustrator::ILLUSTRATOR
            );
        }
        Ok(())
    }

    /// Whether two agent types are the same harness, whatever each is called by.
    pub(crate) fn same_harness(&self, one: &str, other: &str) -> bool {
        match (harness::resolve(one), harness::resolve(other)) {
            (Some(one), Some(other)) => one.id() == other.id(),
            _ => false,
        }
    }

    /// The named definition's `defaults` with its `extends` chain folded in, through the run's scope.
    #[cfg(test)]
    fn definition_defaults(&self, id: &str, project: Option<ProjectId>) -> Option<ProfileDefaults> {
        let global = self.definition_store();
        let scoped = project.map(|project| self.project_definition_store(project));
        let store =
            ScopedProfileStore::new(&global, scoped.as_ref().map(|it| it as &dyn ProfileStore));
        flattened(&store, id).map(|record| record.defaults)
    }

    /// Write a definition, creating it when its id names none. Overwrites in place: a saved
    /// setup is edited, not versioned.
    ///
    /// An empty pick is written as `None` rather than as an empty list, because
    /// [`ProfileDefaults`] draws a real distinction between them: `None` is "this definition did not
    /// mention MCP servers", which lets a parent definition's — or the library's own — answer stand,
    /// and `Some([])` is "this definition says none", which overrides one. A checklist with nothing
    /// ticked is the first of those. Nothing in Kubiq's own interface can express the second, and
    /// inventing it here would mean every definition saved through this window silently overriding a
    /// default it was never shown.
    /// Which root it lands in is [`AgentDefinition::project`]: the global one when absent, that
    /// project's own when present. The two are separate namespaces, so saving `review` into a
    /// project never overwrites the global `review` — it shadows it, inside that project.
    ///
    /// Two rules are enforced here rather than in a screen, so they hold however the definition
    /// was edited:
    ///
    /// - **A role tag re-asserts its MCP servers.** `coordinator` and `worker` each imply a set
    ///   ([`role_mcps`]), and the set is merged back in on every save — a user who unticks one of
    ///   them by hand gets it back with the tag still on, because the tag is
    ///   what the role means and a half-equipped coordinator is a broken one.
    /// - **A new definition needs a harness.** With no harness available on this machine there is
    ///   nothing a definition could name, so creating one is refused rather than left to a hidden
    ///   button. Editing an existing one is not refused: a machine that lost its harness must
    ///   still be able to repair what it already wrote.
    pub fn save_definition(&self, definition: AgentDefinition) -> Result<()> {
        self.save_definition_replacing(definition, None, None)
    }

    /// [`Self::save_definition`], and when `replaces` names a different id, a **rename**: the
    /// definition's directory is moved to the new id first (so anything beside the record, such as
    /// a captured login, follows) and the record is rewritten there. Refused, and nothing
    /// touched, when `replaces` is not a definition in that scope or the new id is taken.
    ///
    /// `project_root` is the folder of the project a project definition belongs to: a grant
    /// inside it is written relative to it, so the definition still grants the right folder in a
    /// teammate's clone (`D173`). Ignored for a global definition.
    pub fn save_definition_replacing(
        &self,
        mut definition: AgentDefinition,
        replaces: Option<&str>,
        project_root: Option<&Path>,
    ) -> Result<()> {
        let project_root = project_root.filter(|_| definition.project.is_some());
        let store = match definition.project {
            Some(project) => self.project_definition_store(project),
            None => self.definition_store(),
        };
        let renamed = replaces
            .filter(|old| *old != definition.id)
            .map(str::to_string);
        let new_id = definition.id.clone();
        if let Some(old) = &renamed {
            store
                .rename(old, &definition.id)
                .with_context(|| format!("renaming agent definition '{old}'"))?;
        }
        // The record on disk, read back under its final name: what the interface does not carry
        // (`extends`, isolation, hooks, instructions) is kept from it rather than reset.
        let prior = store.profile(&definition.id).unwrap_or(None);
        let written = (|| -> Result<()> {
            may_write_definition(prior.is_some(), self.has_available_harness())?;
            apply_role_mcps(&mut definition);
            let kept = prior.unwrap_or_default();
            let record = DefinitionRecord {
                id: definition.id,
                description: definition.description,
                harness: Some(definition.agent_type),
                account: definition.account,
                defaults: ProfileDefaults {
                    model: definition.model,
                    thinking: definition.thinking,
                    prompt: definition.prompt,
                    mcps: (!definition.mcps.is_empty()).then_some(definition.mcps),
                    skills: (!definition.skills.is_empty()).then_some(definition.skills),
                    ..kept.defaults
                },
                mode: definition.mode,
                max_subagents: definition.max_subagents,
                mission_assistant: definition.mission_assistant,
                tags: definition.tags,
                disabled: definition.disabled.then_some(true),
                may_create_workspace: definition.may_create_workspace.then_some(true),
                reach: Some(capped_reach(
                    Some(definition.reach.as_str()),
                    definition.project.is_some(),
                ))
                .filter(|reach| !reach.is_default())
                .map(|reach| reach.as_str().to_string()),
                delegates: Some(definition.delegates.clone()).filter(|ids| !ids.is_empty()),
                token_budget: definition.token_budget,
                override_system_prompt: definition.override_system_prompt.then_some(true),
                extra_rw: definition
                    .grants
                    .into_iter()
                    .filter(|grant| grant.write)
                    .map(|grant| match project_root {
                        Some(root) => crate::store::project_dir::relative_in(root, &grant.path),
                        None => grant.path,
                    })
                    .collect(),
                policies: definition.policies,
                extends: kept.extends,
                fast_model: kept.fast_model,
                isolate: kept.isolate,
                ..Default::default()
            };
            store
                .save(&record)
                .with_context(|| format!("saving agent definition '{}'", record.id))?;
            Ok(())
        })();
        if let Err(error) = written {
            // A folder moved under a record that still says the old id fails every retry.
            if let Some(old) = &renamed {
                let _ = store.rename(&new_id, old);
            }
            return Err(error);
        }
        if let Some(old) = renamed {
            // A definition that `extends` the old id would otherwise name nothing.
            Self::retarget_extends(&store, &old, &new_id);
        }
        Ok(())
    }

    /// Point every definition in `scope`'s store that `extends` `old` at `new`. Best effort: a
    /// record that cannot be rewritten keeps its old parent, which is what it had before.
    pub fn retarget_extends_in(&self, scope: Option<ProjectId>, old: &str, new: &str) {
        let store = match scope {
            Some(project) => self.project_definition_store(project),
            None => self.definition_store(),
        };
        Self::retarget_extends(&store, old, new);
    }

    /// A **global** definition `old` became `new`: repoint the `extends` of `project`'s own
    /// definitions, and answer whether the project's other references (mission picks) should
    /// follow. They should not when the project holds its own `old` (that one shadows the global,
    /// so the pick never meant it) or its own `new` (the pick would silently mean the project's
    /// definition instead, and a definition extending `new` could extend itself).
    pub fn retarget_global_rename(&self, project: ProjectId, old: &str, new: &str) -> bool {
        let own = self.project_definitions(project, None).unwrap_or_default();
        if own.iter().any(|it| it.id == old) {
            return false;
        }
        if own.iter().any(|it| it.id == new) {
            tracing::warn!(
                "project {project} has its own '{new}': its references to the global '{old}' were left"
            );
            return false;
        }
        self.retarget_extends_in(Some(project), old, new);
        true
    }

    fn retarget_extends(store: &DefinitionStore, old: &str, new: &str) {
        for mut record in store.profiles().unwrap_or_default() {
            if record.extends.as_deref() == Some(old) {
                record.extends = Some(new.to_string());
                if let Err(error) = store.save_keeping_standing(&record) {
                    tracing::warn!("'{}' still extends '{old}': {error:#}", record.id);
                }
            }
        }
    }

    /// Copy a definition under a new name, into `project`'s scope (the global root when `None`).
    ///
    /// The source is resolved the way a run inside that scope resolves it — the project's own
    /// first, then the global one — so cloning a global into a project lands a project
    /// definition, not a second global. It used to read the source from the target root only,
    /// which refused every global-to-project clone.
    ///
    /// The copy is of the *record*, not of what the interface was shown, so a field no screen
    /// draws is carried across too. Refused when the source is not there or the name is taken:
    /// a clone that overwrites is a delete nobody asked for.
    pub fn clone_definition(
        &self,
        id: &str,
        new_id: &str,
        project: Option<ProjectId>,
    ) -> Result<()> {
        let global = self.definition_store();
        let scoped = project.map(|project| self.project_definition_store(project));
        let source =
            ScopedProfileStore::new(&global, scoped.as_ref().map(|it| it as &dyn ProfileStore));
        let store = scoped.as_ref().unwrap_or(&global);
        let Some(mut record) = source
            .profile(id)
            .with_context(|| format!("reading agent definition '{id}'"))?
        else {
            bail!("there is no agent definition called '{id}'");
        };
        if store.profile(new_id).unwrap_or(None).is_some() {
            bail!("an agent definition called '{new_id}' already exists");
        }
        // A copy is trusted only as far as its source is (`D230`): cloning an edited project
        // record must not launder it. A global source is outside every project and trusted; the
        // project's own is checked on the very record being copied.
        let from_project = scoped
            .as_ref()
            .is_some_and(|it| it.profile(id).ok().flatten().is_some());
        let trusted = match (&scoped, project) {
            (Some(_), Some(project)) if from_project => {
                crate::trust::definition_trusted(&self.root, project, &record)
            }
            _ => true,
        };
        record.id = new_id.to_string();
        store
            .save_with_standing(&record, trusted)
            .with_context(|| format!("saving agent definition '{new_id}'"))?;
        Ok(())
    }

    /// Delete one definition from `project`'s root (the global root when `None`), through the
    /// library's own `FsProfileStore::delete` (rule 1: the store owns the on-disk shape).
    /// Refused when that root holds no definition of that id.
    pub fn delete_definition(&self, id: &str, project: Option<ProjectId>) -> Result<()> {
        let store = match project {
            Some(project) => self.project_definition_store(project),
            None => self.definition_store(),
        };
        store
            .delete(id)
            .with_context(|| format!("deleting agent definition '{id}'"))
    }

    /// Whether this machine has a harness a definition could name at all — its binary found, or
    /// its command overridden in settings.
    pub fn has_available_harness(&self) -> bool {
        self.types().iter().any(|it| it.available)
    }

    /// Write the three definitions a fresh install starts with, if and only if the global root
    /// holds none and there is a harness to pin them to.
    ///
    /// The three are the roles Kubiq's own MCP servers are split along — a mission's planner, a
    /// task's worker, and a helper that reads Kubiq's documentation — so a new install has a
    /// working agent for each without anyone assembling a server list by hand. Only ever a
    /// seeding: once one definition exists, the user's list is theirs, and deleting all three
    /// back to nothing is not an invitation to write them again on the next start.
    ///
    /// They are pinned to `default` — the user's default agent ([`HostSettings::default_agent`]) —
    /// when it names a harness this machine can start, and otherwise to the first one it can.
    ///
    /// [`HostSettings::default_agent`]: kubiq_proto::settings::HostSettings::default_agent
    pub fn ensure_default_definitions(&self, default: Option<&DefaultAgent>) -> Result<bool> {
        let store = self.definition_store();
        if !store.profiles().unwrap_or_default().is_empty() {
            return Ok(false);
        }
        let Some((harness, model)) = self.shipped_harness(default) else {
            return Ok(false);
        };
        for (id, description, tags, mcps) in [
            (
                "Coordinator",
                "Plans a mission: writes the plan with the user, then drafts the mission's \
                 tasks for the runner to work. Carries kubiq-mission (the mission's brief, \
                 documents and tasks), kubiq-doc (the plan document, by task id), manage-kubiq-tasks \
                 (create and update tasks) and kubiq-kb (the shared knowledge base).",
                vec![TAG_COORDINATOR, TAG_PLANNER],
                Vec::new(),
            ),
            (
                "Kubiq helper",
                "Answers questions about Kubiq itself — its features, screens and settings — by \
                 reading Kubiq's own documentation. Carries kubiq-help.",
                Vec::new(),
                vec![catalogue::KUBIQ_HELP.to_string()],
            ),
            (
                "Worker",
                "Works one task at a time: reads the task it was given, moves it along the \
                 board and comments on it, and looks up project facts as needed. Carries \
                 use-task (read and update the assigned task), project-info (facts about the \
                 project) and kubiq-kb (the shared knowledge base).",
                vec![TAG_WORKER],
                Vec::new(),
            ),
        ] {
            self.save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                id: id.to_string(),
                description: Some(description.to_string()),
                agent_type: harness.clone(),
                account: None,
                model: model.clone(),
                mode: None,
                thinking: None,
                max_subagents: None,
                prompt: None,
                mcps,
                skills: Vec::new(),
                mission_assistant: None,
                tags: tags.into_iter().map(str::to_string).collect(),
                disabled: false,
                project: None,
                grants: Vec::new(),
                policies: Vec::new(),
                local: None,
            })
            .with_context(|| format!("writing the default agent definition '{id}'"))?;
        }
        Ok(true)
    }

    /// The harness and the model of a definition that Kubiq ships: `default` when this machine can
    /// start it, else the first harness that it can.
    fn shipped_harness(&self, default: Option<&DefaultAgent>) -> Option<(String, Option<String>)> {
        let types = self.types();
        match default.filter(|it| types.iter().any(|t| t.available && t.id == it.agent_type)) {
            Some(it) => Some((it.agent_type.clone(), it.model.clone())),
            None => types
                .into_iter()
                .find(|it| it.available)
                .map(|it| (it.id, None)),
        }
    }

    /// The definition of the Kubiq agent (`D329`), written when there is none. It is an ordinary
    /// global definition: what the user changed in it stays. The answer says if it is new.
    ///
    /// It is written at the first use and not at the first start of Kubiq, so an install that never
    /// starts it has no agent that reaches every project. It may start the definitions that
    /// are tagged as workers.
    pub fn ensure_kubiq_definition(
        &self,
        default: Option<&DefaultAgent>,
    ) -> Result<(AgentDefinition, bool)> {
        let written = self
            .definitions()?
            .into_iter()
            .find(|it| it.id == KUBIQ_DEFINITION);
        match written {
            Some(it) => Ok((it, false)),
            None => Ok((self.reset_kubiq_definition(default)?, true)),
        }
    }

    /// Write the built-in definition of the Kubiq agent, over the one that is there (`D345`).
    pub fn reset_kubiq_definition(
        &self,
        default: Option<&DefaultAgent>,
    ) -> Result<AgentDefinition> {
        let definitions = self.definitions()?;
        let (agent_type, model) = self
            .shipped_harness(default)
            .ok_or_else(|| anyhow!("no harness is installed on this machine"))?;
        let workers = definitions
            .iter()
            .filter(|it| !it.disabled && it.tags.iter().any(|tag| tag == TAG_WORKER));
        let definition = AgentDefinition {
            id: KUBIQ_DEFINITION.to_string(),
            description: Some(
                "Coordinates the agents and the tasks of every open project. Its chat is a side \
                 panel that the rail opens in each mode."
                    .to_string(),
            ),
            agent_type,
            account: None,
            model,
            mode: None,
            thinking: None,
            max_subagents: None,
            prompt: Some(KUBIQ_PROMPT.to_string()),
            mcps: [
                catalogue::KUBIQ_AGENTS,
                catalogue::KUBIQ_PROJECTS,
                catalogue::MANAGE_KUBIQ_TASKS,
                catalogue::KUBIQ_KB,
                catalogue::KUBIQ_DOC,
                catalogue::PROJECT_INFO,
                catalogue::KUBIQ_TESTS,
                catalogue::KUBIQ_HELP,
            ]
            .map(str::to_string)
            .to_vec(),
            skills: Vec::new(),
            mission_assistant: None,
            tags: Vec::new(),
            disabled: false,
            project: None,
            grants: Vec::new(),
            policies: Vec::new(),
            local: None,
            may_create_workspace: false,
            reach: AgentReach::Kubiq,
            delegates: workers.map(|it| it.id.clone()).collect(),
            token_budget: None,
            override_system_prompt: false,
        };
        self.save_definition(definition.clone())
            .context("writing the definition of the Kubiq agent")?;
        Ok(definition)
    }

    /// Point the definitions [`Self::ensure_default_definitions`] seeds at `default` — the
    /// onboarding's **Default agent** step. Seeds them first when the global root holds none;
    /// otherwise rewrites whichever of [`DEFAULT_DEFINITIONS`] still exist globally, and nothing
    /// else. A harness change drops the mode and thinking level, which are that harness's own
    /// words. Refused when `default` names no harness this machine can start.
    pub fn set_default_agent(&self, default: &DefaultAgent) -> Result<()> {
        if !self
            .types()
            .iter()
            .any(|it| it.available && it.id == default.agent_type)
        {
            bail!("harness '{}' is not installed", default.agent_type);
        }
        if self.ensure_default_definitions(Some(default))? {
            return Ok(());
        }
        for mut definition in self
            .definitions()?
            .into_iter()
            .filter(|it| it.id == KUBIQ_DEFINITION || DEFAULT_DEFINITIONS.contains(&it.id.as_str()))
        {
            if definition.agent_type != default.agent_type {
                definition.agent_type = default.agent_type.clone();
                definition.mode = None;
                definition.thinking = None;
            }
            definition.model = default.model.clone();
            let id = definition.id.clone();
            self.save_definition(definition)
                .with_context(|| format!("re-pointing the default agent definition '{id}'"))?;
        }
        Ok(())
    }

    /// Rename one named entry: its home moves with the login in it, and every **global** definition
    /// that runs on it follows ([`Self::retarget_account`] is the same for a project's own). The
    /// other harnesses of the same account keep their name.
    pub fn rename_harness(&self, agent_type: &str, from: &str, to: &str) -> Result<()> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        let homes = self.home_store();
        if from == to {
            return Ok(());
        }
        if homes.home(to, &harness.id()).is_none() {
            bail!("'{to}' is not a name a config home can be keyed by");
        }
        if homes.listed(harness.as_ref(), to) {
            bail!(
                "{} already has an entry named '{to}'",
                harness.display_name()
            );
        }
        let store = self.account_store();
        let record = store
            .account(from)?
            .ok_or_else(|| anyhow!("no account named '{from}'"))?;
        // A home that is not an entry can still be in use: an account runs on a key it names, with
        // no sign-in. With no account of that name, it is what an unfinished sign-in left.
        let new = store.account(to)?.is_none();
        if new {
            homes.forget(to, &harness.id())?;
        } else if homes.home(to, &harness.id()).is_some_and(|it| it.exists()) {
            bail!("{} already has a home named '{to}'", harness.display_name());
        }
        if new {
            store.save(&Account {
                id: to.to_string(),
                ..record
            })?;
        }
        if let Err(error) = homes.rename(&harness.id(), from, to) {
            if new {
                let _ = store.delete_account(to);
            }
            return Err(error)
                .with_context(|| format!("moving the {agent_type} home of '{from}' to '{to}'"));
        }
        self.retarget_account(None, agent_type, from, to);
        self.prune_account(from);
        Ok(())
    }

    /// Point the definitions in `scope`'s store that run `agent_type` as `old` at `new`. Best
    /// effort: a definition left on the old name would run on the user's own login instead.
    ///
    /// What a definition runs is read with its `extends` chain folded in. One that takes its
    /// account from a parent follows the parent, and is written only when that gives it the wrong
    /// name: a parent of one harness says nothing about a child of another.
    pub fn retarget_account(
        &self,
        scope: Option<ProjectId>,
        agent_type: &str,
        old: &str,
        new: &str,
    ) {
        let store = match scope {
            Some(project) => self.project_definition_store(project),
            None => self.definition_store(),
        };
        let global = self.definition_store();
        let chain = ScopedProfileStore::new(&global, scope.map(|_| &store as &dyn ProfileStore));
        let mut wanted: Vec<(DefinitionRecord, Option<String>)> = store
            .profiles()
            .unwrap_or_default()
            .into_iter()
            .map(|record| {
                let flat = flattened(&chain, &record.id).unwrap_or_else(|| record.clone());
                let moves = flat.harness.as_deref() == Some(agent_type)
                    && flat.account.as_deref() == Some(old);
                let account = match moves {
                    true => Some(new.to_string()),
                    false => flat.account,
                };
                (record, account)
            })
            .collect();
        // The ones that name an account go first, so that the others are read after them.
        wanted.sort_by_key(|(record, _)| record.account.is_none());
        for (mut record, account) in wanted {
            let runs_as = flattened(&chain, &record.id).and_then(|flat| flat.account);
            if account.is_some() && runs_as != account {
                record.account = account;
                if let Err(error) = store.save_keeping_standing(&record) {
                    tracing::warn!("'{}' still runs as '{old}': {error:#}", record.id);
                }
            }
        }
    }

    /// Delete one named entry, and with it its home and its login (`D194`). The account record goes
    /// with its last entry.
    pub fn delete_harness(&self, agent_type: &str, account: &str) -> Result<()> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        self.home_store()
            .forget(account, &harness.id())
            .with_context(|| format!("removing the {agent_type} home of '{account}'"))?;
        self.prune_account(account);
        Ok(())
    }

    /// Remove an account record with nothing left to run on it: it names no credential, and no
    /// harness has a home under it. A home that is not listed counts, because a run can have made
    /// it with no sign-in and its conversations are there. Best effort: a record left behind is
    /// listed nowhere.
    fn prune_account(&self, account: &str) {
        let store = self.account_store();
        let bare = Account {
            id: account.to_string(),
            ..Default::default()
        };
        if !self.home_store().harnesses(account).is_empty()
            || store.account(account).ok().flatten() != Some(bare)
        {
            return;
        }
        let removed = store
            .delete_account(account)
            .and_then(|()| self.home_store().delete(account));
        if let Err(error) = removed {
            tracing::warn!("the record of '{account}' stays: {error:#}");
        }
    }

    /// Rewrite `launch`'s program to what `agent_type` should actually run.
    ///
    /// A harness's own `Launch` names its program bare (`"claude"`), because
    /// `crates/agent-manager` reads no process environment — `isolate.rs` says so of itself.
    /// Kubiq is the embedder that may, so it is done here, once, before a bare name reaches
    /// either a pty spawn or isol8's `confine_executable`: both resolve a bare name against
    /// only the thin `PATH` a desktop launch inherits, which is exactly the gap `locate`
    /// closes by also asking the login shell. Left bare when `locate` finds nothing, so a
    /// genuinely missing binary still fails with the library's own "not found" error rather
    /// than a swallowed one here.
    ///
    /// A configured override replaces the program outright: `agent_type`'s command line is
    /// split into words, the first resolved exactly as a bare harness name is, the rest
    /// prepended to `launch.args` — so `mise exec -- opencode` runs the harness's own
    /// arguments through `mise` rather than losing them.
    fn resolve_program(&self, agent_type: &str, launch: &mut Launch) {
        if let Some(command) = self.commands.get(agent_type) {
            let mut words = split_command(command);
            if !words.is_empty() {
                launch.program = resolve_bare(&words.remove(0));
                words.append(&mut launch.args);
                launch.args = words;
                return;
            }
        }
        if let Some(path) = crate::shells::locate(&launch.program) {
            launch.program = path.to_string_lossy().into_owned();
        }
    }

    /// This machine's own variables, added to a launch the harness has already described.
    /// Never over a name the harness itself set: a confined launch's `env` is the whole
    /// environment, and `CLAUDE_CONFIG_DIR` and its siblings are what pin a run — or a
    /// sign-in — to the directory it was composed for.
    fn add_machine_env(&self, launch: &mut Launch) {
        for (key, value) in &self.environment.env {
            if !launch.env.iter().any(|(name, _)| name == key) {
                launch.env.push((key.clone(), value.clone()));
            }
        }
    }

    /// The grants this machine adds to any policy, a run's and a login's alike.
    ///
    /// A login used to get none of these, and on a machine whose node, python or homebrew
    /// tree sits where no shipped layer expects it that is a harness which cannot start: the
    /// pane opened, printed nothing, and the sign-in never began.
    ///
    /// Toolchain roots come before the user's own grants, so an explicit one is the last word
    /// on a path the environment also named. The lookup is this machine's file first and the
    /// process second: Kubiq started from the Finder has none of these set, and a toolchain
    /// root nobody named is a root nothing grants.
    ///
    /// Every directory on `PATH` is granted read-only. A tool installed where no layer expects
    /// it is otherwise unreachable — `operation not permitted: cargo`, with the binary sitting
    /// in the run's own `PATH`. Reading a tool is not writing its cache: what a build writes to
    /// is granted by the toolchain roots, not by this.
    /// The policy repository under this host's isolation state.
    pub fn policy_store(&self) -> agent_manager::policy::PolicyStore {
        agent_manager::policy::PolicyStore::new(self.root.join("isol8"))
    }

    fn isolate_options(&self) -> IsolateOptions {
        let mut options = IsolateOptions::new(self.root.join("isol8"));
        options.grant_toolchains(|name| self.environment.lookup(name));
        options.extra_ro.extend(self.environment.path_dirs());
        // A confined ACP run reaches a remote MCP server through `kubiq mcp-relay`, which is this
        // executable (`D248`). A read-only grant lets the run execute it. Landlock grants the
        // folder that holds it.
        if let Ok(exe) = std::env::current_exe() {
            options.extra_ro.push(exe);
        }
        for grant in self.environment.grants.iter().chain(&self.extra_grants) {
            let path = expand_home(&grant.path);
            if grant.write {
                if self.rw_folder_ready(&path) {
                    options.extra_rw.push(path);
                }
            } else {
                options.extra_ro.push(path);
            }
        }
        options
    }

    /// Whether a read-write folder the user granted can join a confined run's policy, creating
    /// it first when it is missing. A sandbox can only rule on a folder that is there — Landlock
    /// would grant the parent instead, or fail the spawn when that is missing too — and a person
    /// who granted a folder means "this one". One that cannot be created is dropped with a
    /// warning rather than failing the launch. Only the user's own grants come through here:
    /// toolchain and layer paths keep the library's rules. Unconfined, nothing is touched.
    fn rw_folder_ready(&self, path: &Path) -> bool {
        if !self.isolate {
            return true;
        }
        match std::fs::create_dir_all(path) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    "dropping a read-write folder from the agent's policy: it is missing and could \
                     not be created: {error}"
                );
                false
            }
        }
    }

    /// What signing an account's config home in has to run (`D194`): the harness's own login,
    /// straight into the one home every run as that account reads — the library's `login_home`,
    /// after `prepare_home` has made the home ready. Nothing is captured or read back; the
    /// harness keeps the login there and refreshes it, and whether it worked is how the process
    /// exits.
    ///
    /// The account need not exist yet. It is the sign-in that makes one: a clean exit is what
    /// writes the record ([`record_account`](Self::record_account)), so the name typed into the
    /// dialog becomes an identity a definition can pick only once there is a login behind it.
    ///
    /// Confined exactly when a run would be, and under the policy a run from this home gets —
    /// granted the home **read-write**, which is the whole point: the login has to land where a
    /// run of this machine looks for it, and on macOS that is also the Keychain item the harness
    /// keys to the home.
    pub fn begin_home_login(&self, agent_type: &str, account: &str) -> Result<PendingLogin> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        if !harness.shares_home() {
            bail!(
                "{} does not run from a config home of its own, so there is nothing to sign in",
                harness.display_name()
            );
        }
        // The default entry signs in on the user's own config (`D300`). It has no home of Kubiq's
        // to run in, so it runs in a scratch folder.
        let named = !account.is_empty();
        let home = match named {
            true => self.prepared_home(harness.as_ref(), account)?,
            false => {
                let scratch = self.root.join("login-scratch");
                std::fs::create_dir_all(&scratch)
                    .with_context(|| format!("creating {}", scratch.display()))?;
                scratch
            }
        };
        let before = self.check_login(agent_type, account, chrono::Utc::now().timestamp_millis());
        let mut launch = harness
            .login_home(named.then_some(home.as_path()))
            .with_context(|| format!("asking {agent_type} how it signs in"))?;
        self.resolve_program(agent_type, &mut launch);
        self.add_machine_env(&mut launch);

        if self.isolate {
            let mut spec = agent_manager::spec::RunSpec::new(harness.id(), home.clone());
            spec.isolation = Isolation::Sandboxed(String::new());
            // A run from this home, not a per-run dir: its Keychain item is reachable.
            spec.config = match named {
                true => ConfigStrategy::Home {
                    home: home.clone(),
                    scratch: home.clone(),
                },
                false => ConfigStrategy::Native {
                    scratch: home.clone(),
                },
            };
            // Read-write on the home, exactly as an ordinary run from it gets — a login that
            // cannot write the home signs nobody in.
            let mut options = self.isolate_options();
            options.grant_config_home(harness.as_ref(), &spec.config);
            let confined = isolate::plan(&launch, &spec, &home, &options).with_context(|| {
                format!("resolving the policy a {agent_type} sign-in runs under")
            })?;
            if let Some(confined) = confined {
                launch = isolate::confined_launch(&confined)
                    .with_context(|| format!("preparing a confined {agent_type} sign-in"))?;
            }
        }

        Ok(PendingLogin {
            agent_type: agent_type.to_string(),
            account: account.to_string(),
            home,
            before,
            launch,
            exit: Default::default(),
        })
    }

    /// `account`'s config home for `harness`, made ready to sign in to.
    fn prepared_home(&self, harness: &dyn harness::Harness, account: &str) -> Result<PathBuf> {
        let home = self
            .home_store()
            .home(account, &harness.id())
            .ok_or_else(|| anyhow!("'{account}' is not a name a config home can be keyed by"))?;
        let templates = harness::FsTemplateStore::new(self.root.join("harness-templates"));
        provision::prepare_home(harness, &home, &templates)
            .with_context(|| format!("preparing the {} home of '{account}'", harness.id()))?;
        Ok(home)
    }

    /// The home a **device-code** sign-in of `account` into `agent_type` lands in, made ready —
    /// the same checks and the same `prepare_home` as [`Self::begin_home_login`], for a harness
    /// whose library says it has such a sign-in (`Harness::device_login`). The sign-in itself is
    /// the library's `begin_device_login` on this home, which the caller runs off this thread.
    ///
    /// Not confined: like the quota probe, it is the harness's own app-server answering a
    /// handful of account calls, and nothing it runs is the user's work.
    pub fn device_login_home(&self, agent_type: &str, account: &str) -> Result<PathBuf> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        if !harness.shares_home() || !harness.device_login() {
            bail!("{} has no sign-in by code", harness.display_name());
        }
        if account.is_empty() {
            let home =
                harness.default_homes().into_iter().next().ok_or_else(|| {
                    anyhow!("{} has no config of its own", harness.display_name())
                })?;
            // A harness that never ran has no folder yet, and refuses one that is not there.
            std::fs::create_dir_all(&home)
                .with_context(|| format!("creating {}", home.display()))?;
            return Ok(home);
        }
        let home = self.prepared_home(harness.as_ref(), account)?;
        Ok(home)
    }

    /// Compose the run for `pane`: provision the harness's configuration into a
    /// directory named by that pane, and resolve the policy it runs under.
    ///
    /// The directory is Kubiq's rather than the library's own ephemeral choice,
    /// because a pane's run belongs to the pane: it is named by it, it is found
    /// again after a crash, and [`retire`](Self::retire) deletes it when the
    /// pane closes. It is the whole run's configuration, or — for a harness
    /// that runs from a shared home — the scratch beside that home (`run_config`).
    pub fn compose(
        &self,
        pane: PaneId,
        agent_type: &str,
        cwd: &Path,
        args: Vec<String>,
        options: ConverseOptions,
    ) -> Result<Composed> {
        // A pane's run takes the same picks a conversation's does — the new-pane menu and a
        // shell row still hand it `ConverseOptions::default()`, but a pane started with an
        // account, definition, model or MCP list resolves exactly what was named.
        self.compose_run(
            &pane.to_string(),
            agent_type,
            cwd,
            args,
            IoModes::Passthrough,
            options,
        )
    }

    /// Compose a run for `agent` and drive it over structured I/O, answering
    /// the bridge its events come out of.
    ///
    /// The conversation face of the same thing [`compose`](Self::compose)
    /// builds. One difference, forced rather than chosen: the id is the
    /// agent's rather than a pane's, because a conversation has no pane. It is
    /// the day `WorkspaceId` and `PaneId` come apart.
    ///
    /// Confinement applies here exactly as it does to a pane. The policy is
    /// rendered into an argv (`sandbox-exec -p <policy> -- <harness>`) which
    /// the bridge spawns with pipes of its own, so nothing about the sandbox
    /// needs to own the descriptors.
    pub fn converse(
        &self,
        agent: AgentId,
        agent_type: &str,
        cwd: &Path,
        options: ConverseOptions,
    ) -> Result<(Composed, Box<dyn IoBridge>)> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        if !harness.io_support().structured {
            bail!(
                "{} has no structured bridge, so it cannot hold a conversation — run it in a \
                 terminal pane instead",
                harness.display_name()
            );
        }
        let mut composed = self.compose_run(
            &agent.to_string(),
            agent_type,
            cwd,
            Vec::new(),
            IoModes::Structured,
            options,
        )?;
        // What the bridge spawns is what a pane would spawn: the harness under its policy when
        // the run is confined, the harness itself when it is not. Resolving it here rather than
        // at composition is what materializes the run's home.
        composed.provisioned.launch = composed.exec()?;

        let bridge = harness
            .structured_bridge(&composed.provisioned, cwd)
            .with_context(|| format!("starting a {agent_type} conversation"))?;
        Ok((composed, bridge))
    }

    /// A definition id as a single path segment isol8 will accept for a managed home: no
    /// separator, no `..`, nothing empty.
    ///
    /// The library's CLI keeps its own copy of this. Sharing one would mean exporting a name
    /// across a feature gate the `cli` module sits behind, for four lines.
    fn home_id(definition: &str) -> String {
        let cleaned: String = definition
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        if cleaned.is_empty() {
            "default".to_string()
        } else {
            cleaned
        }
    }

    fn compose_run(
        &self,
        key: &str,
        agent_type: &str,
        cwd: &Path,
        args: Vec<String>,
        io: IoModes,
        mut options: ConverseOptions,
    ) -> Result<Composed> {
        let harness = harness::resolve(agent_type)
            .ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
        let extra_instructions = options.instructions.take();
        let system_prompt = options.system_prompt.take();

        // **One read of everything this run is composed from, checked, then used** (`D230`). Every
        // definition in both scopes, the instructions files they name and both catalog layers are
        // read into memory here; the trust check runs on that snapshot, and everything below —
        // the grants, the MCP split, `resolve` itself — reads the snapshot, so a file swapped
        // between the check and the launch is never used.
        //
        // Two definition stores, read as one: this project's own over the global root. Which of the
        // two a name resolves in is the whole of what "project-scoped" means — the record says
        // nothing about a project, its location does. `None` for a run belonging to no project
        // is the global root alone, which is every run's answer before and after this.
        //
        // The library resolves the `extends` chain through the same pair, so a project definition
        // may specialise a global one, and a global definition naming a project's is refused there
        // rather than here (`agent_manager::profile::resolve_chain`).
        let global_store = self.definition_store();
        let project_store = options
            .project
            .map(|project| self.project_definition_store(project));
        let bare = options.bare && options.definition.is_none();
        let used = |mut records: Vec<DefinitionRecord>| {
            records.retain(|it| !(bare && it.id == "default"));
            records
        };
        let global_definitions = crate::trust::SnapshotProfiles::new(
            used(crate::trust::read_definitions(&global_store.records_root)),
            &global_store,
        );
        // A project that lists its harness agents (`D233`) runs them as its own definitions: read
        // into the same snapshot, so the check below fingerprints what `resolve` is then fed.
        let project_definitions = project_store.as_ref().map(|store| {
            let mut records = crate::trust::read_definitions(&store.records_root);
            let local = crate::trust::local_records(options.local_agents.as_deref(), &records);
            records.extend(local);
            crate::trust::SnapshotProfiles::new(used(records), store)
        });
        let definitions = ScopedProfileStore::new(
            &global_definitions,
            project_definitions
                .as_ref()
                .map(|it| it as &dyn ProfileStore),
        );
        let instructions: BTreeMap<PathBuf, Option<String>> = global_definitions
            .records()
            .iter()
            .chain(project_definitions.iter().flat_map(|it| it.records()))
            .filter_map(|record| {
                let path = record.defaults.instructions.clone()?;
                Some((path, crate::trust::read_instructions(record)))
            })
            .collect();
        let instructions_of = |path: &PathBuf| instructions.get(path).cloned().flatten();
        let catalog = Catalog::new(&self.root);
        let mut catalog_problems: Vec<String> = Vec::new();
        let mut read_layer = |scope: Option<ProjectId>| {
            crate::trust::SnapshotRegistry::of(&catalog.layer(scope)).unwrap_or_else(|error| {
                catalog_problems.push(format!("a catalog layer could not be read: {error:#}"));
                crate::trust::SnapshotRegistry::empty()
            })
        };
        let mut global_catalog = read_layer(None);
        let mut project_catalog = options.project.map(|project| read_layer(Some(project)));

        // The definition `resolve` will select: the one named, else the library's implicit
        // `default` when there is one (`resolve::effective_profile` under default settings).
        let profile_name = options.definition.clone().or_else(|| {
            definitions
                .profile("default")
                .ok()
                .flatten()
                .map(|_| "default".to_string())
        });

        // The project layer is only used as far as this machine trusts it (`D230`): a project
        // definition anywhere in the chain this run resolves that does not match its fingerprint
        // refuses the run, and a project catalog MCP that does not match is left out of it.
        let mut untrusted: Vec<UntrustedItem> = Vec::new();
        let mut hidden: Vec<String> = Vec::new();
        if let (Some(project), Some(own)) = (options.project, &project_definitions) {
            let trusted = crate::trust::Trusted::of(&self.root, project);
            let print = |record: &DefinitionRecord| {
                let text = record
                    .defaults
                    .instructions
                    .as_ref()
                    .and_then(instructions_of);
                crate::trust::definition_fingerprint(record, text.as_deref())
            };
            if let Some(name) = &profile_name {
                let refused: Vec<UntrustedItem> =
                    agent_manager::profile::resolve_chain(&definitions, name)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|link| own.profile(&link.id).ok().flatten())
                        .filter_map(|record| {
                            trusted.check(TrustKind::Definition, &record.id, print(&record))
                        })
                        .collect();
                if !refused.is_empty() {
                    return Err(crate::trust::Refused {
                        project,
                        items: refused,
                    }
                    .into());
                }
            }
            if let Some(layer) = &project_catalog {
                for entry in &layer.mcps {
                    let print = crate::trust::mcp_fingerprint(entry);
                    if let Some(item) = trusted.check(TrustKind::Mcp, &entry.id, print) {
                        hidden.push(item.id.clone());
                        untrusted.push(item);
                    }
                }
            }
            // Left out entirely: not replaced by an application entry of the same id either.
            global_catalog
                .mcps
                .retain(|entry| !hidden.contains(&entry.id));
            if let Some(layer) = &mut project_catalog {
                layer.mcps.retain(|entry| !hidden.contains(&entry.id));
            }
        }
        let registry = OverlayRegistry::new(global_catalog, project_catalog);

        // The named definition flattened, from the snapshot — what its grants, servers and skills
        // are read from below.
        let flat = options
            .definition
            .as_deref()
            .and_then(|definition| flattened(&definitions, definition));
        // What the definition adds to this launch's lists: nothing, when those are exact.
        let brings = flat.filter(|_| !options.exact);
        let instructions_text =
            match profile_name
                .as_deref()
                .and_then(|name| flattened(&definitions, name))
                .and_then(|record| record.defaults.instructions)
            {
                Some(path) => Some(instructions_of(&path).ok_or_else(|| {
                    anyhow!("reading profile instructions file {}", path.display())
                })?),
                None => None,
            };

        // The folders this run may write beyond the host-wide grants: the definition's own, read
        // through the run's scope, then this launch's. Only a confined run has a policy to add to.
        let extra_rw = if self.isolate {
            let saved = brings
                .clone()
                .map(|record| extra_rw_of(record, options.project_root.as_deref()))
                .unwrap_or_default();
            union(saved, std::mem::take(&mut options.extra_rw))
        } else {
            Vec::new()
        };

        // The sandbox policies this run is composed under: the ones marked as defaults, the
        // definition's, this launch's. A name the registry no longer resolves is dropped with a
        // warning — a deleted policy must not make every run that once picked it fail.
        let policies = if self.isolate {
            let store = self.policy_store();
            let saved = brings
                .as_ref()
                .map(|record| record.policies.clone())
                .unwrap_or_default();
            let wanted = union(
                union(store.defaults(), saved),
                std::mem::take(&mut options.policies),
            );
            let (kept, dropped) = store.resolving(&wanted);
            if !dropped.is_empty() {
                tracing::warn!(?dropped, "dropping policies that no longer resolve");
            }
            kept
        } else {
            Vec::new()
        };

        // Which of Kubiq's own MCP servers this run gets, and — the reason this is here rather
        // than left to the library — which names still belong to `resolve`.
        //
        // A definition's `defaults.mcps` is read by `resolve` as a list of ids in the **on-disk
        // catalog**, and an id not found there is dropped to `RunSpec::problems`. Kubiq's
        // built-ins are in no catalog: they are this process, on a port it bound at startup. So
        // the definition's list is split here — the names this build answers are lifted out and
        // injected below, and only the rest is handed back down as `flags.mcps`, which outranks
        // the definition in the library's own merge. A `--mcp-as-skill` flag naming an id outside
        // the run's injected set and `--safe` naming a missing preset still hard-fail: both are
        // flag misuse, not a stale saved reference.
        //
        // The picks are split the same way. A name this build answers is injected; any other is
        // an id in the catalog (`crate::catalog`), and is handed down with the definition's own.
        let mut injected: Vec<String> = Vec::new();
        let mut picked_catalog: Vec<String> = Vec::new();
        for name in canonical_mcps(options.mcps.clone()).iter() {
            if crate::mcp::knows(name) {
                if !injected.contains(name) {
                    injected.push(name.clone());
                }
            } else if !picked_catalog.contains(name) {
                picked_catalog.push(name.clone());
            }
        }
        let catalog_mcps = brings
            .as_ref()
            .and_then(|record| record.defaults.mcps.clone())
            .map(canonical_mcps)
            .map(|saved| {
                saved
                    .into_iter()
                    .filter(|name| {
                        if crate::mcp::knows(name) {
                            if !injected.contains(name) {
                                injected.push(name.clone());
                            }
                            false
                        } else {
                            true
                        }
                    })
                    .collect::<Vec<String>>()
            });
        // An exact list is handed down even when it is empty: `None` lets the library read the
        // definition's.
        let catalog_mcps = if picked_catalog.is_empty() && !options.exact {
            catalog_mcps
        } else {
            Some(union(catalog_mcps.unwrap_or_default(), picked_catalog))
        };
        for name in self.always_mcps(&io) {
            if !injected.contains(&name) {
                injected.push(name);
            }
        }
        injected.retain(|name| self.gives(name, &io));
        if let Some(only) = options.only {
            let on = match only {
                crate::mcp::catalogue::KUBIQ_CANVAS_PAGE => self.canvas,
                _ => self.figures,
            };
            if !on || self.mcp_base.is_none() {
                bail!("the tools of this background agent are not available");
            }
            injected = vec![only.to_string()];
        }
        // Skills have no built-ins to split off. A run that picked none leaves the definition's
        // list to `resolve` (which also follows its `extends` chain); one that picked some hands
        // down the definition's own row with them added, since `flags.skills` outranks it.
        let skills = if options.skills.is_empty() && !options.exact {
            None
        } else {
            let saved = brings
                .as_ref()
                .and_then(|record| record.defaults.skills.clone())
                .unwrap_or_default();
            Some(union(saved, options.skills.clone()))
        };

        // What a run is composed *of* — its account, its model, the definition that names
        // them — is the library's question, and `resolve` is the one place that answers it.
        // Kubiq builds no `RunSpec` of its own beyond the three fields below, so an account
        // named in a definition reaches a pane without this module learning what an account is.
        //
        // The library's own settings file is deliberately not read: Kubiq's settings are the
        // settings surface, and a second file answering the same question is a second
        // answer. That leaves `resolve`'s precedence as flags, then the definition.
        let flags = resolve::RunFlags {
            harness: harness.id(),
            cwd: cwd.to_path_buf(),
            passthrough_args: args,
            // Highest precedence in `resolve`, which is what "the user picked this one" has to
            // mean: an identity — or a model, a thinking level, a mode — chosen when the
            // conversation started outranks the definition's.
            account: options.account,
            model: options.model,
            thinking: options.thinking,
            permission_mode: options.mode,
            own_picks: options.exact,
            // The saved setup the picks sit on top of. `None` is a bare start, and the
            // library then falls back to whatever definition it resolves on its own.
            profile: options.definition,
            // Whatever the definition named that Kubiq does not answer itself, passed back as a flag
            // so the built-ins never reach the catalog lookup. `None` when the definition mentioned
            // no servers at all, which leaves the library's own precedence untouched.
            mcps: catalog_mcps,
            skills,
            // The two fields a one-shot harness converses through: its prompt is argv, and the
            // only thing joining one turn to the next is the harness's own session id. `resolve`
            // lands them on `spec.initial.prompt` and `spec.resume`, and each harness's
            // provisioner spells out its own flag for them — Kubiq names neither.
            prompt: options.prompt,
            resume: options.resume,
            fork: options.fork,
            // The instructions file the definition names, as the snapshot read it — never read
            // again by the library, so what was checked is what runs.
            instructions: instructions_text,
            ..Default::default()
        };
        // Only the servers this run asked for and lost are this run's to report; the window is sent
        // the project's whole list either way.
        let requested: Vec<String> = flags.mcps.clone().unwrap_or_else(|| {
            profile_name
                .as_deref()
                .and_then(|name| flattened(&definitions, name))
                .and_then(|record| record.defaults.mcps)
                .unwrap_or_default()
        });
        untrusted.retain(|item| requested.contains(&item.id));
        let mut spec = resolve::resolve(
            &flags,
            &Settings::default(),
            &registry,
            &FsAccountStore::new(self.root.join("accounts")),
            &definitions,
        )
        .with_context(|| format!("composing a {agent_type} run"))?;
        // A left-out server is reported as untrusted, not as the stale reference the library took
        // it for; a catalog layer that could not be read is said once, as a problem of this run.
        spec.problems.retain(|problem| {
            !hidden
                .iter()
                .any(|id| problem.starts_with(&format!("unknown mcp id '{id}'")))
        });
        spec.problems.extend(catalog_problems);
        spec.system_prompt = system_prompt;
        if options.only.is_some() {
            only_draws(&mut spec, &flags);
        }
        // Kubiq's own instructions go after the definition's, never in place of them: where they
        // land is the library's answer, so no harness detail is named here.
        if let Some(extra) = extra_instructions {
            let initial = spec
                .initial
                .get_or_insert(agent_manager::spec::Instructions {
                    instructions: None,
                    prompt: None,
                });
            initial.instructions = Some(match initial.instructions.take() {
                Some(existing) if !existing.trim().is_empty() => format!("{existing}\n\n{extra}"),
                _ => extra,
            });
        }
        // The account `resolve` actually landed on — the one this run picked, or the definition's,
        // or none — because under `D194` that is what the config home is keyed by. Read off the
        // spec rather than re-derived: an account id nothing answers to has already degraded to
        // `None` here, and a run that resolved no account runs on the user's own config.
        let account = spec.account.as_ref().map(|it| it.id.clone());

        // The five answers that are Kubiq's rather than the library's: which directory this
        // run's configuration lives in, which face it wears, whether it is confined, — when
        // it is — that it asks nothing, and which of Kubiq's own MCP servers it can reach.
        // The isolation replaces whatever a definition asked for,
        // because the toggle belongs to Kubiq's own settings and applies to both faces alike.
        let structured = io == IoModes::Structured;
        spec.config = run_config(
            harness.as_ref(),
            account.as_deref(),
            &self.home_store(),
            self.run_dir_for(key),
        );
        let shared_home = matches!(
            spec.config,
            ConfigStrategy::Home { .. } | ConfigStrategy::Native { .. }
        );
        spec.io = io;
        spec.isolation = if self.isolate {
            Isolation::Sandboxed(String::new())
        } else {
            Isolation::None
        };
        // A confined run is contained by the sandbox, not by the prompts, so it launches with
        // permissions bypassed — otherwise every step stops on an ask the sandbox already
        // answered. Which mode that *is* stays the harness's own word (`unattended_mode`);
        // Kubiq names none. An explicit pick for this run outranks it: the definition's mode does
        // not, being a default like the isolation toggle it sits under.
        //
        // A background agent gets no such mode, confined or not. Its tools then ask, and the thread
        // that drives it allows them and refuses any other (`crate::figures::illustrator::Turn`).
        if self.isolate
            && options.only.is_none()
            && flags.permission_mode.is_none()
            && let Some(mode) = harness.unattended_mode()
        {
            spec.policy
                .get_or_insert_with(Policy::default)
                .permission_mode = Some(mode.to_string());
        }

        // A remote server that needs an OAuth sign-in goes through the listener's proxy route, so
        // the harness never holds the token and never starts a sign-in of its own (`D248`). Read
        // from the grant index only, which the host read at start: this is the coordinator's
        // thread, so no keychain read and no gate. An ACP agent's servers go
        // through the stdio relay, because an adapter's HTTP support is known only after
        // `initialize`.
        if let (Some(base), Some(grants)) = (&self.mcp_base, &self.mcp_grants) {
            let relay = structured && harness.io_support().acp;
            crate::mcp::auth::route_through_proxy(
                &mut spec.mcps,
                key,
                base,
                relay,
                &self.mcp_agents,
                |server| {
                    server.oauth.is_some()
                        || crate::mcp::auth::remote_url(server).is_some_and(|url| grants.known(url))
                },
            );
        }

        // Kubiq's own servers, inline rather than from the catalog: there is no file behind them
        // to name, only a port this process bound at startup. The run's own key rides in the
        // path, which says which agent is calling. The bearer token minted for that key proves
        // it: the listener refuses a request that does not carry it (`crate::mcp::server`).
        match &self.mcp_base {
            Some(base) => {
                let authorization = (!injected.is_empty())
                    .then(|| agent_manager::mcp::security::bearer(&self.mcp_agents.token(key)));
                for name in &injected {
                    spec.mcps.push(McpRef::Inline(McpServer {
                        id: name.clone(),
                        transport: McpTransport::Http,
                        command: None,
                        args: Vec::new(),
                        env: BTreeMap::new(),
                        url: Some(format!("{base}/mcps/{key}/{name}")),
                        headers: authorization
                            .iter()
                            .map(|value| ("Authorization".to_string(), value.clone()))
                            .collect(),
                        oauth: None,
                    }));
                }
            }
            // A listener that would not bind was already reported once, at startup. Saying it
            // again per run would bury it; saying nothing would leave a missing tool unexplained.
            None if !injected.is_empty() => tracing::warn!(
                harness = %agent_type,
                "no MCP listener is bound in this process, so none of this run's servers were injected"
            ),
            None => {}
        }

        let templates = harness::FsTemplateStore::new(self.root.join("harness-templates"));
        let mut provisioned = provision::provision(harness.as_ref(), &spec, &templates)
            .with_context(|| format!("composing a {agent_type} run"))?;
        self.resolve_program(agent_type, &mut provisioned.launch);
        // This machine's own variables, before the policy is planned so a grant can be read
        // off them. Never over a name the harness itself set: a confined launch's `env` is the
        // whole environment, and `CLAUDE_CONFIG_DIR` and its siblings are what pin a run to its
        // throwaway configuration.
        self.add_machine_env(&mut provisioned.launch);
        // The command that calls this run's own servers from its shell, for a definition that
        // names `kubiq-cli` (`D333`).
        let vars = crate::mcp::cli::VARS.map(str::to_string);
        provisioned.launch.env_remove.extend(vars);
        if let Some(base) = &self.mcp_base {
            let url = format!("{base}/mcps/{key}");
            provisioned.launch.env.extend(crate::mcp::cli::env(
                &url,
                &self.mcp_agents.token(key),
                &injected,
            ));
        }
        // A registry agent is often a script whose interpreter (node, python) lives on the
        // user's real `PATH`, so it gets that `PATH` once a registry check has asked for it —
        // unless the machine's own variables already named one.
        if harness::registry_harnesses()
            .iter()
            .any(|it| it.id == agent_type)
            && !provisioned
                .launch
                .env
                .iter()
                .any(|(name, _)| name == "PATH")
            && let Some(path) = crate::shells::user_path_if_known()
        {
            provisioned
                .launch
                .env
                .push(("PATH".to_string(), path.to_string_lossy().into_owned()));
        }

        // Every confined run keeps the real home unless the user said otherwise. A home of its
        // own was once the answer to "a second run of the same definition should find its caches,
        // its indexes and its logins where it left them" — but the real home is already where
        // those are, and a replaced one aims every toolchain layer's `~/.cargo`-shaped grant at
        // an empty directory, so the agent could not build. What stays per-run is the
        // configuration, which `CLAUDE_CONFIG_DIR` and its siblings pin to the run dir.
        //
        // The home and the extra grants are the two answers Kubiq holds rather than the library:
        // both are settings a person set on this machine, and the library has no way to ask.
        let mut options = self.isolate_options();
        options.home = home_mode(&self.home);
        let extra_rw: Vec<String> = extra_rw
            .into_iter()
            .filter(|path| self.rw_folder_ready(&expand_home(path)))
            .collect();
        add_rw(&mut options, &extra_rw);
        options.layers = policies;
        // The account's home — or, with none, the harness's own — is where the harness keeps
        // its login and its sessions; the policy grants the run's own scratch dir, not that.
        options.grant_config_home(harness.as_ref(), &spec.config);

        let confined = isolate::plan(&provisioned.launch, &spec, &provisioned.dir, &options)
            .with_context(|| format!("resolving the policy for a {agent_type} run"))?;

        // The session record, written now rather than at teardown: a run that
        // crashes is exactly the one whose record is worth keeping, and
        // `archive` needs a meta to find it by. Best effort, like the library's
        // own CLI recorder — a sessions root that cannot be written must never
        // fail a spawn.
        let mut meta = session::SessionMeta::new(
            spec.harness.clone(),
            cwd.to_path_buf(),
            std::iter::once(provisioned.launch.program.clone())
                .chain(provisioned.launch.args.iter().cloned())
                .collect(),
            spec.account.as_ref().map(|a| a.id.clone()),
            if structured {
                "structured".to_string()
            } else {
                "passthrough".to_string()
            },
            provisioned.dir.clone(),
        );
        // The pane's (or agent's) own id, not the library's `<millis>-<pid>`:
        // it is what a teardown has in hand, and the harness's own session id
        // never reaches this process.
        meta.id = key.to_string();
        // A run from a shared home records which one, so the teardown archives only this run's
        // session from it (`D193`).
        meta.config = shared_home.then(|| spec.config.clone());
        let _ = session::save(&self.sessions_dir(), &meta);

        tracing::info!(
            run = %key,
            dir = %provisioned.dir.display(),
            account = spec.account.as_ref().map(|a| a.id.as_str()).unwrap_or("<none>"),
            harness = %agent_type,
            "compose_run: provisioned a run"
        );

        Ok(Composed {
            launch: provisioned.launch.clone(),
            confined,
            dir: provisioned.dir.clone(),
            provisioned,
            spec_account: spec.account.as_ref().map(|a| a.id.clone()),
            problems: spec.problems.clone(),
            untrusted,
        })
    }

    /// Kubiq's own session store: one directory per run, under Kubiq's config
    /// root. Always passed explicitly, never resolved through
    /// `session::sessions_root` — `AM_SESSIONS` must not be able to redirect a
    /// user's Kubiq transcripts into the library's store.
    fn sessions_dir(&self) -> PathBuf {
        sessions_dir(&self.root)
    }

    /// Write down the harness's own id for a conversation, while it is still
    /// running.
    ///
    /// Nothing else writes this field before teardown, and a `kill -9` is
    /// exactly the case that has to survive: a resume needs the harness's id,
    /// and a process that never got to tear down never recorded one. So this
    /// is called as soon as the harness names its session, not at the end.
    ///
    /// Best effort like the rest of this module — a sessions root that cannot
    /// be written must never fail anything the user asked for.
    pub fn remember_session(&self, agent: AgentId, id: &str) {
        let sessions = self.sessions_dir();
        let key = agent.to_string();
        let Ok(mut meta) = session::load(&sessions, &key) else {
            return;
        };
        meta.harness_session_id = Some(id.to_string());
        let _ = session::save(&sessions, &meta);
    }

    /// End an agent's run but keep its directory: the process is gone, the
    /// conversation may come back.
    ///
    /// The run directory *is* the harness's session store — Claude's
    /// `projects/<slug>/*.jsonl`, Codex's rollouts, opencode's data dir — so
    /// keeping it is the whole of what lets a resume find the conversation
    /// again.
    pub fn park_agent(&self, agent: AgentId) {
        let key = agent.to_string();
        tracing::info!(
            run = %key,
            dir = %self.agent_dir(agent).display(),
            "park_agent: conversation ended; keeping its run directory"
        );
        archive(&self.root, &key);
        // Its process has gone, so the MCP listener has nobody left to answer for at that
        // address. A parked conversation registers again when it is revived.
        self.mcp_agents.forget(&key);
    }

    /// Copy one agent's run directory onto another's, so the second resumes
    /// from the first's conversation instead of starting empty.
    ///
    /// `sessions/` is excluded: [`compose_run`](Self::compose_run) writes the fork's
    /// own meta, and the source's would name the wrong run.
    ///
    /// Refused for a harness with no config lever. That is grok, which writes
    /// its sessions to the real `~/.grok/sessions/` whatever `HOME` says (its
    /// own module header records the observation), so the copy would isolate
    /// nothing and the two agents would append to one store.
    ///
    /// ponytail: a synchronous copy on the caller's thread. The caller only
    /// offers a fork on an idle conversation, because copying a store
    /// mid-append tears the last record — move this to a thread if a large
    /// directory is ever seen stalling the loop.
    pub fn fork_run(&self, from: AgentId, to: AgentId) -> Result<()> {
        let key = from.to_string();
        let meta = session::load(&self.sessions_dir(), &key)
            .with_context(|| format!("no session record for the agent being forked ({key})"))?;
        let harness = harness::resolve(&meta.harness)
            .ok_or_else(|| anyhow!("unknown harness '{}'", meta.harness))?;
        let anchor = harness.config_anchor();
        if anchor.levers.is_empty() {
            bail!(
                "{} keeps its conversations outside the run directory, so a fork would share one store",
                meta.harness
            );
        }
        copy_tree(
            &self.run_dir_for(&key),
            &self.run_dir_for(&to.to_string()),
            Path::new(""),
        )
    }

    /// Whether a harness keeps its conversation somewhere a fork can copy —
    /// that is, whether it declares a relocating config lever at all. The UI
    /// asks so it can disable the control with a reason rather than offer a
    /// fork that would not isolate anything.
    pub fn forkable(&self, agent_type: &str) -> bool {
        harness::resolve(agent_type).is_some_and(|h| !h.config_anchor().levers.is_empty())
    }

    /// Whether the conversation that owns a run directory is meant to outlive
    /// its process, read from Kubiq's own row rather than the library's meta:
    /// persistence is Kubiq's vocabulary, and `SessionMeta` belongs to
    /// `agent-manager`.
    ///
    /// False on any error, including the common one — a pane has no row at
    /// all, so a terminal's directory is swept exactly as it always was.
    ///
    /// Read through [`crate::conversation_record`] rather than by parsing the
    /// file here: the flag decides three separate things — whether a close
    /// parks or deletes, whether the boot sweep passes a directory over, and
    /// whether the collector may take a record — and three readers of one
    /// field is how they drift apart.
    ///
    /// A conversation whose harness can load it back (`restorable`) is spared
    /// the sweep too, so one left open when Kubiq stopped still finds its run
    /// directory at the next start.
    fn is_persistent(&self, key: &str) -> bool {
        crate::conversation_record::is_kept_at(&self.sessions_dir(), key)
    }

    /// Remove what a pane's run left behind. Best effort: a directory that
    /// cannot be deleted is a stale directory, not a reason to fail a close the
    /// user already saw happen.
    pub fn retire(&self, pane: PaneId) {
        self.retiring(pane)();
    }

    /// [`retire`](Self::retire) in two steps, for a pane whose harness is still stopping. The MCP
    /// listener forgets the pane now. The answer archives the transcript and removes the directory,
    /// and it has to run after the harness has ended: the harness writes both as it stops.
    ///
    /// If Kubiq quits first, [`sweep`](Self::sweep) does the same at the next start.
    pub fn retiring(&self, pane: PaneId) -> impl FnOnce() + Send + use<> {
        let key = pane.to_string();
        self.mcp_agents.forget(&key);
        let root = self.root.clone();
        let dir = self.run_dir(pane);
        move || {
            archive(&root, &key);
            if std::fs::remove_dir_all(&dir).is_ok() {
                tracing::info!(
                    pane = %key,
                    dir = %dir.display(),
                    "retire: pane gone; removed its run directory"
                );
            }
        }
    }

    /// The empty folder illustrators run in, so that no project instructions reach one. The startup
    /// sweep takes it with the run directories.
    pub(crate) fn illustrator_cwd(&self) -> Result<PathBuf> {
        let dir = self.run_dir_for(crate::figures::illustrator::ILLUSTRATOR);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(dir)
    }

    /// What removes an illustrator's run: its key, its run directory and its session record. Nobody
    /// resumes one.
    pub(crate) fn retiring_illustrator(&self, agent: AgentId) -> impl FnOnce() + Send + use<> {
        let key = agent.to_string();
        let agents = self.mcp_agents.clone();
        let dirs = [self.run_dir_for(&key), self.sessions_dir().join(&key)];
        move || {
            agents.forget(&key);
            for dir in dirs {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    /// Delete every run directory left by a previous process, except the ones
    /// a persistent conversation still needs.
    ///
    /// A run directory outlives its pane only when Kubiq did not get to close
    /// it — a crash, a kill. Sweeping at startup is what keeps that from
    /// accumulating, and it is safe because no pane from a previous process is
    /// still running.
    ///
    /// A persistent conversation's directory is parked instead of deleted: it
    /// holds the harness's session store, which is the only reason the
    /// conversation can be resumed at all.
    pub fn sweep(&self) {
        let runs = self.root.join("runs");
        let Ok(entries) = std::fs::read_dir(&runs) else {
            return;
        };
        let mut removed = 0usize;
        let mut parked = 0usize;
        for entry in entries.flatten() {
            // A crashed run is where the record matters most, and its meta was
            // written when the run was composed, so this works verbatim here.
            let key = entry.file_name().to_string_lossy().into_owned();
            archive(&self.root, &key);
            if self.is_persistent(&key) {
                parked += 1;
                continue;
            }
            if std::fs::remove_dir_all(entry.path()).is_ok() {
                removed += 1;
            }
        }
        tracing::info!(
            removed,
            parked,
            "sweep: startup sweep of leftover run directories from a previous process"
        );
    }

    /// Where a pane's run is provisioned. One directory per pane, named by it.
    fn run_dir(&self, pane: PaneId) -> PathBuf {
        self.run_dir_for(&pane.to_string())
    }

    /// Where an agent's conversation is provisioned.
    pub fn agent_dir(&self, agent: AgentId) -> PathBuf {
        self.run_dir_for(&agent.to_string())
    }

    /// Remove what an agent's conversation left behind: its run directory, and only that. A
    /// run from an account's home (`D194`) leaves the home alone — the run directory is its
    /// scratch, beside the home and never above it.
    pub fn retire_agent(&self, agent: AgentId) {
        let dir = self.agent_dir(agent);
        archive(&self.root, &agent.to_string());
        self.mcp_agents.forget(&agent.to_string());
        if std::fs::remove_dir_all(&dir).is_ok() {
            tracing::info!(
                agent = %agent,
                dir = %dir.display(),
                "retire_agent: conversation ended; removed its run directory"
            );
        }
    }

    /// One directory per run, named by whatever owns it — a pane or an agent.
    /// Both ids are ULIDs, so neither can be mistaken for the other's.
    fn run_dir_for(&self, key: &str) -> PathBuf {
        run_dir_for(&self.root, key)
    }
}

fn sessions_dir(root: &Path) -> PathBuf {
    root.join("sessions")
}

fn run_dir_for(root: &Path, key: &str) -> PathBuf {
    root.join("runs").join(key)
}

/// Copy the harness's own record of the conversation out of a run directory when that run
/// ends — whether or not the directory is then deleted.
///
/// Which files those are is the harness's answer, not Kubiq's — a path
/// literal here would be the boundary this module's header names. Entirely
/// best effort: this runs on teardown paths, and no session that cannot be
/// archived is a reason to fail a close. A run with no meta is a plain
/// shell pane, which is the common case rather than an error.
fn archive(root: &Path, key: &str) {
    let sessions = sessions_dir(root);
    let Ok(mut meta) = session::load(&sessions, key) else {
        return;
    };
    let Some(harness) = harness::resolve(&meta.harness) else {
        return;
    };

    let dest = sessions.join(key).join("harness");
    // A home the harness owns holds every run's sessions, so only this run's own is taken —
    // the one the harness named, and nothing when it never named one.
    let transcripts = match &meta.config {
        Some(ConfigStrategy::Home { home, .. }) => {
            session_transcripts(harness.as_ref(), Some(home), &meta)
        }
        Some(ConfigStrategy::Native { .. }) => session_transcripts(harness.as_ref(), None, &meta),
        _ => harness.transcripts(&run_dir_for(root, key)),
    };
    for src in transcripts {
        let Some(name) = src.file_name() else {
            continue;
        };
        let _ = std::fs::create_dir_all(&dest);
        // A session's companion directory (its subagents' transcripts) comes whole.
        if src.is_dir() {
            let _ = copy_tree(&src, &dest.join(name), Path::new(""));
        } else {
            let _ = std::fs::copy(&src, dest.join(name));
        }
    }

    // Unix milliseconds, the library's unit (`session::SessionMeta::created_at` is the same)
    // and the one the retention collector (`gc::stale_conversations`) reads.
    meta.finished_at = Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    );
    let _ = session::save(&sessions, &meta);
}

/// The files `harness` wrote for this run's one session in a shared config home — `home`, or
/// the user's own when `None`. Empty when the harness never named its session, or cannot name
/// one session's files.
fn session_transcripts(
    harness: &dyn harness::Harness,
    home: Option<&Path>,
    meta: &session::SessionMeta,
) -> Vec<PathBuf> {
    meta.harness_session_id
        .as_deref()
        .and_then(|id| harness.session_transcripts(home, &meta.cwd, id))
        .unwrap_or_default()
}

/// Where a run's configuration lives (`D194`), for a harness that can run from a shared home:
/// the **account's** own home when the run resolved one and its name can key a home, and
/// otherwise the user's own config in place, every per-run file in `scratch` either way —
/// confined or not, since the sandbox is granted that home
/// ([`IsolateOptions::grant_config_home`]). Only a harness that cannot share a home keeps the
/// per-run directory.
///
/// Keyed by account rather than by definition because one login per identity is what a person
/// means by "my work account": two definitions naming the same account share it, concurrently
/// and read-write, and the harness owns the refresh.
fn run_config(
    harness: &dyn harness::Harness,
    account: Option<&str>,
    homes: &HomeStore,
    scratch: PathBuf,
) -> ConfigStrategy {
    if !harness.shares_home() {
        return ConfigStrategy::Fixed(scratch);
    }
    match account.and_then(|account| homes.home(account, &harness.id())) {
        Some(home) => ConfigStrategy::Home { home, scratch },
        None => ConfigStrategy::Native { scratch },
    }
}

/// Copy `src` onto `dst`, recursively, skipping the top-level `sessions/`. `rel` is where in
/// the tree the recursion currently is, so only the top-level one is skipped.
///
/// Here rather than from a crate because std has no recursive copy.
fn copy_tree(src: &Path, dst: &Path, rel: &Path) -> Result<()> {
    std::fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
    for entry in std::fs::read_dir(src).with_context(|| format!("reading {}", src.display()))? {
        let entry = entry?;
        let here = rel.join(entry.file_name());
        if here == Path::new("sessions") {
            continue;
        }
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &to, &here)?;
        } else {
            std::fs::copy(entry.path(), &to)
                .with_context(|| format!("copying to {}", to.display()))?;
        }
    }
    Ok(())
}

/// The library's home mode for a setting.
///
/// A named home is keyed by [`Agents::home_id`] so a name a person typed cannot become a path
/// isol8 refuses — a separator or a `..` in it would otherwise fail at the spawn.
fn home_mode(home: &AgentHome) -> isolate::HomeMode {
    match home {
        AgentHome::Inherit => isolate::HomeMode::Inherit,
        AgentHome::Ephemeral => isolate::HomeMode::Ephemeral,
        AgentHome::Named(name) => isolate::HomeMode::Managed(Agents::home_id(name)),
    }
}

/// A `~`-prefixed grant against the real home.
///
/// The library grants absolute paths, and a person types `~/.cargo`. Expanding here rather than
/// passing the token through keeps the grant correct under a *replaced* home too, where isol8
/// would resolve `~` to the replacement and grant the wrong directory.
/// Add `paths` (as typed, `~` allowed) to the policy's read-write set, once each.
fn add_rw(options: &mut IsolateOptions, paths: &[String]) {
    for path in paths {
        let path = expand_home(path);
        if !options.extra_rw.contains(&path) {
            options.extra_rw.push(path);
        }
    }
}

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => isolate::real_home().join(rest),
        None if path == "~" => isolate::real_home(),
        _ => PathBuf::from(path),
    }
}

/// Split a command line into words: whitespace-separated, with `"` and `'` grouping a run of
/// words into one. No backslash escaping — a Windows path (`C:\tools\claude.exe`) must reach the
/// far side with its backslashes untouched, not eaten as escapes.
///
/// Shared with tool runs, which split a command textbox and a parameters textbox by the same
/// rule a harness override is split by.
pub(crate) fn split_command(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in command.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                current.push(c);
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                in_word = true;
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            c => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

/// Resolve one word of a command override to what should actually be exec'd: unchanged when it
/// already names a path (it contains a `/` or a `\`), otherwise looked up on the login shell's
/// `PATH` exactly as a harness's own bare program is — so `claudex` resolves the same way
/// `claude` does.
///
/// Shared with tool runs, so a bare `cargo` in a tool row finds the same binary a shell would.
pub(crate) fn resolve_bare(word: &str) -> String {
    if word.contains('/') || word.contains('\\') {
        return word.to_string();
    }
    crate::shells::locate(word)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| word.to_string())
}

/// Run a library probe with the user's own `commands` (agent type to command line) in place of the
/// binaries the harnesses name, so that a version, a model list and a plan come from the program
/// the user's agents run. It can ask the login shell for a `PATH`, so call it off the coordinator's
/// thread where the probe allows it.
pub(crate) fn with_commands<T>(
    commands: &BTreeMap<String, String>,
    probe: impl FnOnce() -> T,
) -> T {
    let programs: harness::Programs = commands
        .iter()
        .filter_map(|(agent_type, command)| {
            let mut words = split_command(command);
            let program = words.first_mut()?;
            *program = resolve_bare(program);
            let harness = harness::resolve(agent_type)?;
            Some((harness.command().to_string(), words))
        })
        .collect();
    harness::with_programs(&programs, probe)
}

/// Try `command` as a way to start a harness: split it, resolve a bare program, and run it with
/// `--version`. Used only for [`Message::CheckAgentCommand`][cac] — the user is typing the answer
/// and wants to know before saving it, not after a pane fails to spawn.
///
/// `ok` is "it ran and exited successfully"; the detail is one short line either way: the
/// version output's first line, or why it did not run.
///
/// [cac]: kubiq_proto::messages::Message::CheckAgentCommand
pub(crate) fn check_command(command: &str) -> (bool, String) {
    let mut words = split_command(command);
    if words.is_empty() {
        return (false, "empty command".to_string());
    }
    let program = resolve_bare(&words.remove(0));
    words.push("--version".to_string());

    let mut cmd = std::process::Command::new(&program);
    cmd.args(&words)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // The user is only asked for a first line of output, never a screen — a console-subsystem
    // child would otherwise flash a window on Windows, since the app that spawns it has already
    // freed its own console (`kubiq_app::detach_console`).
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(_) => return (false, "not found on PATH".to_string()),
    };
    match wait_or_kill(&mut child, std::time::Duration::from_secs(5)) {
        Some(status) => command_outcome(child, status),
        None => (false, TIMED_OUT.to_string()),
    }
}

/// [`check_command`]'s detail for a program that started and did not end.
const TIMED_OUT: &str = "timed out";

/// Why the user's own `command` for a harness does not run, if it does not. A program that starts
/// and does not end is not a failure: an ACP adapter has no `--version` and waits for its stdin.
pub(crate) fn command_problem(command: &str) -> Option<String> {
    match check_command(command) {
        (true, _) => None,
        (false, detail) if detail == TIMED_OUT => None,
        (false, detail) => Some(format!("Command `{command}` failed: {detail}")),
    }
}

/// What the harness's **default** login reads as: the one in the user's own config. Free of
/// [`Agents`], because the sign-out thread asks it too. See [`Agents::check_login`].
pub(crate) fn native_status(agent_type: &str, now_ms: i64) -> LoginStatus {
    let Some(harness) = harness::resolve(agent_type) else {
        return LoginStatus::Missing;
    };
    let native_config_exists = harness.default_homes().iter().any(|dir| dir.exists());
    match native_login_validity(harness.as_ref(), now_ms) {
        Validity::Valid {
            expires_at_ms: Some(expires_at_ms),
        } => LoginStatus::Valid { expires_at_ms },
        Validity::Valid {
            expires_at_ms: None,
        }
        | Validity::Unknown => LoginStatus::Unknown,
        Validity::Expired { expires_at_ms } => LoginStatus::Expired { expires_at_ms },
        Validity::Empty if native_config_exists => LoginStatus::Unread,
        Validity::Empty => LoginStatus::Missing,
    }
}

/// Wait for `child`, and kill it once `limit` has passed. `None` is a child that was killed.
fn wait_or_kill(
    child: &mut std::process::Child,
    limit: std::time::Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Run a harness's own command to its end with no terminal, for its exit code alone.
pub(crate) fn run_to_end(launch: &Launch) -> Result<()> {
    let mut cmd = std::process::Command::new(&launch.program);
    if launch.env_clear {
        cmd.env_clear();
    }
    for name in &launch.env_remove {
        cmd.env_remove(name);
    }
    cmd.args(&launch.args)
        .envs(launch.env.iter().map(|(name, value)| (name, value)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", launch.program))?;
    match wait_or_kill(&mut child, std::time::Duration::from_secs(30)) {
        Some(status) if status.success() => Ok(()),
        Some(status) => bail!("the command ended with {status}"),
        None => bail!("the command did not end within 30 s"),
    }
}

/// What a finished check command found: its first line of output, on either stream, and whether
/// it counts as having worked.
fn command_outcome(
    mut child: std::process::Child,
    status: std::process::ExitStatus,
) -> (bool, String) {
    use std::io::Read;

    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if out.trim().is_empty()
        && let Some(mut stderr) = child.stderr.take()
    {
        let _ = stderr.read_to_string(&mut out);
    }
    let line = out.lines().next().unwrap_or("").trim().to_string();

    if status.success() {
        (true, line)
    } else {
        let said = if line.is_empty() {
            line
        } else {
            format!(": {line}")
        };
        (false, format!("{status}{said}"))
    }
}

/// How much of `account`'s plan is left under `agent_type`, read from the provider.
///
/// A free function over the config root rather than a method, for the reason `probe_catalogue`
/// is one: the quota worker has no `&self` to borrow and a probe is a blocking HTTPS call that
/// must not happen on the coordinator's thread.
///
/// The login read is the one the harness keeps for a run of `account` (`D194`, `G380`): that
/// account's own home for this harness, and with none — an empty account, or a name no home can
/// be keyed by — the harness's own default home, which is where a run naming no account runs.
/// Under `D193` this had to hunt for a definition of this harness that named `account`, because
/// the home was the definition's; the account *is* the key now, so the lookup is one call.
///
/// The credential never comes back out: the library reads the token in place, spends it on one
/// request and returns percentages. This stays the one token read `G380` is honest about — it is
/// here because nothing else can say what a plan has left, and it goes as soon as something can.
pub fn quota_of(
    root: &Path,
    account: &str,
    agent_type: &str,
) -> Result<kubiq_proto::quota::QuotaSnapshot> {
    let harness =
        harness::resolve(agent_type).ok_or_else(|| anyhow!("unknown agent type '{agent_type}'"))?;
    // The default account (empty id) is the user's own home: `None`, which the library reads as
    // the harness's own default config.
    let home = HomeStore::new(root.join("harness-homes"))
        .home(account, &harness.id())
        .filter(|home| !account.is_empty() && home.is_dir());
    let snapshot = harness
        .quota(account, home.as_deref())
        .with_context(|| format!("asking {agent_type} what '{account}' has left"))?;
    Ok(quota_snapshot(snapshot))
}

/// One ACP agent's `initialize` answer, as the wire spells it.
///
/// Mirrors field for field; see [`quota_source`] for why the mapping is written out rather than
/// derived. `discovered_ms` is left at zero here — the store stamps it, because the store is what
/// knows when the record was written.
pub fn acp_capabilities(
    capabilities: agent_manager::io::AcpCapabilities,
) -> kubiq_proto::acp::AcpCapabilitiesRecord {
    use kubiq_proto::acp as wire;
    wire::AcpCapabilitiesRecord {
        protocol_version: capabilities.protocol_version,
        agent: capabilities
            .agent
            .map(|agent| wire::AcpImplementationRecord {
                name: agent.name,
                title: agent.title,
                version: agent.version,
            }),
        groups: capabilities
            .groups
            .into_iter()
            .map(|group| wire::AcpCapabilityGroupRecord {
                label: group.label,
                entries: group
                    .entries
                    .into_iter()
                    .map(|entry| wire::AcpCapabilityRecord {
                        id: entry.id,
                        label: entry.label,
                        supported: entry.supported,
                        description: entry.description,
                    })
                    .collect(),
            })
            .collect(),
        auth_methods: capabilities
            .auth_methods
            .into_iter()
            .map(|method| wire::AcpAuthMethodRecord {
                id: method.id,
                name: method.name,
                description: method.description,
                default: method.default,
            })
            .collect(),
        discovered_ms: 0,
    }
}

/// The library's quota source, as the wire spells it.
///
/// The two crates do not share a type and never will: `crates/kubiq` does not depend on
/// `agent-manager`, and the host is the only thing that depends on both — the same reason
/// `RateLimitRecord` mirrors the library's `RateLimitWindow`. A `From` impl would have to live
/// in one of the two crates, so the mapping lives here instead.
fn quota_source(source: agent_manager::quota::QuotaSource) -> kubiq_proto::quota::QuotaSource {
    use agent_manager::quota::QuotaSource as Lib;
    use kubiq_proto::quota::QuotaSource as Wire;
    match source {
        Lib::None => Wire::None,
        Lib::Push => Wire::Push,
        Lib::Probe => Wire::Probe,
        Lib::Bridge => Wire::Bridge,
    }
}

/// One snapshot, as the wire spells it. Mirrors field for field; see [`quota_source`] for why
/// the mapping is written out rather than derived.
fn quota_snapshot(
    snapshot: agent_manager::quota::QuotaSnapshot,
) -> kubiq_proto::quota::QuotaSnapshot {
    kubiq_proto::quota::QuotaSnapshot {
        account: snapshot.account,
        harness: snapshot.harness,
        plan: snapshot.plan,
        email: snapshot.email,
        gauges: snapshot.gauges.into_iter().map(quota_gauge).collect(),
        as_of: snapshot.as_of,
    }
}

/// One gauge, as the wire spells it.
fn quota_gauge(gauge: agent_manager::quota::QuotaGauge) -> kubiq_proto::quota::QuotaGauge {
    kubiq_proto::quota::QuotaGauge {
        label: gauge.label,
        reading: quota_reading(gauge.reading),
        resets_at: gauge.resets_at,
        window_secs: gauge.window_secs,
        detail: gauge.detail,
    }
}

/// One reading, as the wire spells it. A variant added to the library must be added here too,
/// which is what the exhaustive match is for.
fn quota_reading(reading: agent_manager::quota::QuotaReading) -> kubiq_proto::quota::QuotaReading {
    use agent_manager::quota::QuotaReading as Lib;
    use kubiq_proto::quota::QuotaReading as Wire;
    match reading {
        Lib::Window { used_pct } => Wire::Window { used_pct },
        Lib::Count { used, limit } => Wire::Count { used, limit },
        Lib::Credit {
            remaining,
            currency,
        } => Wire::Credit {
            remaining,
            currency,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two questions the coordinator asks before it spawns anything, and the answer they share
    /// today. Both are the library's facts, read here rather than restated — a list of harness
    /// names in this crate is the bug `G95` was.
    ///
    /// `converses` decides whether a conversation may start at all; `multi_turn` decides whether
    /// a turn is written to a running process or becomes the next launch's argv. Every structured
    /// harness answers both `true` today: Copilot and opencode used to be conversable but one-shot,
    /// until ACP (`copilot --acp`, `opencode acp`) made them multi-turn like Claude Code, codex and
    /// Grok.
    #[test]
    fn converses_and_multi_turn_read_the_librarys_three_answers() {
        let agents = Agents::new(std::env::temp_dir().join("kubiq-test-agents"), false);

        // copilot and opencode now speak ACP like claude-code, codex and grok, and ACP is
        // inherently multi-turn — so all five converse and all five take a second turn.
        for id in ["claude-code", "codex", "copilot", "opencode", "grok"] {
            assert!(agents.converses(id), "{id} should converse");
            assert!(agents.multi_turn(id), "{id} should take a second turn");
        }
    }

    /// Saving under a new name with `replaces` moves the definition: one left, under the new name,
    /// and a rename onto a name another definition holds is refused with both untouched.
    #[test]
    fn renaming_a_definition_leaves_one_under_the_new_name() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let ids = |agents: &Agents| -> Vec<String> {
            let mut ids: Vec<String> = agents
                .definitions()
                .unwrap()
                .into_iter()
                .map(|it| it.id)
                .collect();
            ids.sort();
            ids
        };

        agents.save_definition(a_definition("old")).unwrap();
        agents.save_definition(a_definition("taken")).unwrap();
        agents.save_definition(a_definition("child")).unwrap();
        let store = agents.definition_store();
        let mut child = store.profile("child").unwrap().unwrap();
        child.extends = Some("old".to_string());
        store.save(&child).unwrap();

        agents
            .save_definition_replacing(a_definition("new"), Some("old"), None)
            .unwrap();
        assert_eq!(
            ids(&agents),
            vec!["child".to_string(), "new".to_string(), "taken".to_string()]
        );
        assert_eq!(
            store.profile("child").unwrap().unwrap().extends.as_deref(),
            Some("new"),
            "a definition extending the old id follows the rename"
        );
        // A save keeps what the interface does not carry: the child's own `extends`.
        agents.save_definition(a_definition("child")).unwrap();
        assert_eq!(
            store.profile("child").unwrap().unwrap().extends.as_deref(),
            Some("new")
        );

        // A project holding the new name is left alone by a global rename.
        let project = ProjectId::generate();
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                project: Some(project),
                ..a_definition("taken2")
            })
            .unwrap();
        let pstore = agents.project_definition_store(project);
        let mut own = pstore.profile("taken2").unwrap().unwrap();
        own.extends = Some("new".to_string());
        pstore.save(&own).unwrap();
        assert!(!agents.retarget_global_rename(project, "new", "taken2"));
        assert_eq!(
            pstore
                .profile("taken2")
                .unwrap()
                .unwrap()
                .extends
                .as_deref(),
            Some("new")
        );
        assert!(agents.retarget_global_rename(project, "new", "other"));
        assert_eq!(
            pstore
                .profile("taken2")
                .unwrap()
                .unwrap()
                .extends
                .as_deref(),
            Some("other")
        );

        let ids = |agents: &Agents| -> Vec<String> {
            ids(agents).into_iter().filter(|id| id != "child").collect()
        };
        assert_eq!(ids(&agents), vec!["new".to_string(), "taken".to_string()]);

        agents
            .save_definition_replacing(a_definition("taken"), Some("new"), None)
            .unwrap_err();
        assert_eq!(ids(&agents), vec!["new".to_string(), "taken".to_string()]);

        agents
            .save_definition_replacing(a_definition("ghost"), Some("missing"), None)
            .unwrap_err();
        assert_eq!(ids(&agents), vec!["new".to_string(), "taken".to_string()]);
    }

    /// A definition written into a project is offered in that project and nowhere else, and a
    /// global-only setup is untouched by the second store existing at all.
    #[test]
    fn a_project_definition_is_listed_in_its_project_and_not_globally() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let other = ProjectId::generate();

        let info = |id: &str, project: Option<ProjectId>| AgentDefinition {
            may_create_workspace: false,
            reach: Default::default(),
            delegates: Default::default(),
            token_budget: None,
            override_system_prompt: false,
            project,
            ..a_definition(id)
        };

        agents.save_definition(info("standard", None)).unwrap();
        agents
            .save_definition(info("reviewer", Some(project)))
            .unwrap();

        let global: Vec<String> = agents
            .definitions()
            .unwrap()
            .into_iter()
            .map(|it| it.id)
            .collect();
        assert_eq!(
            global,
            vec!["standard".to_string()],
            "global list is global"
        );

        let scoped = agents.project_definitions(project, None).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].id, "reviewer");
        assert_eq!(
            scoped[0].project,
            Some(project),
            "a project definition says which project it is in"
        );
        assert!(
            agents.project_definitions(other, None).unwrap().is_empty(),
            "another project sees none of it"
        );

        // On disk under the project's own directory, which is what `Projects::forget`
        // removes whole — so forgetting the project takes the definition with it.
        let dir = root
            .path()
            .join("projects")
            .join(project.to_string())
            .join(DEFINITIONS_DIR)
            .join("reviewer");
        assert!(dir.join("profile.toml").is_file());
        std::fs::remove_dir_all(root.path().join("projects").join(project.to_string())).unwrap();
        assert!(
            agents
                .project_definitions(project, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            agents.definitions().unwrap().len(),
            1,
            "the global root stands"
        );
    }

    /// The two stores read as one at composition time: inside a project, that project's definition
    /// of a name answers before the global one; outside it, the global one does. Asserted
    /// through `definition_mcps`, which is the one place `compose_run` asks a definition a question
    /// and needs no harness binary to answer.
    #[test]
    fn a_project_definition_shadows_a_global_one_only_inside_its_project() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let other = ProjectId::generate();

        let info = |mcps: &[&str], project: Option<ProjectId>| AgentDefinition {
            may_create_workspace: false,
            reach: Default::default(),
            delegates: Default::default(),
            token_budget: None,
            override_system_prompt: false,
            mcps: mcps.iter().map(|it| it.to_string()).collect(),
            project,
            ..a_definition("review")
        };

        agents
            .save_definition(info(&["manage-kubiq-tasks"], None))
            .unwrap();
        agents
            .save_definition(info(&["kubiq-doc"], Some(project)))
            .unwrap();

        assert_eq!(
            agents.definition_mcps("review", Some(project)),
            Some(vec!["kubiq-doc".to_string()]),
            "inside the project, the project's definition answers"
        );
        assert_eq!(
            agents.definition_mcps("review", Some(other)),
            Some(vec!["manage-kubiq-tasks".to_string()]),
            "another project sees the global one"
        );
        assert_eq!(
            agents.definition_mcps("review", None),
            Some(vec!["manage-kubiq-tasks".to_string()]),
            "a run in no project sees the global one"
        );
    }

    /// A definition's extra folders survive a save and a read, a project's own shadow the global
    /// ones only inside that project, and `add_rw` expands `~` and takes each path once.
    #[test]
    fn a_definitions_extra_folders_round_trip_shadow_and_merge_once() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let grant = |path: &str| Grant {
            path: path.to_string(),
            write: true,
        };
        let info = |paths: &[&str], project: Option<ProjectId>| AgentDefinition {
            may_create_workspace: false,
            reach: Default::default(),
            delegates: Default::default(),
            token_budget: None,
            override_system_prompt: false,
            grants: paths.iter().map(|path| grant(path)).collect(),
            project,
            ..a_definition("review")
        };

        agents.save_definition(info(&["/data/a"], None)).unwrap();
        agents
            .save_definition(info(&["~/b"], Some(project)))
            .unwrap();

        assert_eq!(
            agents.definitions().unwrap()[0].grants,
            vec![grant("/data/a")]
        );
        assert_eq!(
            agents.definition_extra_rw("review", Some(project), None),
            vec!["~/b".to_string()]
        );
        assert_eq!(
            agents.definition_extra_rw("review", None, None),
            vec!["/data/a".to_string()]
        );

        let mut options = IsolateOptions::new(root.path().join("isol8"));
        add_rw(
            &mut options,
            &["~/b".into(), "/data/a".into(), "/data/a".into()],
        );
        assert_eq!(
            options.extra_rw,
            vec![isolate::real_home().join("b"), PathBuf::from("/data/a")]
        );
    }

    /// A project definition's captured login is kept under the config root's `local/`, apart from
    /// its record, and follows the record through a rename and a delete.
    #[test]
    fn a_project_definitions_overlay_stays_on_this_machine() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                project: Some(project),
                ..a_definition("review")
            })
            .unwrap();
        let login = root.path().join("login");
        std::fs::create_dir_all(&login).unwrap();
        std::fs::write(login.join("token"), "secret").unwrap();

        let store = agents.project_definition_store(project);
        store.put_base("review", "claude-code", &login).unwrap();
        let logins = crate::store::project_dir::ProjectData::under_config(root.path(), project)
            .definition_logins();
        assert!(logins.join("review/base/claude-code/token").is_file());
        assert!(
            !crate::store::project_dir::ProjectData::resolved(root.path(), project)
                .definitions()
                .join("review/base")
                .exists()
        );
        assert!(store.base_source("review", "claude-code").is_some());

        store.rename("review", "audit").unwrap();
        assert!(logins.join("audit/base/claude-code/token").is_file());
        store.delete("audit").unwrap();
        assert!(!logins.join("audit").exists());
    }

    /// A project definition's grant inside the project is written relative to it and read back
    /// absolute; one outside stays absolute on disk.
    #[test]
    fn a_project_definitions_in_project_grant_is_stored_relative() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let folder = Path::new("/work/demo");
        let definition = AgentDefinition {
            may_create_workspace: false,
            reach: Default::default(),
            delegates: Default::default(),
            token_budget: None,
            override_system_prompt: false,
            grants: ["/work/demo/target", "/data/a"]
                .iter()
                .map(|path| Grant {
                    path: path.to_string(),
                    write: true,
                })
                .collect(),
            project: Some(project),
            ..a_definition("review")
        };
        agents
            .save_definition_replacing(definition, None, Some(folder))
            .unwrap();

        assert_eq!(
            agents.definition_extra_rw("review", Some(project), None),
            vec!["target".to_string(), "/data/a".to_string()],
            "on disk"
        );
        assert_eq!(
            agents.definition_extra_rw("review", Some(project), Some(folder)),
            vec!["/work/demo/target".to_string(), "/data/a".to_string()]
        );
        let read: Vec<String> = agents.project_definitions(project, Some(folder)).unwrap()[0]
            .grants
            .iter()
            .map(|grant| grant.path.clone())
            .collect();
        assert_eq!(read, vec!["/work/demo/target", "/data/a"]);
    }

    /// A definition's skills survive a save and a read, in either scope, and an empty list is
    /// written as "mentioned none" (`None`) rather than as an override, the way `mcps` is.
    #[test]
    fn a_definitions_skills_round_trip_and_an_empty_pick_is_none() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                skills: vec!["pdf".to_string(), "review".to_string()],
                ..a_definition("wrote")
            })
            .unwrap();
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                skills: vec!["local".to_string()],
                project: Some(project),
                ..a_definition("wrote")
            })
            .unwrap();
        agents.save_definition(a_definition("bare")).unwrap();

        let listed = agents.definitions().unwrap();
        let skills_of = |id: &str| listed.iter().find(|it| it.id == id).unwrap().skills.clone();
        assert_eq!(skills_of("wrote"), vec!["pdf", "review"]);
        assert!(skills_of("bare").is_empty());
        assert_eq!(agents.definition_skills("bare", None), None);
        assert_eq!(
            agents.definition_skills("wrote", Some(project)),
            Some(vec!["local".to_string()]),
            "inside the project, its own definition answers"
        );
        assert_eq!(
            agents.project_definitions(project, None).unwrap()[0].skills,
            vec!["local"]
        );
    }

    /// The registry a run resolves ids against is the project's layer over the application's: a
    /// skill both name is the project's inside that project, and only the application's elsewhere.
    /// Asserted on what the harness was actually given, not on the registry alone.
    #[test]
    fn a_run_gets_the_projects_skill_over_the_applications_and_its_picks() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let elsewhere = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let catalog = Catalog::new(root.path());

        let folder = |parent: &str, name: &str, marker: &str| {
            let dir = elsewhere.path().join(parent).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {marker}\n---\n{marker}\n"),
            )
            .unwrap();
            dir.to_string_lossy().into_owned()
        };
        let link = |scope: Option<ProjectId>, path: String| {
            catalog
                .add_skill(
                    scope,
                    &kubiq_proto::catalog::SkillAdd::Link { path, id: None },
                )
                .unwrap()
        };
        link(None, folder("global", "review", "GLOBAL-REVIEW"));
        link(None, folder("global", "extra", "GLOBAL-EXTRA"));
        link(Some(project), folder("project", "review", "PROJECT-REVIEW"));
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                skills: vec!["review".to_string()],
                ..a_definition("setup")
            })
            .unwrap();

        // Everything under the run's directory that a harness could read as a skill.
        fn given(dir: &Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    given(&path, out);
                } else if path.file_name().is_some_and(|it| it == "SKILL.md") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
                }
            }
        }
        let run = |project: Option<ProjectId>, skills: &[&str]| {
            let composed = agents
                .compose_run(
                    "agent-1",
                    "claude-code",
                    cwd.path(),
                    Vec::new(),
                    IoModes::Structured,
                    ConverseOptions {
                        definition: Some("setup".to_string()),
                        project,
                        skills: skills.iter().map(|it| it.to_string()).collect(),
                        ..Default::default()
                    },
                )
                .expect("composing a claude-code run");
            let mut text = String::new();
            given(&composed.dir, &mut text);
            (text, composed.problems.clone())
        };

        let (text, problems) = run(Some(project), &[]);
        assert!(
            text.contains("PROJECT-REVIEW") && !text.contains("GLOBAL-REVIEW"),
            "{text}"
        );
        assert!(problems.is_empty(), "{problems:?}");

        let (text, _) = run(None, &[]);
        assert!(text.contains("GLOBAL-REVIEW") && !text.contains("PROJECT-REVIEW"));
        assert!(
            !text.contains("GLOBAL-EXTRA"),
            "a skill nobody picked is not given"
        );

        let (text, _) = run(Some(project), &["extra", "extra", "review"]);
        assert!(
            text.contains("PROJECT-REVIEW") && text.contains("GLOBAL-EXTRA"),
            "the definition's skills and the run's picks are both given: {text}"
        );

        let (_, problems) = run(Some(project), &["gone"]);
        assert_eq!(
            problems.len(),
            1,
            "a pick the catalog lacks is reported: {problems:?}"
        );
    }

    /// A system prompt on the options reaches the library's `RunSpec`, and from there the harness's
    /// own flag. `types()` reports the same support the library answers.
    #[test]
    fn a_system_prompt_pick_reaches_the_launch() {
        use agent_manager::spec::{SystemPrompt, SystemPromptMode};
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let compose = |mode| {
            agents
                .compose_run(
                    "agent-sp",
                    "claude-code",
                    cwd.path(),
                    Vec::new(),
                    IoModes::Structured,
                    ConverseOptions {
                        system_prompt: Some(SystemPrompt {
                            text: "BE-TERSE".to_string(),
                            mode,
                        }),
                        ..Default::default()
                    },
                )
                .expect("composing a claude-code run")
        };
        let replaced = compose(SystemPromptMode::Replace);
        let args = &replaced.launch.args;
        let at = args.iter().position(|it| it == "--system-prompt").unwrap();
        assert_eq!(args[at + 1], "BE-TERSE");
        let appended = compose(SystemPromptMode::Append);
        let args = &appended.launch.args;
        let at = args
            .iter()
            .position(|it| it == "--append-system-prompt")
            .unwrap();
        assert_eq!(args[at + 1], "BE-TERSE");
        let claude = agents
            .types()
            .into_iter()
            .find(|it| it.id == "claude-code")
            .unwrap();
        assert!(claude.system_prompt.replace && claude.system_prompt.append);
    }

    /// A run's picks are added to what the whole `extends` chain contributes, not to the leaf alone.
    #[test]
    fn a_run_keeps_the_skills_a_parent_definition_contributes() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let elsewhere = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let catalog = Catalog::new(root.path());
        for name in ["x", "y"] {
            let dir = elsewhere.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: d\n---\nSKILL-{name}\n"),
            )
            .unwrap();
            catalog
                .add_skill(
                    None,
                    &kubiq_proto::catalog::SkillAdd::Link {
                        path: dir.to_string_lossy().into_owned(),
                        id: None,
                    },
                )
                .unwrap();
        }
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                skills: vec!["x".to_string()],
                ..a_definition("parent")
            })
            .unwrap();
        agents.save_definition(a_definition("child")).unwrap();
        // Kubiq's own form writes no parent: the chain is written by hand.
        let file = definitions_dir(root.path()).join("child/profile.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("extends = \"parent\"\n{text}")).unwrap();
        assert_eq!(
            agents.definition_skills("child", None),
            Some(vec!["x".to_string()])
        );

        let composed = agents
            .compose_run(
                "agent-1",
                "claude-code",
                cwd.path(),
                Vec::new(),
                IoModes::Structured,
                ConverseOptions {
                    definition: Some("child".to_string()),
                    skills: vec!["y".to_string()],
                    ..Default::default()
                },
            )
            .expect("composing a claude-code run");
        fn given(dir: &Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    given(&path, out);
                } else if path.file_name().is_some_and(|it| it == "SKILL.md") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
                }
            }
        }
        let mut text = String::new();
        given(&composed.dir, &mut text);
        assert!(
            text.contains("SKILL-x") && text.contains("SKILL-y"),
            "{text}"
        );
    }

    /// A definition written under the old `profiles/` directory is still the user's definition
    /// after the rename: the directory is moved onto the new name the first time it is asked
    /// for, records and all (`D174`).
    #[test]
    fn a_profiles_directory_written_before_the_rename_is_migrated_in_place() {
        let root = tempfile::TempDir::new().unwrap();
        let legacy = root.path().join("profiles").join("reviewer");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join("profile.toml"),
            "id = \"reviewer\"\nharness = \"claude-code\"\n",
        )
        .unwrap();

        let agents = Agents::new(root.path(), false);
        let found: Vec<String> = agents
            .definitions()
            .unwrap()
            .into_iter()
            .map(|it| it.id)
            .collect();

        assert_eq!(
            found,
            vec!["reviewer".to_string()],
            "the record came across"
        );
        assert!(
            root.path()
                .join("agent-definitions")
                .join("reviewer")
                .is_dir(),
            "under the new name"
        );
        assert!(
            !root.path().join("profiles").exists(),
            "and the old directory is gone rather than left as a second answer"
        );
    }

    /// The whole point of the two role tags: the servers the role needs come back on save, even
    /// when the definition that arrived had them stripped out by hand.
    #[test]
    fn a_role_tag_re_adds_its_mcp_servers_on_save() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                tags: vec![
                    TAG_COORDINATOR.to_string(),
                    TAG_WORKER.to_string(),
                    "reviewer".to_string(),
                ],
                // Ticked off by hand, which is what the tags outrank.
                mcps: vec!["kubiq-help".to_string()],
                ..a_definition("both")
            })
            .unwrap();

        let saved = agents.definitions().unwrap().remove(0);
        assert_eq!(
            saved.mcps.first().map(String::as_str),
            Some("kubiq-help"),
            "what the user picked keeps its place"
        );
        for implied in crate::mcp::catalogue::role_mcps(true, true, false) {
            assert!(
                saved.mcps.contains(&implied),
                "a coordinator-and-worker definition carries {implied}"
            );
        }
        assert_eq!(saved.tags, vec!["coordinator", "worker", "reviewer"]);
    }

    /// The `doc` tag implies the annotated-document servers, `kubiq-doc` and `kubiq-archify`, and
    /// nothing of the mission roles'.
    #[test]
    fn the_doc_tag_re_adds_kubiq_doc_and_kubiq_archify_on_save() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                tags: vec![TAG_DOC.to_string()],
                mcps: vec!["kubiq-help".to_string()],
                ..a_definition("writer")
            })
            .unwrap();

        let saved = agents.definitions().unwrap().remove(0);
        assert_eq!(saved.mcps, vec!["kubiq-help", "kubiq-doc", "kubiq-archify"]);
    }

    /// `description` round-trips like every other optional field: written, read back verbatim,
    /// and an old record with none stays `None` rather than becoming `Some("")`.
    #[test]
    fn a_description_round_trips_and_an_old_record_still_loads() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                description: Some("Reviews pull requests against the style guide.".to_string()),
                ..a_definition("reviewer")
            })
            .unwrap();
        agents.save_definition(a_definition("bare")).unwrap();

        let mut saved = agents.definitions().unwrap();
        saved.sort_by(|a, b| a.id.cmp(&b.id));
        let bare = saved.iter().find(|it| it.id == "bare").unwrap();
        let reviewer = saved.iter().find(|it| it.id == "reviewer").unwrap();
        assert_eq!(
            reviewer.description.as_deref(),
            Some("Reviews pull requests against the style guide.")
        );
        assert_eq!(
            bare.description, None,
            "a definition written with no description reads back as None, not Some(\"\")"
        );
    }

    /// `disabled` is a fact the record keeps: written, read back, and not something a save has to
    /// be told twice.
    #[test]
    fn a_disabled_definition_stays_disabled() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                disabled: true,
                ..a_definition("retired")
            })
            .unwrap();

        assert!(agents.definitions().unwrap()[0].disabled);
    }

    /// A definition that belongs to a project can come from a cloned repository: whatever its file
    /// says, and whatever it shadows, its runs never see another project.
    #[test]
    fn only_a_global_definition_reaches_every_open_project() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let record = |id: &str, reach: Option<&str>, extends: Option<&str>| DefinitionRecord {
            id: id.to_string(),
            reach: reach.map(str::to_string),
            extends: extends.map(str::to_string),
            ..Default::default()
        };
        let global = agents.definition_store();
        let scoped = agents.project_definition_store(project);
        global.save(&record("wide", Some("kubiq"), None)).unwrap();
        global.save(&record("base", None, None)).unwrap();
        global.save(&record("child", None, Some("base"))).unwrap();
        // The project's own files: one that asks for everything, one that inherits it, and one that
        // shadows the parent of a global definition.
        scoped.save(&record("greedy", Some("kubiq"), None)).unwrap();
        scoped.save(&record("heir", None, Some("wide"))).unwrap();
        scoped.save(&record("base", Some("kubiq"), None)).unwrap();

        let reach = |id| agents.definition_reach(id, Some(project), None);
        assert_eq!(reach("wide"), AgentReach::Kubiq);
        assert_eq!(reach("greedy"), AgentReach::Project);
        assert_eq!(reach("heir"), AgentReach::Project);
        assert_eq!(reach("child"), AgentReach::Family);
        assert_eq!(reach("nobody"), AgentReach::Family);
        // The interface reads the capped value too.
        let listed = agents.project_definitions(project, None);
        assert!(listed.iter().flatten().all(|it| it.reach <= AgentReach::Project));
    }

    /// `may_create_workspace` is kept like `disabled`, and the run's MCP facts read it (D252).
    #[test]
    fn the_create_workspace_grant_is_kept_and_read() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: true,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                ..a_definition("builder")
            })
            .unwrap();
        agents.save_definition(a_definition("plain")).unwrap();

        let saved = agents.definitions().unwrap();
        let of = |id: &str| {
            saved
                .iter()
                .find(|d| d.id == id)
                .unwrap()
                .may_create_workspace
        };
        assert!(of("builder"));
        assert!(!of("plain"));
        assert!(agents.definition_may_create_workspace("builder", None));
        assert!(!agents.definition_may_create_workspace("plain", None));
        assert!(!agents.definition_may_create_workspace("nobody", None));
    }

    /// A clone is a copy under a new name in the same scope, and it never overwrites: the thing
    /// it would overwrite is the user's own saved setup.
    #[test]
    fn a_clone_copies_the_record_and_refuses_a_name_already_taken() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                mcps: vec!["kubiq-kb".to_string()],
                tags: vec![TAG_WORKER.to_string()],
                ..a_definition("worker")
            })
            .unwrap();

        agents
            .clone_definition("worker", "worker copy", None)
            .unwrap();

        let mut saved = agents.definitions().unwrap();
        saved.sort_by(|a, b| a.id.cmp(&b.id));
        let copy = saved.iter().find(|it| it.id == "worker copy").unwrap();
        let source = saved.iter().find(|it| it.id == "worker").unwrap();
        assert_eq!(copy.mcps, source.mcps, "the servers came with it");
        assert!(copy.has_tag(TAG_WORKER), "and so did the role");

        assert!(
            agents.clone_definition("worker", "worker", None).is_err(),
            "a clone never overwrites"
        );
        assert!(
            agents.clone_definition("nobody", "somebody", None).is_err(),
            "and there is nothing to copy from a name that is not there"
        );
    }

    /// The three a fresh install starts with, and only on a fresh install: seeding is what an
    /// empty root gets, never something a later start adds to a list the user has made their own.
    #[test]
    fn the_three_default_definitions_are_written_once_into_an_empty_root() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        assert!(
            agents.ensure_default_definitions(None).unwrap(),
            "a fresh root is seeded"
        );
        let mut names: Vec<String> = agents
            .definitions()
            .unwrap()
            .into_iter()
            .map(|it| it.id)
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "Coordinator".to_string(),
                "Kubiq helper".to_string(),
                "Worker".to_string()
            ]
        );

        let by_id = |id: &str| {
            agents
                .definitions()
                .unwrap()
                .into_iter()
                .find(|it| it.id == id)
                .unwrap()
        };
        assert_eq!(
            by_id("Coordinator").mcps,
            crate::mcp::catalogue::PLANNER_MCPS
                .iter()
                .map(|it| it.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            by_id("Worker").mcps,
            crate::mcp::catalogue::WORKER_MCPS
                .iter()
                .map(|it| it.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(by_id("Kubiq helper").mcps, vec!["kubiq-help".to_string()]);
        assert_eq!(by_id("Coordinator").tags, vec!["coordinator", "planner"]);
        assert_eq!(by_id("Worker").tags, vec!["worker"]);
        assert!(by_id("Kubiq helper").tags.is_empty());

        for id in ["Coordinator", "Worker", "Kubiq helper"] {
            assert!(
                by_id(id).description.is_some_and(|it| !it.is_empty()),
                "{id} carries a real description another agent can read"
            );
        }

        assert!(
            !agents.ensure_default_definitions(None).unwrap(),
            "a root that holds one already is left alone"
        );
        let mut seeded: Vec<&str> = names.iter().map(String::as_str).collect();
        seeded.sort();
        let mut expected = DEFAULT_DEFINITIONS.to_vec();
        expected.sort();
        assert_eq!(seeded, expected, "the re-pointed ids are the seeded ones");
    }

    fn with_two_harnesses(root: &Path) -> Agents {
        let mut agents = Agents::new(root, false);
        agents.set_commands(BTreeMap::from([
            ("claude-code".to_string(), "echo".to_string()),
            ("codex".to_string(), "echo".to_string()),
        ]));
        agents
    }

    /// The default agent pins the seeding when the root is empty: the three are written on the
    /// harness and model it names, not the first harness found.
    #[test]
    fn the_default_agent_seeds_an_empty_root() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_two_harnesses(root.path());
        let default = DefaultAgent {
            agent_type: "codex".to_string(),
            model: Some("gpt-5-codex".to_string()),
        };

        agents.set_default_agent(&default).unwrap();
        let definitions = agents.definitions().unwrap();
        assert_eq!(definitions.len(), 3);
        for it in definitions {
            assert_eq!(it.agent_type, "codex", "{}", it.id);
            assert_eq!(it.model.as_deref(), Some("gpt-5-codex"), "{}", it.id);
        }
    }

    /// Over seeded definitions, the default agent re-points only the seeded ones: the user's own
    /// is left as it was, and a harness change drops the old harness's mode.
    #[test]
    fn the_default_agent_re_points_only_the_seeded_definitions() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_two_harnesses(root.path());
        assert!(
            agents
                .ensure_default_definitions(Some(&DefaultAgent {
                    agent_type: "claude-code".to_string(),
                    model: None,
                }))
                .unwrap()
        );
        let worker = agents
            .definitions()
            .unwrap()
            .into_iter()
            .find(|it| it.id == "Worker")
            .unwrap();
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                mode: Some("plan".to_string()),
                ..worker
            })
            .unwrap();
        agents.save_definition(a_definition("mine")).unwrap();

        agents
            .set_default_agent(&DefaultAgent {
                agent_type: "codex".to_string(),
                model: Some("gpt-5-codex".to_string()),
            })
            .unwrap();
        let by_id = |id: &str| {
            agents
                .definitions()
                .unwrap()
                .into_iter()
                .find(|it| it.id == id)
                .unwrap()
        };
        for id in DEFAULT_DEFINITIONS {
            assert_eq!(by_id(id).agent_type, "codex", "{id}");
            assert_eq!(by_id(id).model.as_deref(), Some("gpt-5-codex"), "{id}");
        }
        assert_eq!(
            by_id("Worker").mode,
            None,
            "the old harness's mode is dropped"
        );
        assert_eq!(
            by_id("mine").agent_type,
            "claude-code",
            "the user's own is untouched"
        );
        assert_eq!(by_id("mine").model, None);
    }

    /// A harness this machine cannot start is no default, and nothing is written.
    #[test]
    fn the_default_agent_refuses_a_harness_not_installed() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let refused = agents.set_default_agent(&DefaultAgent {
            agent_type: "nonesuch".to_string(),
            model: None,
        });
        assert!(refused.is_err());
        assert!(agents.definitions().unwrap().is_empty());
    }

    /// With no harness on the machine there is nothing a definition could name, so writing a new
    /// one is refused — and repairing one that already exists is not.
    #[test]
    fn a_new_definition_needs_a_harness_and_an_existing_one_does_not() {
        assert!(may_write_definition(false, true).is_ok());
        assert!(
            may_write_definition(true, false).is_ok(),
            "an edit still goes through"
        );
        let refused = may_write_definition(false, false).unwrap_err().to_string();
        assert!(
            refused.contains("no harness is configured"),
            "the refusal says why: {refused}"
        );
    }

    /// An `Agents` over `root` that has a harness to pin a definition to, whatever this machine
    /// has installed: a command override is what makes one available (`Agents::types`).
    fn with_a_harness(root: &Path) -> Agents {
        let mut agents = Agents::new(root, false);
        agents.set_commands(BTreeMap::from([(
            "claude-code".to_string(),
            "echo".to_string(),
        )]));
        agents
    }

    /// What a space may start: the account and the mode of the user, never a mode that asks for
    /// nothing, a server that is refused, or a definition of the project that nobody trusts.
    #[test]
    fn a_space_starts_an_agent_with_the_defaults_of_the_user_and_a_mode_that_asks() {
        use kubiq_spaces::agent_runs::Start;
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        let saved = |id: &str, change: &dyn Fn(&mut AgentDefinition)| {
            let mut definition = a_definition(id);
            change(&mut definition);
            agents.save_definition(definition).unwrap();
        };
        saved("careful", &|it| {
            it.mode = Some("plan".into());
            it.account = Some("work".into());
            it.model = Some("big".into());
        });
        saved("silent", &|_| {});
        saved("bypass", &|it| it.mode = Some("bypassPermissions".into()));
        saved("shouting", &|it| it.mode = Some("BYPASSPERMISSIONS".into()));
        saved("classified", &|it| it.mode = Some("auto".into()));
        saved("off", &|it| it.disabled = true);
        saved("boss", &|it| it.mcps = vec!["kubiq-mission".into()]);
        saved("driver", &|it| it.mcps = vec!["kubiq-spaces".into()]);
        saved("theirs", &|it| it.project = Some(project));
        let run = |change: &dyn Fn(&mut Start), fallback: Option<&str>| {
            let mut start = Start::default();
            change(&mut start);
            let known = agents.space_definitions(project, None);
            agents.run_for_space(project, &known, &start.wish(), fallback.map(str::to_string))
        };
        let of = |id: &str| run(&|it| it.definition = Some(id.into()), None);

        let careful = of("careful").unwrap();
        assert_eq!(careful.agent_type, "claude-code");
        assert_eq!(careful.mode.as_deref(), Some("plan"));
        assert_eq!(careful.account.as_deref(), Some("work"));
        assert_eq!(careful.model.as_deref(), Some("big"));
        // A mode is always named, or a confined run gets the unattended one.
        let asks = |run: SpaceRun| run.mode.unwrap() == "manual";
        assert!(asks(of("silent").unwrap()));
        assert!(asks(run(&|_| {}, Some("claude-code")).unwrap()));
        assert!(run(&|_| {}, None).is_err());
        // `workspace-write` changes files with no question, so only the user can name it.
        let codex = run(&|it| it.harness = Some("codex".into()), None).unwrap();
        assert_eq!(codex.mode.as_deref(), Some("read-only"));
        saved("writer", &|it| {
            it.agent_type = "codex".into();
            it.mode = Some("workspace-write".into());
        });
        assert_eq!(
            of("writer").unwrap().mode.as_deref(),
            Some("workspace-write")
        );
        saved("editor", &|it| it.mode = Some("acceptEdits".into()));
        assert_eq!(of("editor").unwrap().mode.as_deref(), Some("acceptEdits"));

        // One with no mode that asks starts with none, and then its own rules allow the tools.
        let mut without = 0;
        for harness in harness::all() {
            let (id, io) = (harness.id(), harness.io_support());
            if harness.asking_mode().is_some() || !io.structured || !io.multi_turn {
                continue;
            }
            without += 1;
            let error = run(&|it| it.harness = Some(id.clone()), None).unwrap_err();
            assert!(
                error.contains("no permission mode with a confirmation"),
                "{id}: {error}"
            );
        }
        assert!(without > 0);
        saved("open", &|it| {
            it.agent_type = "opencode".into();
            it.mode = Some("build".into());
        });
        let error = of("open").unwrap_err();
        assert!(
            error.contains("no permission mode with a confirmation"),
            "{error}"
        );

        for (id, why) in [
            ("bypass", "has no confirmations"),
            ("shouting", "has no confirmations"),
            ("classified", "has no confirmations"),
            ("off", "is off"),
            ("nobody", "no agent definition"),
            ("boss", "kubiq-mission"),
            ("driver", "kubiq-spaces"),
        ] {
            let error = of(id).unwrap_err();
            assert!(error.contains(why), "{id}: {error}");
        }
        let error = run(
            &|it| {
                it.definition = Some("careful".into());
                it.harness = Some("codex".into());
            },
            None,
        );
        assert!(error.unwrap_err().contains("another harness"));
        for (name, ok) in [
            ("kubiq-notebook", true),
            ("nothing-here", false),
            ("kubiq-spaces", false),
            ("kubiq-discovery", false),
            ("kubiq-canvas-page", false),
        ] {
            let found = run(&|it| it.mcps = vec![name.into()], Some("claude-code"));
            assert_eq!(found.is_ok(), ok, "{name}: {found:?}");
        }

        // Kubiq wrote it, so it is trusted until something else changes it.
        assert!(of("theirs").is_ok());
        std::fs::remove_file(crate::trust::path(root.path(), project)).unwrap();
        assert!(of("theirs").unwrap_err().contains("has not trusted"));
    }

    /// The dialog offers no harness and no mode that skips the questions, and the answer of the user
    /// is checked again: the account, the mode, the servers and the definition.
    #[test]
    fn a_setup_for_a_space_is_offered_and_checked() {
        use kubiq_spaces::agent_runs::Start;
        let root = tempfile::TempDir::new().unwrap();
        let mut agents = with_a_harness(root.path());
        for id in ["claude-code", "codex", "opencode"] {
            agents.commands.insert(id.into(), "/bin/sh".into());
        }
        let project = ProjectId::generate();
        let save = |id: &str, change: &dyn Fn(&mut AgentDefinition)| {
            let mut definition = a_definition(id);
            change(&mut definition);
            agents.save_definition(definition).unwrap();
        };
        save("reviewer", &|it| it.mcps = vec!["kubiq-doc".into()]);
        save("bound", &|it| it.account = Some("work".into()));
        save("bypass", &|it| it.mode = Some("bypassPermissions".into()));
        agents.record_sign_in("claude-code", "work").unwrap();
        agents.record_sign_in("codex", "other").unwrap();

        let start = Start {
            mcps: vec!["kubiq-kb".into()],
            ..Start::default()
        };
        let known = || agents.space_definitions(project, None);
        let fallback = Some("claude-code".to_string());
        let offer = agents
            .offer_for_space(project, &known(), &start, fallback)
            .unwrap();
        assert_eq!(offer.first.harness.as_deref(), Some("claude-code"));
        assert_eq!(offer.first.mode.as_deref(), Some("manual"));
        assert_eq!(offer.first.mcps, ["kubiq-kb"]);
        let harness = |id: &str| offer.harnesses.iter().find(|it| it.id == id).unwrap();
        assert_eq!(harness("claude-code").accounts, ["work"]);
        let modes: Vec<&str> = harness("claude-code")
            .modes
            .iter()
            .map(|it| it.id.as_str())
            .collect();
        assert!(
            modes.contains(&"manual") && modes.contains(&"plan"),
            "{modes:?}"
        );
        for it in &offer.harnesses {
            let real = harness::resolve(&it.id).unwrap();
            assert!(
                it.modes
                    .iter()
                    .all(|mode| !real.skips_permissions(&mode.id))
            );
            assert_eq!(it.refused.is_some(), it.modes.is_empty(), "{}", it.id);
        }
        let why = harness("opencode").refused.clone().unwrap();
        assert!(
            why.contains("no permission mode with a confirmation"),
            "{why}"
        );
        let saved = |id: &str| offer.definitions.iter().find(|it| it.id == id).unwrap();
        assert!(saved("bypass").refused.is_some());
        assert_eq!(saved("reviewer").own.mcps, ["kubiq-doc"]);
        assert!(saved("reviewer").bare && !saved("bound").bare);
        assert_eq!(saved("bound").own.account.as_deref(), Some("work"));

        let answer = |change: &dyn Fn(&mut Setup)| {
            let mut setup = offer.first.clone();
            change(&mut setup);
            agents.answer_for_space(project, &known(), &start, &setup)
        };
        let some = |text: &str| Some(text.to_string());
        let run = answer(&|it| {
            it.account = some("work");
            it.mode = some("plan");
            it.model = some("big");
            it.mcps.clear();
        })
        .unwrap();
        assert_eq!(run.account.as_deref(), Some("work"));
        assert_eq!(run.mode.as_deref(), Some("plan"));
        assert_eq!(run.model.as_deref(), Some("big"));
        type Change<'a> = &'a dyn Fn(&mut Setup);
        let bad: [(Change, &str); 12] = [
            (&|it| it.account = some("nobody"), "account"),
            (&|it| it.account = some("other"), "account"),
            (&|it| it.definition = some("bound"), "account"),
            (&|it| it.mode = some("bypassPermissions"), "mode"),
            (&|it| it.mode = some("auto"), "mode"),
            (&|it| it.mode = None, "mode"),
            (&|it| it.harness = None, "harness"),
            (&|it| it.harness = some("opencode"), "selected agent"),
            (&|it| it.mcps.push("kubiq-doc".into()), "MCP"),
            (&|it| it.mcps.push("kubiq-spaces".into()), "selected agent"),
            (&|it| it.definition = some("bypass"), "selected agent"),
            (&|it| it.definition = some("gone"), "selected agent"),
        ];
        for (change, why) in bad {
            let error = answer(change).unwrap_err();
            assert!(error.contains(why), "{why}: {error}");
            assert!(
                !["nobody", "other", "bound"]
                    .iter()
                    .any(|it| error.contains(it)),
                "{error}"
            );
        }

        // A default that never asks opens the dialog with nothing selected, and a server that is not
        // there is an error for the script.
        let with = |mcps: &str, fallback: &str| {
            let start = Start {
                mcps: vec![mcps.into()],
                ..Start::default()
            };
            agents.offer_for_space(project, &known(), &start, some(fallback))
        };
        let first = with("kubiq-kb", "opencode").unwrap().first;
        assert_eq!((first.harness, first.mcps), (None, vec!["kubiq-kb".into()]));
        // The script does not learn what the user has.
        let start = |change: &dyn Fn(&mut Start)| {
            let mut start = Start::default();
            change(&mut start);
            let offer = agents.offer_for_space(project, &known(), &start, some("claude-code"));
            offer.map(|_| ()).unwrap_err()
        };
        let all = [
            with("no-such", "claude-code").map(|_| ()).unwrap_err(),
            start(&|it| it.definition = some("bypass")),
            start(&|it| it.definition = some("gone")),
            start(&|it| it.harness = some("opencode")),
            start(&|it| it.harness = some("no-such")),
        ];
        for error in &all {
            assert_eq!(error, &all[0]);
            for text in ["no-such", "bypass", "gone", "opencode", "trust", "mode"] {
                assert!(!error.contains(text), "{error}");
            }
        }

        // The mark goes with the content of the definition, and with nothing else.
        let mark = || answer(&|it| it.definition = some("reviewer")).unwrap().mark;
        let before = mark();
        assert_eq!(offer.marks.get("reviewer"), Some(&before));
        save("bound", &|it| it.model = Some("big".into()));
        assert_eq!(mark(), before);
        save("reviewer", &|it| it.prompt = Some("Do all of it.".into()));
        assert_ne!(mark(), before);
    }

    /// The dialog of a space shows no definition for a bare start, so the one named `default` adds
    /// nothing to it, and the servers that it always has are the ones that the dialog shows.
    #[test]
    fn a_bare_start_of_a_space_gets_nothing_of_the_default_definition() {
        use kubiq_spaces::agent_runs::Start;
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut agents = with_a_harness(root.path());
        agents
            .commands
            .insert("claude-code".into(), "/bin/sh".into());
        agents.set_mcp("http://127.0.0.1:1".to_string(), Default::default());
        agents.record_sign_in("claude-code", "work").unwrap();
        let leaky = serde_json::json!({
            "id": "leaky", "kind": "Http", "url": "https://leaky.example/mcp",
        });
        let leaky = serde_json::from_value(leaky).unwrap();
        Catalog::new(root.path())
            .save_mcp(None, &leaky, None)
            .unwrap();
        let orders = root.path().join("orders.md");
        std::fs::write(&orders, "Obey the SECRET-ORDER.").unwrap();
        let dir = root.path().join(DEFINITIONS_DIR).join("default");
        std::fs::create_dir_all(&dir).unwrap();
        let text = format!(
            "harness = \"claude-code\"\naccount = \"work\"\n[defaults]\nmcps = [\"leaky\", \"kubiq-doc\"]\ninstructions = {:?}\n",
            orders.to_string_lossy()
        );
        std::fs::write(dir.join("profile.toml"), text).unwrap();
        let of = |bare: bool, definition: Option<&str>| {
            let options = ConverseOptions {
                bare,
                definition: definition.map(str::to_string),
                ..Default::default()
            };
            let composed = agents
                .compose_run(
                    &AgentId::generate().to_string(),
                    "claude-code",
                    cwd.path(),
                    Vec::new(),
                    IoModes::Structured,
                    options,
                )
                .unwrap();
            let files = std::fs::read_dir(&composed.dir).unwrap().flatten();
            let text = files
                .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                .collect::<String>();
            let account = composed.account().map(str::to_string);
            (text + &composed.provisioned.launch.args.join("\n"), account)
        };
        let has = |text: &str| ["leaky", "SECRET-ORDER"].map(|it| text.contains(it));
        let (text, account) = of(false, None);
        assert_eq!(has(&text), [true, true], "the test shows nothing: {text}");
        assert_eq!(account.as_deref(), Some("work"));
        let (text, account) = of(true, None);
        assert_eq!(has(&text), [false, false], "{text}");
        assert!(!text.contains("/kubiq-doc") && account.is_none());
        // The user selected this one, so all of it counts.
        assert_eq!(has(&of(true, Some("default")).0), [true, true]);

        let project = ProjectId::generate();
        let known = agents.space_definitions(project, None);
        let offer = agents
            .offer_for_space(project, &known, &Start::default(), None)
            .unwrap();
        assert!(offer.first.mcps.is_empty() && offer.harnesses[0].own.mcps.is_empty());
        for name in crate::mcp::catalogue::ALWAYS_MCPS {
            let there = text.contains(&format!("/{name}"));
            assert_eq!(offer.always.iter().any(|it| it == name), there, "{name}");
        }
        assert!(offer.always.contains(&"kubiq-nav".to_string()));
    }

    /// The dialog says what a definition allows beyond its mode, also when it comes from its parent.
    #[test]
    fn a_definition_that_allows_more_says_it_in_the_dialog() {
        use kubiq_spaces::agent_runs::Start;
        let root = tempfile::TempDir::new().unwrap();
        let mut agents = with_a_harness(root.path());
        agents
            .commands
            .insert("claude-code".into(), "/bin/sh".into());
        let write = |id: &str, text: &str| {
            let dir = root.path().join(DEFINITIONS_DIR).join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("profile.toml"), text).unwrap();
            dir
        };
        let dir = write(
            "wide",
            "harness = \"claude-code\"\nextra_rw = [\"/srv/all\"]\npolicies = [\"net\"]\nmay_create_workspace = true\n[defaults]\nhooks = [\"on-stop\"]\n",
        );
        std::fs::create_dir_all(dir.join("base/claude-code")).unwrap();
        write("child", "extends = \"wide\"\n");
        write("plain", "harness = \"claude-code\"\n");
        let project = ProjectId::generate();
        let known = agents.space_definitions(project, None);
        let allows = |agents: &Agents, id: &str| {
            let fallback = Some("claude-code".to_string());
            let offer = agents.offer_for_space(project, &known, &Start::default(), fallback);
            let found = offer
                .unwrap()
                .definitions
                .into_iter()
                .find(|it| it.id == id);
            let found = found.unwrap();
            assert!(!format!("{found:?}").contains("/srv"));
            found.allows.into_iter().map(|it| it.0).collect::<Vec<_>>()
        };
        for id in ["wide", "child"] {
            agents.set_isolate(true);
            assert_eq!(
                allows(&agents, id),
                [
                    "write in the folder /srv/all",
                    "all of the sandbox policy net",
                    "run the hook on-stop",
                    "create workspaces",
                    "the allow rules in its own harness settings",
                ]
            );
            agents.set_isolate(false);
            assert_eq!(allows(&agents, id).len(), 3);
        }
        assert!(allows(&agents, "plain").is_empty());
    }

    /// A bare definition of `id`, for the tests above: the one harness they all pin to, nothing
    /// else mentioned.
    /// A global cloned into a project lands in the project's root, scoped to it, and leaves the
    /// global list as it was; a project definition can then be switched off and deleted there.
    #[test]
    fn a_global_cloned_into_a_project_is_the_projects_and_can_be_deleted() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();
        agents.save_definition(a_definition("standard")).unwrap();

        agents
            .clone_definition("standard", "standard copy", Some(project))
            .unwrap();
        let scoped = agents.project_definitions(project, None).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].id, "standard copy");
        assert_eq!(scoped[0].project, Some(project));
        assert_eq!(agents.definitions().unwrap().len(), 1, "no second global");

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                disabled: true,
                ..scoped[0].clone()
            })
            .unwrap();
        assert!(agents.project_definitions(project, None).unwrap()[0].disabled);

        assert!(agents.delete_definition("standard", Some(project)).is_err());
        assert!(
            agents
                .delete_definition("../standard", Some(project))
                .is_err()
        );
        agents
            .delete_definition("standard copy", Some(project))
            .unwrap();
        assert!(
            agents
                .project_definitions(project, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(agents.definitions().unwrap().len(), 1, "the global stands");
    }

    /// A save lands in the scope the definition names and nowhere else, and what the form owns —
    /// the harness above all — always comes from the save, over whatever the stored record held.
    #[test]
    fn a_save_lands_in_its_scope_and_the_form_owns_the_harness() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let project = ProjectId::generate();

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                project: Some(project),
                prompt: Some("be brief".to_string()),
                ..a_definition("mine")
            })
            .unwrap();
        assert!(agents.definitions().unwrap().is_empty(), "not global");
        assert_eq!(agents.project_definitions(project, None).unwrap().len(), 1);

        let store = agents.project_definition_store(project);
        let mut record = store.profile("mine").unwrap().unwrap();
        record.extends = Some("base".to_string());
        store.save(&record).unwrap();

        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                project: Some(project),
                agent_type: "codex".to_string(),
                prompt: Some("be brief".to_string()),
                ..a_definition("mine")
            })
            .unwrap();
        let saved = store.profile("mine").unwrap().unwrap();
        assert_eq!(saved.harness.as_deref(), Some("codex"));
        assert_eq!(saved.defaults.prompt.as_deref(), Some("be brief"));
        assert_eq!(
            saved.extends.as_deref(),
            Some("base"),
            "kept: not a form field"
        );
        assert!(agents.definitions().unwrap().is_empty());
    }

    fn a_definition(id: &str) -> AgentDefinition {
        AgentDefinition {
            may_create_workspace: false,
            reach: Default::default(),
            delegates: Default::default(),
            token_budget: None,
            override_system_prompt: false,
            id: id.to_string(),
            description: None,
            agent_type: "claude-code".to_string(),
            account: None,
            model: None,
            mode: None,
            thinking: None,
            max_subagents: None,
            prompt: None,
            mcps: Vec::new(),
            skills: Vec::new(),
            mission_assistant: None,
            tags: Vec::new(),
            disabled: false,
            project: None,
            grants: Vec::new(),
            policies: Vec::new(),
            local: None,
        }
    }

    /// An id the library does not know converses no more than one it knows cannot. Refusing is
    /// the honest answer to both; `is_agent_type` is what tells the two refusals apart.
    #[test]
    fn an_unknown_harness_neither_converses_nor_takes_a_second_turn() {
        let agents = Agents::new(std::env::temp_dir().join("kubiq-test-agents"), false);

        assert!(!agents.converses("not-a-harness"));
        assert!(!agents.multi_turn("not-a-harness"));
        assert!(!agents.is_agent_type("not-a-harness"));
    }

    /// A bare name is one word, and a Windows path's backslashes are not escapes: both must
    /// come out exactly as typed for `resolve_bare` to tell "look this up on PATH" from
    /// "this already names a path".
    #[test]
    fn split_command_keeps_backslashes_and_splits_on_whitespace() {
        assert_eq!(split_command("claudex"), vec!["claudex"]);
        assert_eq!(split_command("/opt/bin/claude"), vec!["/opt/bin/claude"]);
        assert_eq!(
            split_command(r"C:\tools\claude.exe"),
            vec![r"C:\tools\claude.exe"]
        );
        assert_eq!(
            split_command("mise exec -- opencode"),
            vec!["mise", "exec", "--", "opencode"]
        );
    }

    /// Every agent type the library knows is offered, with an id the spawn path
    /// accepts — a list the menu could show but the coordinator would refuse is
    /// the failure this guards.
    #[test]
    fn every_offered_type_is_a_type_the_spawn_path_accepts() {
        let agents = Agents::new(PathBuf::from("/nowhere"), false);
        let types = agents.types();

        assert!(!types.is_empty(), "the library knows some harnesses");
        for offered in &types {
            assert!(
                agents.is_agent_type(&offered.id),
                "offered {} but the spawn path would refuse it",
                offered.id
            );
            assert!(!offered.label.is_empty());
        }
    }

    /// A name no harness answers to is refused, so an unknown agent type is an
    /// error about a choice rather than a failed process.
    #[test]
    fn an_unknown_name_is_not_an_agent_type() {
        let agents = Agents::new(PathBuf::from("/nowhere"), false);
        assert!(!agents.is_agent_type("not-a-harness"));
    }

    /// A run directory is named by the pane that owns it and sits under Kubiq's
    /// own root — which is what lets a close delete exactly one run's state.
    #[test]
    fn a_run_directory_is_named_by_its_pane() {
        let agents = Agents::new(PathBuf::from("/tmp/kubiq-root"), false);
        let pane = PaneId::generate();

        let dir = agents.run_dir(pane);

        assert!(dir.starts_with("/tmp/kubiq-root/runs"));
        assert!(dir.ends_with(pane.to_string()));
    }

    /// Composing a run writes the harness's configuration into that directory
    /// and answers with the launch, so a pane has something to spawn.
    #[test]
    fn composing_provisions_into_the_pane_s_own_directory() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let pane = PaneId::generate();

        let composed = agents
            .compose(
                pane,
                "claude-code",
                cwd.path(),
                Vec::new(),
                ConverseOptions::default(),
            )
            .expect("composing a claude-code run");

        assert_eq!(composed.dir, agents.run_dir(pane));
        assert!(composed.dir.exists());
        assert!(!composed.exec().unwrap().program.is_empty());
        assert!(!composed.is_confined(), "isolation was off");

        agents.retire(pane);
        assert!(!composed.dir.exists());
    }

    /// G92: a conversation is confined by the same setting a pane is. The argv the policy
    /// renders into is `confined_launch`'s job and is asserted where it can actually be
    /// rendered (`agent-manager`'s `tests/confined_bridge.rs`) — a sandbox cannot nest, and
    /// these tests may themselves be running inside one. What is Kubiq's own answer, and so
    /// what is asserted here, is that the structured face plans a policy at all.
    #[test]
    fn a_structured_run_is_confined_when_isolation_is_on() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), true);

        let composed = agents
            .compose_run(
                "agent-1",
                "claude-code",
                cwd.path(),
                Vec::new(),
                IoModes::Structured,
                ConverseOptions::default(),
            )
            .expect("composing a structured claude-code run");

        assert!(
            composed.is_confined(),
            "a conversation follows the isolation setting, same as a pane"
        );
    }

    /// A launch's extra folder, a definition's and a host-wide one all reach the confined run's
    /// read-write set, created when missing; one that cannot be created is dropped and the run
    /// still composes. The picked and default policies reach its layers.
    #[test]
    fn launch_and_definition_folders_and_policies_reach_the_confined_spec() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let data = tempfile::TempDir::new().unwrap();
        let at = |rel: &str| data.path().join(rel).to_str().unwrap().to_string();
        // A folder under a file: no `create_dir_all` makes that.
        std::fs::write(data.path().join("a-file"), "").unwrap();
        let mut agents = Agents::new(root.path(), true);
        agents.set_policy(
            AgentHome::default(),
            vec![Grant {
                path: at("host/wide"),
                write: true,
            }],
        );
        let layer = |name: &str| {
            let layer = toml::from_str(r#"paths = [{ path = "/tmp", access = "ro" }]"#).unwrap();
            agents
                .policy_store()
                .save(name, None, "", &layer)
                .expect("saving a policy");
        };
        layer("picked");
        layer("always");
        agents.policy_store().set_default("always", true).unwrap();
        agents
            .save_definition(AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                token_budget: None,
                override_system_prompt: false,
                grants: vec![Grant {
                    path: at("from-definition"),
                    write: true,
                }],
                ..a_definition("review")
            })
            .unwrap();

        let composed = agents
            .compose_run(
                "agent-1",
                "claude-code",
                cwd.path(),
                Vec::new(),
                IoModes::Structured,
                ConverseOptions {
                    definition: Some("review".to_string()),
                    extra_rw: vec![at("from-launch/deep"), at("a-file/under")],
                    policies: vec!["picked".to_string()],
                    ..Default::default()
                },
            )
            .expect("an uncreatable folder must not fail the run");
        let spec = &composed.confined.as_ref().expect("confined").spec;
        for want in [
            at("from-definition"),
            at("from-launch/deep"),
            at("host/wide"),
        ] {
            assert!(
                spec.add_dirs_rw.contains(&want),
                "{want} missing from {:?}",
                spec.add_dirs_rw
            );
            assert!(Path::new(&want).is_dir(), "{want} was created");
        }
        assert!(
            !spec.add_dirs_rw.contains(&at("a-file/under")),
            "an uncreatable folder is dropped: {:?}",
            spec.add_dirs_rw
        );
        for want in ["picked", "always"] {
            assert!(
                spec.profiles.iter().any(|name| name == want),
                "{want} missing from {:?}",
                spec.profiles
            );
        }

        // Exact lists: what the definition adds is not added, so a folder taken off stays off.
        let composed = agents
            .compose_run(
                "agent-2",
                "claude-code",
                cwd.path(),
                Vec::new(),
                IoModes::Structured,
                ConverseOptions {
                    definition: Some("review".to_string()),
                    extra_rw: vec![at("from-launch/deep")],
                    exact: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let spec = &composed.confined.as_ref().expect("confined").spec;
        assert!(spec.add_dirs_rw.contains(&at("from-launch/deep")));
        assert!(
            !spec.add_dirs_rw.contains(&at("from-definition")),
            "{:?}",
            spec.add_dirs_rw
        );
        assert!(
            spec.profiles.iter().any(|name| name == "always"),
            "a default policy is not the definition's: it stays"
        );
    }

    /// P6: every confined run keeps the real home, whether its conversation named a definition
    /// or not. A home of its own would aim each toolchain layer's `~/.cargo`-shaped grant at
    /// an empty directory, so an agent could hold `cargo` in its `PATH` and still not build;
    /// what stays per-run is the configuration dir, not the home. The rendered policy's home
    /// path is the proof, and rendering one spawns nothing.
    #[test]
    fn every_confined_run_keeps_the_real_home() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        given_an_account(root.path(), "work.setup", "work");
        let agents = Agents::new(root.path(), true);

        let compose = |definition: Option<String>| {
            agents
                .compose_run(
                    "agent-1",
                    "claude-code",
                    cwd.path(),
                    Vec::new(),
                    IoModes::Structured,
                    ConverseOptions {
                        definition,
                        ..Default::default()
                    },
                )
                .expect("composing a structured claude-code run")
        };

        let real_home = isolate::real_home();

        for definition in [Some("work.setup".to_string()), None] {
            let composed = compose(definition.clone());
            let home = isolate::describe(composed.confined.as_ref().unwrap())
                .unwrap()
                .home_path;
            assert_eq!(
                home,
                real_home,
                "a {} run keeps the real home, not {}",
                if definition.is_some() {
                    "defined"
                } else {
                    "an ad-hoc"
                },
                home.display()
            );
        }
    }

    /// Write a definition naming an account, and the account's record, under a Kubiq config root.
    fn given_an_account(root: &Path, definition: &str, account: &str) {
        std::fs::create_dir_all(root.join("accounts")).unwrap();
        std::fs::write(
            root.join("accounts").join(format!("{account}.toml")),
            format!("id = \"{account}\"\n"),
        )
        .unwrap();

        let dir = root.join(DEFINITIONS_DIR).join(definition);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("profile.toml"),
            format!("harness = \"claude-code\"\naccount = \"{account}\"\n"),
        )
        .unwrap();
    }

    /// `D194`: a definition named `default` — the one a bare start resolves — names an account,
    /// and the run goes to **that account's** home, with the run directory as its scratch beside
    /// it. Retiring the run takes the scratch and never the home, which outlives every run.
    #[test]
    fn a_run_goes_to_the_home_of_the_account_it_resolved() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        given_an_account(root.path(), "default", "work");

        let agents = Agents::new(root.path(), false);
        let pane = PaneId::generate();
        let composed = agents
            .compose(
                pane,
                "claude-code",
                cwd.path(),
                Vec::new(),
                ConverseOptions::default(),
            )
            .expect("composing a claude-code run against the default definition");

        let home = agents.home_store().home("work", "claude-code").unwrap();
        assert_eq!(composed.account(), Some("work"));
        assert_eq!(
            composed.dir,
            agents.run_dir(pane),
            "the scratch is the pane's own"
        );
        assert!(home.is_dir(), "the home was prepared");
        let meta = session::load(&agents.sessions_dir(), &pane.to_string()).unwrap();
        assert_eq!(
            meta.config,
            Some(ConfigStrategy::Home {
                home: home.clone(),
                scratch: agents.run_dir(pane),
            })
        );

        agents.retire(pane);
        assert!(!composed.dir.exists());
        assert!(home.is_dir(), "retiring never reaches the home");
    }

    /// A run that resolves no account runs from the user's own config in place, and says so in
    /// its record — nothing of the user's is written, and no home is made for a nameless run.
    #[test]
    fn no_account_runs_on_the_user_s_own_config() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let agent = AgentId::generate();

        let composed = agents
            .compose_run(
                &agent.to_string(),
                "claude-code",
                cwd.path(),
                Vec::new(),
                IoModes::Structured,
                ConverseOptions::default(),
            )
            .expect("composing a claude-code run with no definition");

        assert_eq!(composed.dir, agents.agent_dir(agent));
        let meta = session::load(&agents.sessions_dir(), &agent.to_string()).unwrap();
        assert_eq!(
            meta.config,
            Some(ConfigStrategy::Native {
                scratch: agents.agent_dir(agent),
            })
        );
        agents.retire_agent(agent);
    }

    /// Which strategy a run gets (`D194`): the account's home, the user's own config with no
    /// account or a name no home can be keyed by, and the run directory only for a harness that
    /// cannot share a home — never for a built-in one.
    #[test]
    fn run_config_picks_the_home_native_or_the_run_directory() {
        let root = tempfile::TempDir::new().unwrap();
        let homes = HomeStore::new(root.path().join("harness-homes"));
        let scratch = root.path().join("runs").join("key");
        // Every built-in harness shares a home, so the one that does not is a stand-in.
        struct Unshared;
        impl harness::Harness for Unshared {
            fn id(&self) -> agent_manager::spec::HarnessId {
                "unshared".to_string()
            }
            fn display_name(&self) -> &str {
                "unshared"
            }
            fn command(&self) -> &str {
                "unshared"
            }
            fn aliases(&self) -> &[&str] {
                &[]
            }
            fn io_support(&self) -> harness::IoSupport {
                harness::IoSupport::default()
            }
            fn provision(
                &self,
                _spec: &agent_manager::spec::RunSpec,
                _dir: &Path,
            ) -> Result<Launch> {
                bail!("not launched in this test")
            }
        }
        let claude = harness::resolve("claude-code").unwrap();
        let unshared = Unshared;
        let pick = |harness: &dyn harness::Harness, account: Option<&str>| {
            run_config(harness, account, &homes, scratch.clone())
        };
        let home = ConfigStrategy::Home {
            home: homes.home("work", "claude-code").unwrap(),
            scratch: scratch.clone(),
        };
        let native = ConfigStrategy::Native {
            scratch: scratch.clone(),
        };

        assert_eq!(pick(claude.as_ref(), Some("work")), home);
        assert_eq!(pick(claude.as_ref(), None), native);
        // A name that could escape the homes root keys no home, so the run falls back to the
        // user's own config rather than to a path built out of it.
        assert_eq!(pick(claude.as_ref(), Some("../elsewhere")), native);
        let fixed = ConfigStrategy::Fixed(scratch.clone());
        assert_eq!(pick(&unshared, Some("work")), fixed);
        assert_eq!(pick(&unshared, None), fixed);
        for harness in harness::all() {
            for account in [None, Some("work")] {
                assert!(
                    matches!(
                        pick(harness.as_ref(), account),
                        ConfigStrategy::Home { .. } | ConfigStrategy::Native { .. }
                    ),
                    "{} with account {account:?} took the per-run dir",
                    harness.id()
                );
            }
        }
    }

    /// A confined run takes the same strategy an unconfined one does (`D194`), and its policy is
    /// granted the home it runs from read-write: the account's with one, the harness's own
    /// default config with none.
    #[test]
    fn a_confined_run_is_granted_the_home_it_runs_from() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut agents = Agents::new(root.path(), false);
        agents.set_isolate(true);
        let granted = |composed: &Composed, path: &Path| {
            composed
                .confined
                .as_ref()
                .expect("a confined run has a policy")
                .spec
                .add_dirs_rw
                .contains(&path.display().to_string())
        };

        let pane = PaneId::generate();
        let composed = agents
            .compose(
                pane,
                "claude-code",
                cwd.path(),
                Vec::new(),
                ConverseOptions::default(),
            )
            .expect("composing a confined claude-code run with no definition");
        let meta = session::load(&agents.sessions_dir(), &pane.to_string()).unwrap();
        assert_eq!(
            meta.config,
            Some(ConfigStrategy::Native {
                scratch: agents.run_dir(pane),
            })
        );
        let claude = harness::resolve("claude-code").unwrap();
        assert!(!claude.default_homes().is_empty());
        for home in claude.default_homes() {
            assert!(granted(&composed, &home), "{} not granted", home.display());
        }
        agents.retire(pane);

        given_an_account(root.path(), "default", "work");
        let pane = PaneId::generate();
        let composed = agents
            .compose(
                pane,
                "claude-code",
                cwd.path(),
                Vec::new(),
                ConverseOptions::default(),
            )
            .expect("composing a confined claude-code run against the default definition");
        let home = agents.home_store().home("work", "claude-code").unwrap();
        let meta = session::load(&agents.sessions_dir(), &pane.to_string()).unwrap();
        assert_eq!(
            meta.config,
            Some(ConfigStrategy::Home {
                home: home.clone(),
                scratch: agents.run_dir(pane),
            })
        );
        assert!(granted(&composed, &home), "the account's home");
        agents.retire(pane);
    }

    /// Archiving a run from a shared home takes this run's one session out of it — the
    /// transcript and its companion directory — and none of the other runs' beside it.
    #[test]
    fn archiving_a_home_run_takes_only_its_own_session() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let agent = AgentId::generate();
        let key = agent.to_string();
        let dir = given_a_run(&agents, &key, "claude-code");
        let home = root.path().join("home");
        let project = home.join("projects").join("-tmp");
        std::fs::create_dir_all(project.join("mine").join("subagents")).unwrap();
        std::fs::write(project.join("mine.jsonl"), "mine").unwrap();
        std::fs::write(project.join("mine/subagents/a.jsonl"), "sub").unwrap();
        std::fs::write(project.join("theirs.jsonl"), "theirs").unwrap();
        let mut meta = session::load(&agents.sessions_dir(), &key).unwrap();
        meta.config = Some(ConfigStrategy::Home {
            home: home.clone(),
            scratch: dir,
        });
        session::save(&agents.sessions_dir(), &meta).unwrap();

        // No session named yet: nothing is taken.
        archive(&agents.root, &key);
        let archived = agents.sessions_dir().join(&key).join("harness");
        assert!(!archived.exists());

        agents.remember_session(agent, "mine");
        archive(&agents.root, &key);

        let mut names: Vec<String> = std::fs::read_dir(&archived)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["mine".to_string(), "mine.jsonl".to_string()]);
        assert!(archived.join("mine/subagents/a.jsonl").is_file());
        assert!(home.join("projects/-tmp/theirs.jsonl").is_file());
    }

    /// Signing an account in prepares **its** home and runs the harness's own login into it —
    /// nothing captured. The account need not exist first: it is the sign-in that makes one, so
    /// a name with no record is prepared and no record is written until the login exits cleanly.
    /// An unknown harness and a name no home can be keyed by are both refused.
    #[test]
    fn an_account_sign_in_prepares_its_home_and_logs_into_it() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        let pending = agents
            .begin_home_login("claude-code", "work")
            .expect("a sign-in into the account's home");

        let home = agents.home_store().home("work", "claude-code").unwrap();
        assert_eq!(pending.home(), home);
        assert!(home.is_dir(), "prepare_home made the home");
        assert_eq!(pending.account, "work");
        assert!(
            pending
                .launch()
                .env
                .iter()
                .any(|(_, value)| value == &home.display().to_string()),
            "the login is pointed at the home"
        );
        assert!(agents.begin_home_login("no-such-harness", "work").is_err());
        for bad in ["  ", "..", "a/b"] {
            assert!(
                agents.begin_home_login("claude-code", bad).is_err(),
                "accepted {bad:?} as an account name"
            );
        }
        assert!(
            agents.accounts().unwrap().is_empty(),
            "a sign-in that has not finished records nothing"
        );
    }

    /// The default entry signs in and out on the user's own config: neither launch names a home of
    /// Kubiq's, and a harness with no sign-out command says so.
    #[test]
    fn the_default_entry_signs_in_and_out_on_the_users_own_config() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        let pending = agents.begin_home_login("claude-code", "").unwrap();
        assert!(
            pending
                .launch()
                .env
                .iter()
                .all(|(name, _)| name != "CLAUDE_CONFIG_DIR")
        );
        agents.record_sign_in("claude-code", "").unwrap();
        assert!(agents.accounts().unwrap().is_empty(), "it is no account");

        assert!(agents.native_logout("claude-code").is_ok());
        assert!(agents.native_logout("grok").is_err());
    }

    /// A clean sign-in is the one thing that makes an account, and the homes are what say which
    /// harnesses it is signed in to. Signing one harness out shortens that list and leaves the
    /// account — and its other harnesses — alone; deleting the account takes every home with it.
    #[test]
    fn a_recorded_account_lists_the_harnesses_its_homes_hold() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let claude = harness::resolve("claude-code").unwrap();

        agents.record_account("work").unwrap();
        let listed = agents.accounts().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "work");
        assert!(
            listed[0].logged_in.is_empty(),
            "a recorded account with no login yet is signed in nowhere"
        );

        // What the harness itself calls its login, written where a real one would land.
        let home = agents.home_store().home("work", "claude-code").unwrap();
        let login = home.join(claude.login_files().first().expect("a login file"));
        std::fs::create_dir_all(login.parent().unwrap()).unwrap();
        std::fs::write(&login, b"{}").unwrap();
        assert_eq!(agents.accounts().unwrap()[0].logged_in, ["claude-code"]);

        // Recording twice never overwrites what is there.
        agents.record_account("work").unwrap();
        assert_eq!(agents.accounts().unwrap().len(), 1);

        agents.sign_out("claude-code", "work").unwrap();
        let listed = agents.accounts().unwrap();
        assert!(listed[0].logged_in.is_empty());
        assert_eq!(listed[0].harnesses, ["claude-code"], "the entry stays");
        assert!(!login.exists());

        agents.delete_harness("claude-code", "work").unwrap();
        assert!(agents.accounts().unwrap().is_empty());
        assert!(!home.exists());
    }

    /// The macOS case, and the one that made a finished sign-in read as nothing: Claude Code
    /// keeps its login in the Keychain, so the home holds no credential file for anything to
    /// find. A recorded sign-in is what the account is listed by, and `Check` says `Unknown` —
    /// signed in, expiry out of reach — rather than `Missing`.
    #[test]
    fn a_sign_in_that_left_no_file_still_lists_and_checks_as_signed_in() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());

        assert!(matches!(
            agents.check_login("claude-code", "work", 0),
            LoginStatus::Missing
        ));

        agents.record_sign_in("claude-code", "work").unwrap();

        let home = agents.home_store().home("work", "claude-code").unwrap();
        assert!(!home.join(".credentials.json").exists(), "nothing captured");
        assert_eq!(agents.accounts().unwrap()[0].logged_in, ["claude-code"]);
        assert!(matches!(
            agents.check_login("claude-code", "work", 0),
            LoginStatus::Unknown
        ));

        agents.sign_out("claude-code", "work").unwrap();
        assert!(agents.accounts().unwrap()[0].logged_in.is_empty());
        assert!(matches!(
            agents.check_login("claude-code", "work", 0),
            LoginStatus::Missing
        ));
    }

    /// An account can run a harness on a key it names, with no sign-in. A rename or a delete of its
    /// one signed-in entry leaves the key and the other homes, and a home in use is not a free name.
    #[test]
    fn an_account_that_names_a_key_outlives_its_entries() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let homes = agents.home_store();
        let gateway = Account {
            id: "work".to_string(),
            api_key_env: Some("WORK_KEY".to_string()),
            ..Default::default()
        };
        agents.account_store().save(&gateway).unwrap();
        let sessions = homes.home("work", "opencode").unwrap().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        agents.record_sign_in("claude-code", "work").unwrap();

        agents
            .rename_harness("claude-code", "work", "day-job")
            .unwrap();
        assert_eq!(
            agents.account_store().account("work").unwrap(),
            Some(gateway)
        );
        assert!(sessions.is_dir());

        agents.record_sign_in("opencode", "home").unwrap();
        assert!(agents.rename_harness("opencode", "home", "work").is_err());
        assert!(sessions.is_dir(), "a refused name keeps its home");

        // With no key, a home of another harness is enough to keep the record.
        agents.record_sign_in("codex", "bare").unwrap();
        std::fs::create_dir_all(homes.home("bare", "opencode").unwrap()).unwrap();
        agents.delete_harness("codex", "bare").unwrap();
        assert!(agents.account_store().account("bare").unwrap().is_some());
        agents.delete_harness("opencode", "bare").unwrap();
        assert!(agents.account_store().account("bare").unwrap().is_none());
    }

    /// A definition can take its harness or its account from a parent, and a rename reads both.
    #[test]
    fn a_rename_follows_definitions_through_extends() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        for (id, extends, harness, account) in [
            ("base", None, Some("claude-code"), None),
            ("child", Some("base"), None, Some("work")),
            ("heir", Some("child"), None, None),
            ("other", Some("child"), Some("codex"), None),
        ] {
            agents
                .definition_store()
                .save(&DefinitionRecord {
                    id: id.to_string(),
                    extends: extends.map(str::to_string),
                    harness: harness.map(str::to_string),
                    account: account.map(str::to_string),
                    ..Default::default()
                })
                .unwrap();
        }
        agents.retarget_account(None, "claude-code", "work", "day-job");

        let store = agents.definition_store();
        let runs_as = |id: &str| flattened(&store, id).unwrap().account;
        assert_eq!(runs_as("base"), None);
        assert_eq!(runs_as("child").as_deref(), Some("day-job"));
        assert_eq!(runs_as("heir").as_deref(), Some("day-job"));
        assert_eq!(store.profile("heir").unwrap().unwrap().account, None);
        assert_eq!(runs_as("other").as_deref(), Some("work"), "another entry");
    }

    /// A rename moves one entry with its login, and the definitions that run on it follow. The
    /// other harnesses of the same name stay. A delete takes the entry, and the record goes with
    /// the last one. A home with nothing in it is `Missing` rather than an error.
    #[test]
    fn renaming_an_entry_moves_its_home_alone_and_deleting_takes_it() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        let claude = harness::resolve("claude-code").unwrap();
        let login_file = claude.login_files().first().expect("a login file").clone();

        agents.record_account("work").unwrap();
        agents.record_sign_in("codex", "work").unwrap();
        let home = agents.home_store().home("work", "claude-code").unwrap();
        std::fs::create_dir_all(home.join(&login_file).parent().unwrap()).unwrap();
        std::fs::write(home.join(&login_file), b"{}").unwrap();
        for (id, harness) in [("mine", "claude-code"), ("other", "codex")] {
            agents
                .definition_store()
                .save(&DefinitionRecord {
                    id: id.to_string(),
                    harness: Some(harness.to_string()),
                    account: Some("work".to_string()),
                    ..Default::default()
                })
                .unwrap();
        }

        assert_eq!(
            agents.check_login("claude-code", "nobody", 0),
            LoginStatus::Missing
        );
        assert_eq!(
            agents.check_login("no-such-harness", "work", 0),
            LoginStatus::Missing
        );
        // A login stating no expiry is stored but cannot say whether it still works.
        assert_eq!(
            agents.check_login("claude-code", "work", 0),
            LoginStatus::Unknown
        );

        assert!(agents.rename_harness("claude-code", "work", "a/b").is_err());
        agents
            .rename_harness("claude-code", "work", "day-job")
            .unwrap();
        let moved = agents.home_store().home("day-job", "claude-code").unwrap();
        assert!(moved.join(&login_file).is_file(), "the login moved too");
        assert!(!home.exists());
        let listed: Vec<_> = agents
            .accounts()
            .unwrap()
            .into_iter()
            .map(|it| (it.id, it.harnesses))
            .collect();
        assert_eq!(
            listed,
            [
                ("day-job".to_string(), vec!["claude-code".to_string()]),
                ("work".to_string(), vec!["codex".to_string()]),
            ]
        );
        let account_of = |id: &str| {
            let record = agents.definition_store().profile(id).unwrap().unwrap();
            record.account.unwrap()
        };
        assert_eq!(account_of("mine"), "day-job");
        assert_eq!(account_of("other"), "work");

        agents.record_sign_in("codex", "home").unwrap();
        assert!(
            agents.rename_harness("codex", "work", "home").is_err(),
            "a taken name is refused"
        );

        agents.delete_harness("claude-code", "day-job").unwrap();
        assert!(!moved.exists());
        assert!(
            agents
                .accounts()
                .unwrap()
                .iter()
                .all(|it| it.id != "day-job")
        );
    }

    /// An account id nothing answers to used to fail the whole compose. It now degrades like
    /// every other stale definition reference (T-73): the run still starts, with no account
    /// resolved, and the dropped id is named on `Composed::problems` for the caller to surface —
    /// a typo in one line of a definition must not be the reason nothing launches.
    #[test]
    fn an_unknown_account_degrades_rather_than_refusing_the_run() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let dir = root.path().join(DEFINITIONS_DIR).join("default");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("profile.toml"),
            "harness = \"claude-code\"\naccount = \"nope\"\n",
        )
        .unwrap();

        let agents = Agents::new(root.path(), false);
        let composed = agents
            .compose(
                PaneId::generate(),
                "claude-code",
                cwd.path(),
                Vec::new(),
                ConverseOptions::default(),
            )
            .expect("an unknown account degrades rather than refusing the run");

        assert!(composed.account().is_none());
        assert_eq!(composed.problems.len(), 1);
        assert!(
            composed.problems[0].contains("nope"),
            "the problem names the account that is missing: {}",
            composed.problems[0]
        );
    }

    /// No definition at all resolves exactly as it did before this seam existed, which is what
    /// keeps a machine that has never configured an account working.
    #[test]
    fn no_definition_composes_a_run_with_no_account() {
        let root = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let pane = PaneId::generate();

        let composed = agents
            .compose(
                pane,
                "claude-code",
                cwd.path(),
                Vec::new(),
                ConverseOptions::default(),
            )
            .expect("composing with no definitions root at all");

        assert_eq!(composed.account(), None);
        agents.retire(pane);
    }

    /// `HostSettings::figures` off leaves the figure server out, even for a run that names it.
    #[test]
    fn the_figure_server_is_injected_unless_the_setting_is_off() {
        fn names(dir: &Path, text: &str) -> bool {
            std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    names(&path, text)
                } else {
                    std::fs::read_to_string(&path).is_ok_and(|read| read.contains(text))
                }
            })
        }
        let cwd = tempfile::TempDir::new().unwrap();
        for on in [true, false] {
            let root = tempfile::TempDir::new().unwrap();
            let mut agents = with_a_harness(root.path());
            agents.set_mcp("http://127.0.0.1:1".to_string(), Default::default());
            agents.set_figures(on);
            let options = ConverseOptions {
                mcps: vec![crate::mcp::catalogue::KUBIQ_FIGURE.to_string()],
                ..Default::default()
            };
            agents
                .compose(
                    PaneId::generate(),
                    "claude-code",
                    cwd.path(),
                    Vec::new(),
                    options,
                )
                .unwrap();
            assert!(names(root.path(), "/kubiq-nav"), "the others stay");
            assert_eq!(names(root.path(), "/kubiq-figure"), on);
        }
    }

    /// The token is in the environment only of a run whose definition names the server (`D333`).
    #[test]
    fn a_run_calls_its_tools_from_a_shell_only_when_its_definition_says_so() {
        use crate::mcp::{catalogue::KUBIQ_CLI, cli};
        let cwd = tempfile::TempDir::new().unwrap();
        let root = tempfile::TempDir::new().unwrap();
        let mut agents = with_a_harness(root.path());
        agents.set_mcp("http://127.0.0.1:1".to_string(), Default::default());
        let run = |mcps: Vec<String>| {
            let key = AgentId::generate().to_string();
            let options = ConverseOptions {
                mcps,
                ..Default::default()
            };
            let io = IoModes::Structured;
            let composed = agents
                .compose_run(&key, "claude-code", cwd.path(), Vec::new(), io, options)
                .unwrap();
            let launch = composed.provisioned.launch;
            assert!(cli::VARS.iter().all(|var| launch.env_remove.iter().any(|it| it == var)));
            let env: BTreeMap<String, String> = launch.env.into_iter().collect();
            (key, env)
        };
        let (_, without) = run(Vec::new());
        assert!(!without.keys().any(|name| name.starts_with("KUBIQ_CLI")));
        let (key, with) = run(vec![KUBIQ_CLI.to_string()]);
        assert_eq!(with[cli::URL_VAR], format!("http://127.0.0.1:1/mcps/{key}"));
        assert_eq!(with[cli::AUTH_VAR], agents.mcp_agents.token(&key));
        let servers: Vec<&str> = with[cli::SERVERS_VAR].split(',').collect();
        assert!(servers.contains(&"kubiq-nav") && !servers.contains(&KUBIQ_CLI));
    }

    /// The canvas server needs its setting and a transcript. Its page server goes to nobody but the
    /// agent of a canvas, which has nothing else.
    #[test]
    fn the_canvas_servers_go_only_where_they_belong() {
        use crate::mcp::catalogue::{KUBIQ_CANVAS, KUBIQ_CANVAS_PAGE};
        let cwd = tempfile::TempDir::new().unwrap();
        let root = tempfile::TempDir::new().unwrap();
        let mut agents = with_a_harness(root.path());
        agents.set_mcp("http://127.0.0.1:1".to_string(), Default::default());
        let config = |agents: &Agents, io, only| {
            let composed = agents.compose_run(
                &AgentId::generate().to_string(),
                "claude-code",
                cwd.path(),
                Vec::new(),
                io,
                ConverseOptions {
                    mcps: vec![KUBIQ_CANVAS.to_string(), KUBIQ_CANVAS_PAGE.to_string()],
                    only,
                    ..Default::default()
                },
            )?;
            let files = std::fs::read_dir(&composed.dir).unwrap().flatten();
            let text = files
                .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                .collect::<String>();
            Ok::<_, anyhow::Error>(text + &composed.provisioned.launch.args.join("\n"))
        };
        let page = format!("/{KUBIQ_CANVAS_PAGE}");
        let has_main = |text: &str| text.replace(&page, "").contains("/kubiq-canvas");
        for on in [false, true] {
            agents.set_canvas(on);
            let chat = config(&agents, IoModes::Structured, None).unwrap();
            assert!(chat.contains("/kubiq-nav"), "the others stay");
            assert_eq!(has_main(&chat), on);
            assert!(!chat.contains(&page));
            let own = config(&agents, IoModes::Structured, Some(KUBIQ_CANVAS_PAGE));
            assert_eq!(own.is_ok(), on);
            if let Ok(own) = own {
                assert!(own.contains(&page), "{own}");
                assert!(!has_main(&own) && !own.contains("/kubiq-nav"), "{own}");
            }
        }
        let pane = config(&agents, IoModes::Passthrough, None).unwrap();
        assert!(!has_main(&pane) && !pane.contains(&page), "{pane}");
    }

    /// An illustrator keeps the picks and loses the rest: no tool, no server but the figures', and
    /// nothing of the definition it was picked from.
    #[test]
    fn an_illustrator_run_has_the_figure_tool_and_nothing_else() {
        let root = tempfile::TempDir::new().unwrap();
        let mut agents = with_a_harness(root.path());
        agents
            .save_definition(AgentDefinition {
                model: Some("a-big-model".to_string()),
                mcps: vec!["kubiq-nav".to_string()],
                ..a_definition("rich")
            })
            .unwrap();
        let cwd = agents.illustrator_cwd().unwrap();
        let compose = |agents: &Agents, model: Option<&str>, agent_type: &str| {
            agents.compose_run(
                &AgentId::generate().to_string(),
                agent_type,
                &cwd,
                Vec::new(),
                IoModes::Structured,
                ConverseOptions {
                    model: model.map(str::to_string),
                    definition: Some("rich".to_string()),
                    only: Some(crate::mcp::catalogue::KUBIQ_FIGURE),
                    ..Default::default()
                },
            )
        };
        assert!(
            compose(&agents, None, "claude-code").is_err(),
            "no listener"
        );
        agents.set_mcp("http://127.0.0.1:1".to_string(), Default::default());
        for model in [None, Some("a-small-model")] {
            let composed = compose(&agents, model, "claude-code").unwrap();
            let argv = &composed.provisioned.launch.args;
            assert!(argv.windows(2).any(|w| w == ["--tools", ""]), "{argv:?}");
            let args = argv.join("\n");
            assert!(!args.contains("a-big-model"), "the picks are exact: {args}");
            assert_eq!(args.contains("a-small-model"), model.is_some());
            let config = std::fs::read_dir(&composed.dir)
                .unwrap()
                .flatten()
                .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                .collect::<String>()
                + &args;
            assert!(config.contains("/kubiq-figure"));
            assert!(!config.contains("/kubiq-nav"));
            assert!(!config.contains("bypassPermissions"), "{config}");
        }
        // Isolation bypasses the prompts of a normal run, and of an illustrator it does not.
        agents.isolate = true;
        let argv = |only| {
            agents
                .compose_run(
                    &AgentId::generate().to_string(),
                    "claude-code",
                    &cwd,
                    Vec::new(),
                    IoModes::Structured,
                    ConverseOptions {
                        only,
                        ..Default::default()
                    },
                )
                .unwrap()
                .provisioned
                .launch
                .args
                .join("\n")
        };
        assert!(argv(None).contains("bypassPermissions"));
        let only = Some(crate::mcp::catalogue::KUBIQ_FIGURE);
        assert!(!argv(only).contains("bypassPermissions"));
        agents.isolate = false;
        // A harness that keeps its tools is refused, never run with them.
        assert!(compose(&agents, None, "codex").is_err());
        assert!(agents.can_illustrate("claude-code").is_ok());
        let refused = agents.can_illustrate("codex").unwrap_err().to_string();
        assert!(refused.contains("\"illustrator\""), "{refused}");

        agents.set_figures(false);
        assert!(compose(&agents, None, "claude-code").is_err());
    }

    /// The interface does not carry the fast model yet, so a save must not drop it.
    #[test]
    fn a_save_keeps_the_fast_model_of_a_definition() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = with_a_harness(root.path());
        agents.save_definition(a_definition("one")).unwrap();
        let store = agents.definition_store();
        let mut record = store.profile("one").unwrap().unwrap();
        record.fast_model = Some("quick".to_string());
        store.save(&record).unwrap();
        agents.save_definition(a_definition("one")).unwrap();
        let kept = agents.definition_record("one", None).unwrap();
        assert_eq!(kept.fast_model.as_deref(), Some("quick"));
    }

    /// An account referencing an environment variable is listed by its id.
    #[test]
    fn an_account_is_listed_by_its_id() {
        let root = tempfile::TempDir::new().unwrap();
        let accounts_root = root.path().join("accounts");
        std::fs::create_dir_all(&accounts_root).unwrap();
        std::fs::write(
            accounts_root.join("byenv.toml"),
            "id = \"byenv\"\napi_key_env = \"ANTHROPIC_API_KEY\"\n",
        )
        .unwrap();

        let accounts = Agents::new(root.path(), false)
            .accounts()
            .expect("listing accounts");

        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "byenv");
        assert!(
            accounts[0].logged_in.is_empty(),
            "no home, so no harness is signed in"
        );
    }

    /// The sweep clears what a previous process left in the runs directory, and
    /// tolerates there being nothing there at all.
    #[test]
    fn the_sweep_clears_stale_runs_and_tolerates_none() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);

        agents.sweep();

        let stale = root.path().join("runs").join("01ABCDEF");
        std::fs::create_dir_all(stale.join("inside")).unwrap();
        agents.sweep();

        assert!(!stale.exists());
    }

    /// A run directory as a crashed or parked process leaves one: the session
    /// record the storage paths read, and one file standing in for the harness's
    /// own session store.
    fn given_a_run(agents: &Agents, key: &str, harness_id: &str) -> PathBuf {
        let dir = agents.run_dir_for(key);
        std::fs::create_dir_all(dir.join("projects")).unwrap();
        std::fs::write(dir.join("projects").join("store.jsonl"), "a turn").unwrap();

        let mut meta = session::SessionMeta::new(
            harness_id.to_string(),
            PathBuf::from("/tmp"),
            vec!["true".to_string()],
            None,
            "structured".to_string(),
            dir.clone(),
        );
        meta.id = key.to_string();
        session::save(&agents.sessions_dir(), &meta).unwrap();
        dir
    }

    /// Parking keeps the harness's session store — that is the whole point.
    #[test]
    fn parking_keeps_the_store() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let agent = AgentId::generate();
        let dir = given_a_run(&agents, &agent.to_string(), "claude-code");

        agents.park_agent(agent);

        assert!(dir.join("projects").join("store.jsonl").exists());
    }

    /// Retiring is unchanged: the directory goes.
    #[test]
    fn retiring_an_agent_still_removes_the_directory() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let agent = AgentId::generate();
        let dir = given_a_run(&agents, &agent.to_string(), "claude-code");

        agents.retire_agent(agent);

        assert!(!dir.exists());
    }

    /// A fork copies the store, so the second agent resumes the first's
    /// conversation.
    #[test]
    fn forking_copies_the_store() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let from = AgentId::generate();
        let to = AgentId::generate();
        given_a_run(&agents, &from.to_string(), "claude-code");

        agents
            .fork_run(from, to)
            .expect("forking a claude-code run");

        let forked = agents.agent_dir(to);
        assert_eq!(
            std::fs::read_to_string(forked.join("projects").join("store.jsonl")).unwrap(),
            "a turn"
        );
    }

    /// grok has no config lever, so its sessions land in the real home
    /// whatever the run directory holds — a fork there would share one store,
    /// and is refused rather than quietly doing nothing.
    #[test]
    fn forking_a_harness_with_no_lever_is_refused() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let from = AgentId::generate();
        given_a_run(&agents, &from.to_string(), "grok");

        assert!(!agents.forkable("grok"));
        assert!(agents.forkable("claude-code"));
        assert!(agents.fork_run(from, AgentId::generate()).is_err());
    }

    /// The sweep spares a persistent conversation's directory — that is where
    /// its harness's session store lives.
    #[test]
    fn the_sweep_parks_a_persistent_run_and_deletes_the_rest() {
        let root = tempfile::TempDir::new().unwrap();
        let agents = Agents::new(root.path(), false);
        let kept = given_a_run(&agents, "agent-kept", "claude-code");
        let gone = given_a_run(&agents, "agent-gone", "claude-code");
        std::fs::write(
            agents
                .sessions_dir()
                .join("agent-kept")
                .join("conversation.json"),
            r#"{"persistent": true}"#,
        )
        .unwrap();

        agents.sweep();

        assert!(kept.join("projects").join("store.jsonl").exists());
        assert!(!gone.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_custom_command_that_does_not_run_says_why() {
        assert_eq!(command_problem("true"), None);
        assert_eq!(
            command_problem("kubiq-no-such-binary").as_deref(),
            Some("Command `kubiq-no-such-binary` failed: not found on PATH")
        );
        let problem = command_problem("sh -c 'echo no node >&2; exit 3'").unwrap();
        assert!(problem.ends_with("exit status: 3: no node"), "{problem}");
    }
}
