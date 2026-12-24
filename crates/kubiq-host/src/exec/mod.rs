//! Execution models: how a channel's process is launched (`_docs/inbox/partial/execution-model-proposal.md`).
//!
//! - [`ExecKind`]: code that wraps a launch — its capabilities, whether it can run here, and the
//!   [`Plan`] for one [`LaunchSpec`]. The base ships [`User`], the identity wrapper.
//! - [`Registry`]: the kinds this build has, filled at boot — the shape of
//!   [`crate::runners::Registry`]. It is the value `kubiq_app::Contributions::execution_models`
//!   carries, **seeded** with `user` and changed only by `register` (substitutes by id) and
//!   `remove`.
//! - [`store::ExecFile`]: the instances and the channel defaults, `<config root>/exec.toml`.
//! - [`Exec`]: the process-wide service over both. [`install`] sets it before the coordinator
//!   starts. The coordinator answers [`ExecMessage`] from it, and a channel's worker calls
//!   [`plan_for`] from any thread.
//!
//! **Fail closed.** An unknown instance, an unknown kind, a kind that cannot run here or that does
//! not fit the channel refuses the plan with its reason. A plan never falls back to `user`.
//!
//! No channel spawns through this yet: phase 0 wires the seam, the store and the wire only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use kubiq_proto::exec::{
    Channel, ExecInstance, ExecMessage, ExecSnapshot, KindCapabilities, KindInfo,
};
use kubiq_proto::messages::Message;

use crate::reply::Reply;

pub mod env;
pub mod store;
mod user;

pub use store::ExecFile;
pub use user::User;

/// What a channel wants to run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    /// Before planning: the variables the channel sets (layer 8). In a [`Plan`]: the whole
    /// environment, to be set on a cleared one.
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    /// A pseudo-terminal when true, pipes otherwise.
    pub pty: bool,
}

/// How paths cross between the host and the process. Empty is the identity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathMap {
    /// `(host prefix, process prefix)` pairs, the first match wins.
    pub prefixes: Vec<(PathBuf, PathBuf)>,
}

impl PathMap {
    pub fn identity() -> Self {
        Self::default()
    }

    /// A host path as the process sees it. `None` when it is outside every mapped prefix.
    pub fn to_process(&self, host: &Path) -> Option<PathBuf> {
        if self.prefixes.is_empty() {
            return Some(host.to_path_buf());
        }
        self.prefixes
            .iter()
            .find_map(|(from, to)| host.strip_prefix(from).ok().map(|rest| to.join(rest)))
    }

    /// A path the process printed, as the host sees it. `None` when it is outside every mapping.
    pub fn to_host(&self, process: &Path) -> Option<PathBuf> {
        if self.prefixes.is_empty() {
            return Some(process.to_path_buf());
        }
        self.prefixes
            .iter()
            .find_map(|(to, from)| process.strip_prefix(from).ok().map(|rest| to.join(rest)))
    }
}

/// What a kind returns: the wrapped launch and the path mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub spec: LaunchSpec,
    pub paths: PathMap,
}

/// One execution model kind, resolved by [`ExecKind::kind`].
pub trait ExecKind: Send + Sync {
    /// Stable id — `user` — which an instance names. A second registration under it replaces this.
    fn kind(&self) -> &str;
    /// The name a person reads.
    fn label(&self) -> &str;
    fn capabilities(&self) -> KindCapabilities;
    /// Whether the kind can run on this host, with the reason when it cannot.
    fn available(&self) -> Result<(), String>;
    /// Wrap `spec` for `channel`. The kind may add its own variables (layer 7) to `spec.env`,
    /// which already holds the inherited, instance and item layers.
    fn plan(&self, spec: LaunchSpec, channel: Channel) -> Result<Plan, String>;
}

/// The kinds this build has, filled once at boot.
#[derive(Default)]
pub struct Registry {
    kinds: Vec<Box<dyn ExecKind>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// What this build ships: `user`.
    pub fn with_defaults() -> Self {
        let mut registry = Self::new();
        registry.register(Box::new(User));
        registry
    }

