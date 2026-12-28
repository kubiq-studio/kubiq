//! Runbooks: the host half. The engine and its worker are `kubiq-runbook`; this module owns where a
//! runbook's evidence lives (resolved through [`ProjectData`], never composed), the one thread the
//! window's requests are served on, the bus adapter the worker reports through, and the
//! [`Registry`] of providers an edition fills.
//!
//! **A provider is the seam an edition's templating and history go through** (`Provider`, a host
//! service like `tasksrc` and `runners`): it binds a document's parameters, may lock it, is told
//! every record the worker appends, and offers actions the viewer draws as buttons. The base
//! registers none, so a runbook here is a scratch run: its literal defaults, its own evidence.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use std::collections::{BTreeMap, HashMap};

use kubiq_proto::bus::{Mailbox, Voice};
use kubiq_proto::ids::{ProjectId, SshProfileId};
use kubiq_proto::messages::Message;
use kubiq_proto::runbook::{RunbookEvent, RunbookRequest, RunbookSettings};
use kubiq_proto::settings::{SshAuth, SshProfile};
use kubiq_proto::work::AgentId;
use serde::{Deserialize, Serialize};

use crate::store::project_dir::ProjectData;

pub use kubiq_runbook as engine;
pub use kubiq_runbook::service::{DocRef, Event, Limits, Provider, Resolver, Route, Service};

/// This machine's settings of one runbook, as `settings.json` beside its evidence holds them. Not
/// in the document, so a binding never travels with the file through git.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSettings {
    /// The SSH profile each connection of the front matter is bound to.
    #[serde(default)]
    pub connections: BTreeMap<String, SshProfileId>,
}

impl LocalSettings {
    fn path(doc: &DocRef) -> PathBuf {
        doc.data.join("settings.json")
    }

    /// The settings of `doc`. No file is no binding; a file that cannot be read is an `Err`.
    pub fn read(doc: &DocRef) -> Result<Self, String> {
        match std::fs::read(Self::path(doc)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("the runbook settings cannot be read: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("the runbook settings cannot be read: {error}")),
        }
    }

    pub fn write(&self, doc: &DocRef) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        std::fs::create_dir_all(&doc.data)
            .and_then(|()| crate::atomic::write_atomic(&Self::path(doc), &bytes))
            .map_err(|error| format!("the runbook settings cannot be written: {error}"))
    }
}

/// Where a runbook's secret values are kept: the platform keychain, through the connector family's
/// store (`connectors::store::runbook_key`). A trait so the lean host, which has no keychain,
/// builds without it.
pub trait SecretValues: Send + Sync {
    /// Every value filed for the item `doc`, by name.
    fn values(&self, doc: &str) -> BTreeMap<String, String>;
    /// File one value (`Some`), or forget it (`None`).
    fn set(&self, doc: &str, name: &str, value: Option<&str>) -> Result<(), String>;
}

#[cfg(feature = "listener")]
impl SecretValues for crate::connectors::store::Store {
    fn values(&self, doc: &str) -> BTreeMap<String, String> {
        self.runbook_secrets(doc)
    }

    fn set(&self, doc: &str, name: &str, value: Option<&str>) -> Result<(), String> {
        self.set_runbook_secret(doc, name, value)
    }
}

/// Looks an SSH profile up by id, in the settings as they are now.
pub type Profiles = Arc<dyn Fn(SshProfileId) -> Option<SshProfile> + Send + Sync>;

/// The host's [`Resolver`]: a connection is the SSH profile `settings.json` binds it to, and a
/// secret is the keychain's value. Secret values are read once per document and kept in memory
/// until one of them is set. `settings.json` is read once per document too, because the engine
/// asks for a route on every read; a binding set here replaces the copy. The profile is looked up
/// on every call, in memory, so an edited profile is used at once.
pub struct HostResolver {
    profiles: Profiles,
    secrets: Arc<dyn SecretValues>,
    config_root: PathBuf,
    cache: Mutex<HashMap<String, BTreeMap<String, String>>>,
    local: Mutex<HashMap<PathBuf, LocalSettings>>,
}

