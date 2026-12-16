//! `<config root>/exec.toml`: this machine's execution model instances and the channel defaults.
//!
//! Machine state, like `policies.toml` beside the isol8 layers (`D236`): an instance names
//! variables and kinds this host has. Absent by default, and then it reads as the shipped default
//! instance `user` with every channel bound to it — today's behaviour.
//!
//! ```toml
//! [[instances]]
//! name = "user"
//! kind = "user"
//! source = "app"
//!
//! [[instances]]
//! name = "user, login shell"
//! kind = "user"
//! source = "login_shell"
//! vars = { JAVA_HOME = "/opt/jdk-21" }
//!
//! [bindings]
//! tests = "user, login shell"
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kubiq_proto::exec::{Channel, ChannelBinding, DEFAULT_INSTANCE, ExecInstance};
use serde::{Deserialize, Serialize};

/// The file under the config root.
pub const FILE: &str = "exec.toml";

/// What `exec.toml` holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecFile {
    #[serde(default)]
    pub instances: Vec<ExecInstance>,
    /// A channel left out is bound to the default instance. Agents are never written here.
    #[serde(default)]
    pub bindings: BTreeMap<Channel, String>,
}

impl ExecFile {
    /// Read `<root>/exec.toml`. Missing or unreadable reads as the defaults, logged: a file
    /// nobody can parse must not be the reason a pane refuses to open. The default instance is
    /// always present afterwards.
    pub fn load(root: &Path) -> Self {
        let path = path(root);
        let mut file: ExecFile = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|error| {
                tracing::warn!("{} is not a valid execution file: {error}", path.display());
                ExecFile::default()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => ExecFile::default(),
            Err(error) => {
                tracing::warn!("reading {}: {error}", path.display());
                ExecFile::default()
            }
        };
        file.normalise();
        file
    }

    /// Write it back, atomically.
    pub fn save(&self, root: &Path) -> Result<(), String> {
        let body = toml::to_string_pretty(self)
            .map_err(|error| format!("Execution settings not saved: {error}"))?;
        crate::atomic::write_atomic(&path(root), body.as_bytes())
            .map_err(|error| format!("Execution settings not saved: {error}"))
    }

    /// The default instance first and once, the named ones by name, agents unbound.
    fn normalise(&mut self) {
        let default = self
            .instances
            .iter()
            .find(|instance| instance.is_default())
            .cloned()
            .unwrap_or_else(ExecInstance::default_user);
        let mut named: Vec<ExecInstance> = self
            .instances
            .drain(..)
            .filter(|instance| !instance.is_default())
            .collect();
        named.sort_by(|a, b| a.name.cmp(&b.name));
        named.dedup_by(|a, b| a.name == b.name);
        self.instances = std::iter::once(default).chain(named).collect();
        self.bindings.remove(&Channel::Agents);
    }

    pub fn instance(&self, name: &str) -> Option<&ExecInstance> {
        self.instances.iter().find(|instance| instance.name == name)
    }

    /// The instance name a channel runs under when nobody picks. `None` for agents.
    pub fn bound(&self, channel: Channel) -> Option<&str> {
        if channel.follows_isolation() {
            return None;
        }
        Some(
            self.bindings
                .get(&channel)
                .map(String::as_str)
                .unwrap_or(DEFAULT_INSTANCE),
        )
    }

    /// Every bindable channel and its instance, in [`Channel::ALL`] order.
    pub fn binding_rows(&self) -> Vec<ChannelBinding> {
        Channel::ALL
            .iter()
            .filter_map(|channel| {
                self.bound(*channel).map(|instance| ChannelBinding {
                    channel: *channel,
                    instance: instance.to_string(),
                })
            })
            .collect()
    }