    /// Add one. A second registration under an id already held **replaces** it.
    pub fn register(&mut self, kind: Box<dyn ExecKind>) {
        let id = kind.kind().to_string();
        self.kinds.retain(|held| held.kind() != id);
        self.kinds.push(kind);
    }

    /// Drop one by id, and say whether there was one.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.kinds.len();
        self.kinds.retain(|held| held.kind() != id);
        before != self.kinds.len()
    }

    pub fn get(&self, id: &str) -> Option<&dyn ExecKind> {
        self.kinds
            .iter()
            .find(|held| held.kind() == id)
            .map(|held| held.as_ref())
    }

    /// The ids held, in registration order.
    pub fn ids(&self) -> Vec<&str> {
        self.kinds.iter().map(|held| held.kind()).collect()
    }

    /// Every kind as the wire lists it.
    pub fn infos(&self) -> Vec<KindInfo> {
        self.kinds
            .iter()
            .map(|kind| KindInfo {
                kind: kind.kind().to_string(),
                label: kind.label().to_string(),
                capabilities: kind.capabilities(),
                unavailable: kind.available().err(),
            })
            .collect()
    }
}

/// The kinds and the machine's instances, together.
pub struct Exec {
    registry: Registry,
    root: PathBuf,
    file: Mutex<ExecFile>,
}

static SERVICE: OnceLock<Exec> = OnceLock::new();

/// Set the process-wide service, before the coordinator starts. A second call is ignored, logged.
pub fn install(registry: Registry, root: &Path) {
    if SERVICE.set(Exec::open(registry, root)).is_err() {
        tracing::warn!("exec: the execution models were installed twice; the first stays");
    }
}

/// The process-wide service. Opens it over the shipped kinds when nothing was installed.
pub fn service(root: &Path) -> &'static Exec {
    SERVICE.get_or_init(|| Exec::open(Registry::with_defaults(), root))
}

/// Plan a launch on `channel` under the instance `pick`, or the channel's default when `None`.
/// `item` is the item's variables (layer 6: a test suite's `vars`). Callable from any thread.
/// Refused when the service is not installed.
pub fn plan_for(
    channel: Channel,
    pick: Option<&str>,
    item: &BTreeMap<String, String>,
    spec: LaunchSpec,
) -> Result<Plan, String> {
    SERVICE
        .get()
        .ok_or_else(|| "Execution models are not ready".to_string())?
        .plan(channel, pick, item, spec)
}

impl Exec {
    pub fn open(registry: Registry, root: &Path) -> Self {
        Exec {
            registry,
            root: root.to_path_buf(),
            file: Mutex::new(ExecFile::load(root)),
        }
    }

    fn file(&self) -> std::sync::MutexGuard<'_, ExecFile> {
        self.file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn snapshot(&self) -> ExecSnapshot {
        let file = self.file();
        ExecSnapshot {
            kinds: self.registry.infos(),
            instances: file.instances.clone(),
            bindings: file.binding_rows(),
        }
    }

    /// The instance a launch on `channel` runs under: `pick`, else the channel default. An
    /// unknown name refuses. Agents have no default here: they follow the Isolation setting.
    pub fn resolve(&self, channel: Channel, pick: Option<&str>) -> Result<ExecInstance, String> {
        let file = self.file();
        let name = match pick {
            Some(name) => name,
            None => file
                .bound(channel)
                .ok_or_else(|| format!("{} follow the Isolation setting", channel.label()))?,
        };
        file.instance(name)
            .cloned()
            .ok_or_else(|| format!("No execution model named {name}"))
    }