impl HostResolver {
    pub fn new(profiles: Profiles, secrets: Arc<dyn SecretValues>, config_root: PathBuf) -> Self {
        Self {
            profiles,
            secrets,
            config_root,
            cache: Mutex::default(),
            local: Mutex::default(),
        }
    }

    /// The settings of `doc`, from memory after the first read. A file that cannot be read is not
    /// kept, so it is read again next time.
    fn local(&self, doc: &DocRef) -> Result<LocalSettings, String> {
        let mut held = self.local.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(local) = held.get(&doc.data) {
            return Ok(local.clone());
        }
        let local = LocalSettings::read(doc)?;
        held.insert(doc.data.clone(), local.clone());
        Ok(local)
    }

    /// The keychain item of `doc`: its project and its data folder's name, so two projects with
    /// one path hold two items.
    fn item(doc: &DocRef) -> String {
        format!(
            "{}:{}",
            doc.project,
            kubiq_runbook::service::data_dir_name(&doc.rel)
        )
    }

    /// The settings a window draws: the bindings and the names of the secrets with a value.
    pub fn settings(&self, doc: &DocRef) -> RunbookSettings {
        let (connections, error) = match self.local(doc) {
            Ok(local) => (local.connections, None),
            Err(error) => (BTreeMap::new(), Some(error)),
        };
        RunbookSettings {
            connections,
            secrets: self.secrets(doc).into_keys().collect(),
            error,
        }
    }

    /// Bind `name` to `profile`, or unbind it.
    pub fn set_connection(
        &self,
        doc: &DocRef,
        name: &str,
        profile: Option<SshProfileId>,
    ) -> Result<(), String> {
        let mut held = self.local.lock().unwrap_or_else(|e| e.into_inner());
        held.remove(&doc.data);
        let mut local = LocalSettings::read(doc)?;
        match profile {
            Some(profile) => local.connections.insert(name.to_string(), profile),
            None => local.connections.remove(name),
        };
        local.write(doc)?;
        held.insert(doc.data.clone(), local);
        Ok(())
    }

    /// File a secret's value, or forget it.
    pub fn set_secret(&self, doc: &DocRef, name: &str, value: Option<&str>) -> Result<(), String> {
        let item = Self::item(doc);
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&item);
        self.secrets.set(&item, name, value)
    }
}

impl Resolver for HostResolver {
    fn route(&self, doc: &DocRef, connection: &str) -> Result<Route, String> {
        let local = self.local(doc)?;
        let Some(id) = local.connections.get(connection) else {
            return Err(format!(
                "connection {connection} has no SSH profile on this machine; bind it in the runbook settings"
            ));
        };
        let Some(profile) = (self.profiles)(*id) else {
            return Err(format!(
                "the SSH profile of connection {connection} does not exist; bind it again in the runbook settings"
            ));
        };
        ssh_route(&profile, &self.config_root).ok_or_else(|| {
            format!("the SSH profile of connection {connection} has no host that ssh can use")
        })
    }

    fn secrets(&self, doc: &DocRef) -> BTreeMap<String, String> {
        let item = Self::item(doc);
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(item.clone())
            .or_insert_with(|| self.secrets.values(&item))
            .clone()
    }
}

/// The `ssh` options of `profile`, then its destination last — the same reading of the profile a
/// database tunnel makes (`kubiq_proto::ssh::tunnel_command`), and the askpass environment when a
/// secret is filed. `None` when the destination cannot be put in an argv.
pub fn ssh_route(profile: &SshProfile, config_root: &Path) -> Option<Route> {
    use kubiq_proto::ssh;
    let target = ssh::typable_target(profile)?;
    let mut command = std::process::Command::new("ssh");
    ssh::apply_connection_options(&mut command, profile, ssh::ConnectionKind::Ssh);
    // A config alias can have no secret filed, so a prompt is one nothing will ever answer.
    if matches!(profile.auth, SshAuth::ConfigAlias) {
        command.arg("-o").arg("BatchMode=yes");
    }
    command.arg(target);
    let root = config_root.to_string_lossy();
    ssh::apply_askpass(
        &mut command,
        profile,
        Some(root.as_ref()).filter(|r| !r.is_empty()),
    );
    Some(Route {
        args: command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
        env: command
            .get_envs()
            .filter_map(|(key, value)| {
                Some((
                    key.to_string_lossy().into_owned(),
                    value?.to_string_lossy().into_owned(),
                ))
            })
            .collect(),
    })
}