    /// Write an instance. `replaces` renames; the bindings follow the rename.
    pub fn save_instance(
        &mut self,
        instance: ExecInstance,
        replaces: Option<&str>,
        kind_known: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let name = instance.name.trim();
        if name.is_empty() {
            return Err("Instance not saved: the name is empty".to_string());
        }
        if !kind_known(&instance.kind) {
            return Err(format!(
                "Instance not saved: unknown kind {}",
                instance.kind
            ));
        }
        if let Some(bad) = instance
            .vars
            .keys()
            .find(|key| key.is_empty() || key.contains('=') || key.contains('\0'))
        {
            return Err(format!(
                "Instance not saved: invalid variable name \u{201c}{bad}\u{201d}"
            ));
        }
        let old = replaces.unwrap_or(name);
        if old == DEFAULT_INSTANCE && name != DEFAULT_INSTANCE {
            return Err("Instance not saved: the default instance cannot be renamed".to_string());
        }
        if name == DEFAULT_INSTANCE && instance.kind != kubiq_proto::exec::USER_KIND {
            return Err("Instance not saved: the default instance keeps the user kind".to_string());
        }
        if old != name && self.instance(name).is_some() {
            return Err(format!("Instance not saved: {name} already exists"));
        }
        let instance = ExecInstance {
            name: name.to_string(),
            ..instance
        };
        self.instances.retain(|held| held.name != old);
        self.instances.push(instance);
        if old != name {
            for bound in self.bindings.values_mut() {
                if bound == old {
                    *bound = name.to_string();
                }
            }
        }
        self.normalise();
        Ok(())
    }

    /// Remove a named instance. Refused for the default one and for one a channel is bound to.
    pub fn delete_instance(&mut self, name: &str) -> Result<(), String> {
        if name == DEFAULT_INSTANCE {
            return Err("Instance not deleted: the default instance stays".to_string());
        }
        if self.instance(name).is_none() {
            return Err(format!("Instance not deleted: no instance {name}"));
        }
        if let Some((channel, _)) = self.bindings.iter().find(|(_, bound)| *bound == name) {
            return Err(format!(
                "Instance not deleted: {} runs under it",
                channel.label()
            ));
        }
        self.instances.retain(|held| held.name != name);
        Ok(())
    }

    /// Bind a channel. Refused for agents and for an instance that does not exist.
    pub fn set_binding(&mut self, channel: Channel, instance: &str) -> Result<(), String> {
        if channel.follows_isolation() {
            return Err("Binding not changed: agents follow the Isolation setting".to_string());
        }
        if self.instance(instance).is_none() {
            return Err(format!("Binding not changed: no instance {instance}"));
        }
        if instance == DEFAULT_INSTANCE {
            self.bindings.remove(&channel);
        } else {
            self.bindings.insert(channel, instance.to_string());
        }
        Ok(())
    }
}

fn path(root: &Path) -> PathBuf {
    root.join(FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> ExecInstance {
        ExecInstance {
            name: name.to_string(),
            ..ExecInstance::default_user()
        }
    }

    #[test]
    fn a_missing_file_is_the_default_instance_with_every_channel_on_it() {
        let root = tempfile::tempdir().unwrap();
        let file = ExecFile::load(root.path());
        assert_eq!(file.instances, vec![ExecInstance::default_user()]);
        assert_eq!(file.bound(Channel::Tests), Some(DEFAULT_INSTANCE));
        assert_eq!(file.bound(Channel::Agents), None);
        assert_eq!(file.binding_rows().len(), Channel::ALL.len() - 1);
    }

    #[test]
    fn a_saved_instance_and_binding_round_trip_and_follow_a_rename() {
        let root = tempfile::tempdir().unwrap();
        let mut file = ExecFile::load(root.path());
        file.save_instance(named("login"), None, |_| true).unwrap();
        file.set_binding(Channel::Tests, "login").unwrap();
        file.save(root.path()).unwrap();
        let mut file = ExecFile::load(root.path());
        assert_eq!(file.bound(Channel::Tests), Some("login"));
        file.save_instance(named("login2"), Some("login"), |_| true)
            .unwrap();
        assert_eq!(file.bound(Channel::Tests), Some("login2"));
        assert!(file.instance("login").is_none());
    }

    #[test]
    fn the_default_stays_and_a_bound_instance_cannot_be_deleted() {
        let mut file = ExecFile::default();
        file.normalise();
        assert!(file.delete_instance(DEFAULT_INSTANCE).is_err());
        assert!(
            file.save_instance(named("other"), Some(DEFAULT_INSTANCE), |_| true)
                .is_err()
        );
        file.save_instance(named("x"), None, |_| true).unwrap();
        file.set_binding(Channel::Shells, "x").unwrap();
        assert!(file.delete_instance("x").is_err());
        file.set_binding(Channel::Shells, DEFAULT_INSTANCE).unwrap();
        file.delete_instance("x").unwrap();
        assert!(file.set_binding(Channel::Agents, DEFAULT_INSTANCE).is_err());
        assert!(file.set_binding(Channel::Tests, "nope").is_err());
        assert!(file.save_instance(named("y"), None, |_| false).is_err());
    }
}