    /// The plan for `spec` on `channel`: the instance resolved, its kind checked, the
    /// environment layered (inherited, instance, `item`, the kind's, then `spec.env`).
    pub fn plan(
        &self,
        channel: Channel,
        pick: Option<&str>,
        item: &BTreeMap<String, String>,
        mut spec: LaunchSpec,
    ) -> Result<Plan, String> {
        let instance = self.resolve(channel, pick)?;
        let kind = self.registry.get(&instance.kind).ok_or_else(|| {
            format!(
                "{}: kind {} is not in this build",
                instance.name, instance.kind
            )
        })?;
        kind.available()
            .map_err(|why| format!("{}: {why}", instance.name))?;
        if !kind.capabilities().fits(channel) {
            return Err(format!(
                "{}: kind {} cannot run {}",
                instance.name,
                instance.kind,
                channel.label()
            ));
        }
        let channel_env = std::mem::replace(&mut spec.env, env::compose(&instance, item));
        let mut plan = kind.plan(spec, channel)?;
        plan.spec.env.extend(channel_env);
        Ok(plan)
    }

    /// Answer one message of the family.
    pub fn handle(&self, message: ExecMessage) -> Vec<Reply> {
        let changed = match message {
            ExecMessage::List => {
                return vec![Reply::Asker(Message::Exec(ExecMessage::Snapshot(
                    self.snapshot(),
                )))];
            }
            ExecMessage::SaveInstance { instance, replaces } => self.change(|file| {
                file.save_instance(instance, replaces.as_deref(), |kind| {
                    self.registry.get(kind).is_some()
                })
            }),
            ExecMessage::DeleteInstance { name } => self.change(|file| file.delete_instance(&name)),
            ExecMessage::SetBinding { channel, instance } => {
                self.change(|file| file.set_binding(channel, &instance))
            }
            other => {
                tracing::warn!("exec: the host was sent a message only it may send: {other:?}");
                return Vec::new();
            }
        };
        match changed {
            Ok(()) => vec![Reply::Everyone(Message::Exec(ExecMessage::Snapshot(
                self.snapshot(),
            )))],
            Err(error) => vec![Reply::Asker(Message::Exec(ExecMessage::Error { error }))],
        }
    }