/// The MCP server a runbook's events point the agent at (`mcp::catalogue::KUBIQ_RUNBOOK`, named
/// here too because a lean host — a drone — has no `mcp`).
pub const SERVER: &str = "kubiq-runbook";

/// The providers this build binds runbooks through. Empty in the base.
#[derive(Default)]
pub struct Registry {
    providers: Vec<Arc<dyn Provider>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one. A second registration under an id already held replaces it.
    pub fn register(&mut self, provider: Arc<dyn Provider>) {
        let id = provider.id().to_string();
        self.providers.retain(|held| held.id() != id);
        self.providers.push(provider);
    }

    /// Drop one by id, and say whether there was one.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.providers.len();
        self.providers.retain(|held| held.id() != id);
        before != self.providers.len()
    }

    pub fn ids(&self) -> Vec<&str> {
        self.providers.iter().map(|p| p.id()).collect()
    }

    pub fn len(&self) -> usize {
        self.providers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

/// Which agent each runbook is bound to, keyed by (project, rel). Shared by the sink, which
/// queues the bound agent's events, and the request thread, which binds.
type Bound = Arc<std::sync::Mutex<HashMap<(String, String), AgentId>>>;

/// The worker's reports, as bus messages: state and live tails to every window, and the changes the
/// bound agent should hear into the host's own inbox as `QueueDocEvent` (`D207`'s doc queue).
struct Reporter {
    everyone: Mailbox,
    voice: Option<Voice>,
    bound: Bound,
}

impl kubiq_runbook::service::Sink for Reporter {
    fn event(&self, doc: &DocRef, event: Event) {
        let Ok(project_id) = doc.project.parse::<ProjectId>() else {
            return;
        };
        let bound = self
            .bound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(doc.project.clone(), doc.rel.clone()))
            .copied();
        let event = match event {
            Event::State(snapshot) => RunbookEvent::State {
                snapshot: *snapshot,
                bound,
            },
            Event::Tail(tail) => RunbookEvent::Tail(tail),
            Event::Finished {
                cell,
                attempt,
                label,
            } => RunbookEvent::Finished {
                cell,
                attempt,
                label,
            },
            // What is news, and when it goes, is the worker's (`Service::bind`, `auto_notify`).
            Event::Changed(_) => return,
            Event::Notify { text } => {
                if let (Some(agent_id), Some(voice)) = (bound, &self.voice) {
                    voice.say(Message::QueueDocEvent {
                        project_id,
                        agent_id,
                        event: kubiq_cells::DocEvent {
                            doc: doc.rel.clone(),
                            server: SERVER.to_string(),
                            text,
                        },
                    });
                }
                return;
            }
        };
        self.everyone.send(Message::RunbookEvent {
            project_id,
            rel: doc.rel.clone(),
            event: Box::new(event),
        });
    }
}

/// One window request, queued for the runbook thread.
struct Job {
    asker: Mailbox,
    doc: DocRef,
    request: RunbookRequest,
}

/// The runbooks of this host: the worker and the queue in front of it.
pub struct Runbooks {
    service: Service,
    bound: Bound,
    /// The host's own inbox: where an agent's request is armed as its ask dialog (`ArmCellGate`).
    voice: Option<Voice>,
    config_root: PathBuf,
    jobs: flume::Sender<Job>,
    resolver: Option<Arc<HostResolver>>,
}

/// Shared by the coordinator and the MCP listener.
pub type Handle = Arc<Runbooks>;

impl Runbooks {
    /// Start the worker and the thread window requests are served on, in the order they came.
    /// `voice` is the host's own inbox, where a bound agent's events are queued; `None` (a test)
    /// queues nothing. `resolver` binds connections and secrets; `None` (a drone, a test) has
    /// neither, and a runbook that names one is told so.
    pub fn start(
        config_root: PathBuf,
        everyone: Mailbox,
        voice: Option<Voice>,
        providers: Registry,
        resolver: Option<Arc<HostResolver>>,
    ) -> Handle {
        let bound: Bound = Arc::default();
        let mut service = Service::new(
            Arc::new(Reporter {
                everyone: everyone.clone(),
                voice: voice.clone(),
                bound: bound.clone(),
            }),
            providers.providers,
            Limits::default(),
        );
        if let Some(resolver) = &resolver {
            service = service.with_resolver(resolver.clone());
        }
        let (jobs, rx) = flume::unbounded::<Job>();
        let worker = service.clone();
        let binder = bound.clone();
        let settings = resolver.clone();
        std::thread::Builder::new()
            .name("kubiq-runbook".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    serve(&worker, &binder, &everyone, settings.as_deref(), job);
                }
            })
            .expect("the runbook thread");
        Arc::new(Runbooks {
            service,
            bound,
            voice,
            config_root,
            jobs,
            resolver,
        })
    }

    /// This machine's settings of `doc`, for the agent's `read_runbook`. `None` on a host with no
    /// resolver.
    pub fn settings(&self, doc: &DocRef) -> Option<RunbookSettings> {
        self.resolver.as_ref().map(|resolver| resolver.settings(doc))
    }

    pub fn service(&self) -> &Service {
        &self.service
    }

    /// Arm an agent's run request as its `ask_user_question` dialog, raised when its turn ends
    /// (`D210`): the cells with their substituted commands, and the gate's three answers. Nothing
    /// is armed for a request already gone (a `readonly-auto` policy ran it), for an agent that is
    /// not a conversation, or on a host with no inbox (a drone, a test).
    pub fn arm_gate(&self, project_id: ProjectId, agent_key: &str, doc: &DocRef, request: u64) {
        let (Some(voice), Ok(agent_id)) = (&self.voice, agent_key.parse::<AgentId>()) else {
            return;
        };
        let Ok((snap, _)) = self.service.snapshot(doc) else {
            return;
        };
        let Some(pending) = snap.pending.iter().find(|p| p.id == request) else {
            return;
        };
        use kubiq_proto::ask::{AskOption, AskQuestion};
        let mut listed = String::new();
        for cell in &pending.cells {
            let command = snap
                .commands
                .get(cell)
                .map(|c| c.display.as_str())
                .unwrap_or("");
            listed.push_str(&format!("\n\n{cell}:\n{command}"));
        }
        let option = |label: &str, description: &str| AskOption {
            label: label.to_string(),
            description: description.to_string(),
            preview: None,
        };
        voice.say(Message::ArmCellGate {
            project_id,
            agent_id,
            doc: doc.rel.clone(),
            server: SERVER.to_string(),
            run: request.to_string(),
            question: AskQuestion {
                question: format!(
                    "Run {} runbook cell(s) for {}? {}{listed}",
                    pending.cells.len(),
                    pending.by,
                    pending.why
                ),
                header: "Run cells".into(),
                options: vec![
                    option(
                        crate::notebook::GATE_ALLOW,
                        "Run exactly these commands now, if none changed since.",
                    ),
                    option(
                        crate::notebook::GATE_DENY,
                        "Do not run them; the agent is told they were skipped.",
                    ),
                ],
                multi_select: false,
                fields: Vec::new(),
            },
        });
    }

    /// The agent bound to a runbook, if any.
    pub fn bound(&self, doc: &DocRef) -> Option<AgentId> {
        self.bound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(doc.project.clone(), doc.rel.clone()))
            .copied()
    }

    /// The document `rel` of a project at `root`: refused unless it is a `*.runbook.md` inside
    /// the project's folder.
    pub fn doc(&self, project_id: ProjectId, root: &Path, rel: &str) -> Result<DocRef, String> {
        let rel = rel.trim_start_matches("./").replace('\\', "/");
        if !kubiq_runbook::is_runbook(&rel) {
            return Err(format!("{rel} is not a runbook (*.runbook.md)"));
        }
        let path = Path::new(&rel);
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!("{rel} is not inside the project"));
        }
        let data = ProjectData::resolved(&self.config_root, project_id)
            .runbooks()
            .join(kubiq_runbook::service::data_dir_name(&rel));
        Ok(DocRef {
            project: project_id.to_string(),
            root: root.to_path_buf(),
            rel,
            data,
        })
    }

    /// Queue a window's request; the answer goes to `asker`, the state to everyone.
    pub fn submit(
        &self,
        asker: Mailbox,
        project_id: ProjectId,
        root: &Path,
        rel: &str,
        request: RunbookRequest,
    ) {
        match self.doc(project_id, root, rel) {
            Ok(doc) => {
                let _ = self.jobs.send(Job {
                    asker,
                    doc,
                    request,
                });
            }
            Err(reason) => {
                asker.send(Message::RunbookEvent {
                    project_id,
                    rel: rel.to_string(),
                    event: Box::new(RunbookEvent::Refused { reason }),
                });
            }
        }
    }
}