    /// Apply `edit` to a copy, write it, and keep it only when the write succeeded.
    fn change(&self, edit: impl FnOnce(&mut ExecFile) -> Result<(), String>) -> Result<(), String> {
        let mut file = self.file();
        let mut next = file.clone();
        edit(&mut next)?;
        next.save(&self.root)?;
        *file = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::exec::{DEFAULT_INSTANCE, EnvSource};

    struct Down;

    impl ExecKind for Down {
        fn kind(&self) -> &str {
            "down"
        }
        fn label(&self) -> &str {
            "Down"
        }
        fn capabilities(&self) -> KindCapabilities {
            KindCapabilities {
                pty: true,
                pipes: true,
                ..Default::default()
            }
        }
        fn available(&self) -> Result<(), String> {
            Err("no daemon".to_string())
        }
        fn plan(&self, _: LaunchSpec, _: Channel) -> Result<Plan, String> {
            unreachable!("an unavailable kind is never asked to plan")
        }
    }

    fn spec() -> LaunchSpec {
        LaunchSpec {
            program: "cargo".into(),
            args: vec!["test".into()],
            env: BTreeMap::from([("CHANNEL".to_string(), "1".to_string())]),
            cwd: PathBuf::from("/p"),
            pty: false,
        }
    }

    #[test]
    fn the_defaults_are_the_user_kind() {
        assert_eq!(Registry::with_defaults().ids(), ["user"]);
    }

    #[test]
    fn the_user_kind_plans_the_command_unchanged_with_identity_paths() {
        let root = tempfile::tempdir().unwrap();
        let exec = Exec::open(Registry::with_defaults(), root.path());
        let plan = exec
            .plan(Channel::Tests, None, &BTreeMap::new(), spec())
            .unwrap();
        assert_eq!(plan.spec.program, "cargo");
        assert_eq!(plan.spec.args, ["test"]);
        assert_eq!(plan.spec.cwd, PathBuf::from("/p"));
        assert_eq!(plan.spec.env["CHANNEL"], "1");
        assert_eq!(
            plan.spec.env.get("PATH"),
            std::env::var("PATH").ok().as_ref()
        );
        assert_eq!(
            plan.paths.to_process(Path::new("/p/x")),
            Some("/p/x".into())
        );
        assert_eq!(plan.paths.to_host(Path::new("/p/x")), Some("/p/x".into()));
    }

    #[test]
    fn the_channel_wins_over_the_item_which_wins_over_the_instance() {
        let root = tempfile::tempdir().unwrap();
        let exec = Exec::open(Registry::with_defaults(), root.path());
        let mut instance = ExecInstance::default_user();
        instance.vars.insert("CHANNEL".into(), "instance".into());
        instance.vars.insert("ITEM".into(), "instance".into());
        instance.vars.insert("INSTANCE".into(), "instance".into());
        exec.handle(ExecMessage::SaveInstance {
            instance,
            replaces: None,
        });
        let item = BTreeMap::from([("ITEM".to_string(), "item".to_string())]);
        let env = exec
            .plan(Channel::Tests, None, &item, spec())
            .unwrap()
            .spec
            .env;
        assert_eq!(
            (
                env["CHANNEL"].as_str(),
                env["ITEM"].as_str(),
                env["INSTANCE"].as_str()
            ),
            ("1", "item", "instance")
        );
    }

    #[test]
    fn an_unknown_instance_or_an_unavailable_kind_refuses_and_never_falls_back() {
        let root = tempfile::tempdir().unwrap();
        let mut registry = Registry::with_defaults();
        registry.register(Box::new(Down));
        let exec = Exec::open(registry, root.path());
        assert!(
            exec.plan(Channel::Tests, Some("nope"), &BTreeMap::new(), spec())
                .is_err()
        );
        exec.handle(ExecMessage::SaveInstance {
            instance: ExecInstance {
                name: "docker".into(),
                kind: "down".into(),
                source: EnvSource::App,
                vars: BTreeMap::new(),
            },
            replaces: None,
        });
        let refused = exec
            .plan(Channel::Tests, Some("docker"), &BTreeMap::new(), spec())
            .unwrap_err();
        assert!(refused.contains("no daemon"), "{refused}");
        assert!(
            exec.plan(Channel::Agents, None, &BTreeMap::new(), spec())
                .is_err()
        );
    }

    #[test]
    fn a_change_answers_everyone_and_a_refusal_the_asker() {
        let root = tempfile::tempdir().unwrap();
        let exec = Exec::open(Registry::with_defaults(), root.path());
        let replies = exec.handle(ExecMessage::SetBinding {
            channel: Channel::Tools,
            instance: DEFAULT_INSTANCE.into(),
        });
        assert!(replies[0].is_broadcast());
        let replies = exec.handle(ExecMessage::DeleteInstance {
            name: DEFAULT_INSTANCE.into(),
        });
        assert!(matches!(
            replies[0],
            Reply::Asker(Message::Exec(ExecMessage::Error { .. }))
        ));
        let replies = exec.handle(ExecMessage::List);
        let Reply::Asker(Message::Exec(ExecMessage::Snapshot(snapshot))) = &replies[0] else {
            panic!("List answers the asker with a snapshot");
        };
        assert_eq!(snapshot.kinds[0].kind, "user");
        assert_eq!(snapshot.instances[0].name, DEFAULT_INSTANCE);
    }

    #[test]
    fn a_mapped_path_outside_every_prefix_does_not_map() {
        let map = PathMap {
            prefixes: vec![(PathBuf::from("/home/me/p"), PathBuf::from("/work"))],
        };
        assert_eq!(
            map.to_process(Path::new("/home/me/p/src")),
            Some("/work/src".into())
        );
        assert_eq!(
            map.to_host(Path::new("/work/src")),
            Some("/home/me/p/src".into())
        );
        assert_eq!(map.to_process(Path::new("/etc")), None);
    }
}