/// Why a host with no resolver refuses a settings request.
const NO_SETTINGS: &str = "runbook connections and secrets are not available on this host";

fn serve(
    service: &Service,
    bound: &Bound,
    everyone: &Mailbox,
    resolver: Option<&HostResolver>,
    job: Job,
) {
    let Job {
        asker,
        doc,
        request,
    } = job;
    let refused = |reason: String| RunbookEvent::Refused { reason };
    let answer = match request {
        RunbookRequest::Open => service.open(&doc).err().map(refused),
        RunbookRequest::Run {
            approvals,
            mut options,
        } => {
            // Only the worker's own gate names a policy; a window's run is a person's.
            options.policy = None;
            Some(RunbookEvent::Ran(service.run(&doc, &approvals, &options)))
        }
        RunbookRequest::Stop { cell } => service.stop(&doc, &cell).err().map(refused),
        RunbookRequest::DeleteRuns { cell, attempt } => {
            service.delete_runs(&doc, &cell, attempt).err().map(refused)
        }
        RunbookRequest::RenameCell { from, to } => service
            .rename_cell(&doc, &from, &to, None, &engine::service::Actor::Person)
            .err()
            .map(refused),
        RunbookRequest::Skip { cell, reason } => service
            .decide(&doc, &cell, engine::evidence::DecisionKind::Skip, reason)
            .err()
            .map(refused),
        RunbookRequest::Override { cell, reason } => service
            .decide(
                &doc,
                &cell,
                engine::evidence::DecisionKind::Override,
                reason,
            )
            .err()
            .map(refused),
        RunbookRequest::Verdict { cell, pass, note } => {
            service.verdict(&doc, &cell, pass, note).err().map(refused)
        }
        RunbookRequest::Dismiss { request } => service.dismiss(&doc, request).err().map(refused),
        RunbookRequest::AcceptReadonly { cell, reason, hash } => service
            .accept_readonly(&doc, &cell, reason, &hash)
            .err()
            .map(refused),
        RunbookRequest::Bind { agent } => {
            let key = (doc.project.clone(), doc.rel.clone());
            match agent {
                Some(agent) => bound
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, agent),
                None => bound.lock().unwrap_or_else(|e| e.into_inner()).remove(&key),
            };
            service.bind(&doc, agent.map(|a| a.to_string()));
            service.open(&doc).err().map(refused)
        }
        RunbookRequest::AutoNotify { on } => service.set_auto_notify(&doc, on).err().map(refused),
        RunbookRequest::NotifyAgent => service.notify_agent(&doc).err().map(refused),
        RunbookRequest::ReadOutput {
            cell,
            attempt,
            query,
        } => Some(match service.read_output(&doc, attempt, &cell, &query) {
            Ok(slice) => RunbookEvent::Output {
                cell,
                attempt,
                slice: Some(slice),
                error: None,
                query: Some(query),
            },
            Err(error) => RunbookEvent::Output {
                cell,
                attempt,
                slice: None,
                error: Some(error),
                query: Some(query),
            },
        }),
        RunbookRequest::Action { action, fields } => {
            Some(match service.action(&doc, &action, &fields) {
                Ok(outcome) => RunbookEvent::ActionDone {
                    action,
                    outcome: Some(outcome),
                    error: None,
                },
                Err(error) => RunbookEvent::ActionDone {
                    action,
                    outcome: None,
                    error: Some(error),
                },
            })
        }
        RunbookRequest::ReadSettings => Some(match resolver {
            Some(resolver) => RunbookEvent::Settings(resolver.settings(&doc)),
            None => RunbookEvent::Settings(RunbookSettings {
                error: Some(NO_SETTINGS.to_string()),
                ..RunbookSettings::default()
            }),
        }),
        RunbookRequest::SetConnection { name, profile } => {
            changed(service, everyone, resolver, &doc, |resolver| {
                resolver.set_connection(&doc, &name, profile)
            })
        }
        RunbookRequest::SetSecret { name, value } => {
            changed(service, everyone, resolver, &doc, |resolver| {
                resolver.set_secret(&doc, &name, value.as_ref().map(|v| v.expose()))
            })
        }
    };
    if let Some(event) = answer
        && let Ok(project_id) = doc.project.parse::<ProjectId>()
    {
        asker.send(Message::RunbookEvent {
            project_id,
            rel: doc.rel.clone(),
            event: Box::new(event),
        });
    }
}

/// Apply one settings change, then tell every window the new settings and re-read the document so
/// its lints and its blocked cells follow. A refusal goes to the asker alone.
fn changed(
    service: &Service,
    everyone: &Mailbox,
    resolver: Option<&HostResolver>,
    doc: &DocRef,
    change: impl FnOnce(&HostResolver) -> Result<(), String>,
) -> Option<RunbookEvent> {
    let Some(resolver) = resolver else {
        return Some(RunbookEvent::Refused {
            reason: NO_SETTINGS.to_string(),
        });
    };
    if let Err(reason) = change(resolver) {
        return Some(RunbookEvent::Refused { reason });
    }
    if let Ok(project_id) = doc.project.parse::<ProjectId>() {
        everyone.send(Message::RunbookEvent {
            project_id,
            rel: doc.rel.clone(),
            event: Box::new(RunbookEvent::Settings(resolver.settings(doc))),
        });
    }
    service
        .open(doc)
        .err()
        .map(|reason| RunbookEvent::Refused { reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_must_be_a_runbook_inside_the_project() {
        let handle = Runbooks::start(
            std::env::temp_dir().join("kubiq-runbook-host-doc"),
            Mailbox::nowhere(),
            None,
            Registry::new(),
            None,
        );
        let id = ProjectId::generate();
        let root = Path::new("/p");
        assert!(handle.doc(id, root, "ops/rotate.runbook.md").is_ok());
        assert!(handle.doc(id, root, "notes.md").is_err());
        assert!(handle.doc(id, root, "../x.runbook.md").is_err());
        assert!(handle.doc(id, root, "/etc/x.runbook.md").is_err());
        let doc = handle.doc(id, root, "./ops/rotate.runbook.md").unwrap();
        assert_eq!(doc.rel, "ops/rotate.runbook.md");
        assert!(doc.data.to_string_lossy().contains("runbooks"));
    }

    fn doc(dir: &Path) -> DocRef {
        DocRef {
            project: ProjectId::generate().to_string(),
            root: dir.join("project"),
            rel: "ops.runbook.md".into(),
            data: dir.join("data"),
        }
    }

    fn profile(auth: SshAuth) -> SshProfile {
        SshProfile {
            id: SshProfileId::generate(),
            name: "build".into(),
            host: "build.example".into(),
            port: 2222,
            user: "ops".into(),
            auth,
            initial_command: None,
            terminal_enabled: false,
            features: Default::default(),
        }
    }

    #[derive(Default)]
    struct Memory {
        values: Mutex<HashMap<String, BTreeMap<String, String>>>,
        reads: std::sync::atomic::AtomicUsize,
    }

    impl SecretValues for Memory {
        fn values(&self, doc: &str) -> BTreeMap<String, String> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.values
                .lock()
                .unwrap()
                .get(doc)
                .cloned()
                .unwrap_or_default()
        }

        fn set(&self, doc: &str, name: &str, value: Option<&str>) -> Result<(), String> {
            let mut values = self.values.lock().unwrap();
            let item = values.entry(doc.to_string()).or_default();
            match value {
                Some(value) => item.insert(name.into(), value.into()),
                None => item.remove(name),
            };
            Ok(())
        }
    }

    #[test]
    fn settings_json_round_trips_beside_the_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let doc = doc(dir.path());
        assert_eq!(LocalSettings::read(&doc).unwrap(), LocalSettings::default());
        let id = SshProfileId::generate();
        let mut local = LocalSettings::default();
        local.connections.insert("build".into(), id);
        local.write(&doc).unwrap();
        assert!(doc.data.join("settings.json").is_file());
        assert_eq!(LocalSettings::read(&doc).unwrap(), local);
        std::fs::write(doc.data.join("settings.json"), "{").unwrap();
        assert!(LocalSettings::read(&doc).is_err());
    }

    #[test]
    fn a_route_is_the_bound_profiles_ssh_options_then_its_destination() {
        let agent = ssh_route(&profile(SshAuth::Agent), Path::new("/cfg")).unwrap();
        assert_eq!(agent.args.first().map(String::as_str), Some("-p"));
        assert_eq!(agent.args.last().map(String::as_str), Some("build.example"));
        assert!(agent.args.iter().any(|a| a == "BatchMode=yes"));
        assert!(agent.args.windows(2).any(|w| w == ["-l", "ops"]));
        assert!(agent.env.is_empty());

        let alias = ssh_route(&profile(SshAuth::ConfigAlias), Path::new("/cfg")).unwrap();
        assert_eq!(alias.args, ["-o", "BatchMode=yes", "build.example"]);

        let password = profile(SshAuth::Password { has_password: true });
        let route = ssh_route(&password, Path::new("/cfg")).unwrap();
        assert!(!route.args.iter().any(|a| a == "BatchMode=yes"));
        let env: BTreeMap<_, _> = route.env.into_iter().collect();
        assert_eq!(
            env.get(kubiq_proto::ssh::ASKPASS_PROFILE_VAR),
            Some(&password.id.to_string())
        );
        assert_eq!(
            env.get(kubiq_proto::ssh::ASKPASS_ROOT_VAR).map(String::as_str),
            Some("/cfg")
        );

        let mut bad = profile(SshAuth::Agent);
        bad.host = "-oProxyCommand=x".into();
        assert!(ssh_route(&bad, Path::new("/cfg")).is_none());
    }

    #[test]
    fn the_resolver_binds_connections_and_caches_secrets_until_one_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let doc = doc(dir.path());
        let build = profile(SshAuth::Agent);
        let known = build.clone();
        let memory = Arc::new(Memory::default());
        let resolver = HostResolver::new(
            Arc::new(move |id| (id == known.id).then(|| known.clone())),
            memory.clone(),
            PathBuf::from("/cfg"),
        );
        assert!(resolver.route(&doc, "build").is_err());
        resolver
            .set_connection(&doc, "build", Some(build.id))
            .unwrap();
        let route = resolver.route(&doc, "build").unwrap();
        assert_eq!(route.args.last().map(String::as_str), Some("build.example"));
        resolver
            .set_connection(&doc, "gone", Some(SshProfileId::generate()))
            .unwrap();
        assert!(resolver.route(&doc, "gone").is_err());

        resolver.set_secret(&doc, "TOKEN", Some("t0p")).unwrap();
        assert_eq!(resolver.secrets(&doc).get("TOKEN").unwrap(), "t0p");
        assert_eq!(resolver.secrets(&doc).len(), 1);
        assert_eq!(memory.reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        let settings = resolver.settings(&doc);
        assert_eq!(settings.secrets, ["TOKEN"]);
        assert_eq!(settings.connections.get("build"), Some(&build.id));
        resolver.set_secret(&doc, "TOKEN", None).unwrap();
        assert!(resolver.secrets(&doc).is_empty());
    }
}
