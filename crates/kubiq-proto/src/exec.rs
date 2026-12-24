//! Execution models — how a channel's process is launched: as the user, confined, in a container.
//!
//! The vocabulary is `_docs/inbox/partial/execution-model-proposal.md`'s. A **kind** is code on the host
//! that wraps a launch (`user` in the base today). An **instance** is a kind plus its environment
//! configuration, saved by name on the host's machine. A **channel** is a feature that starts
//! processes from commands somebody wrote, and each channel has a default instance.
//!
//! The host owns the kinds, the instances and the bindings, and lists them over the wire: a remote
//! host can offer a kind the local one cannot. The interface never resolves an instance itself.
//!
//! The family is one [`crate::messages::Message::Exec`] variant around [`ExecMessage`]. No
//! message here names a pane or a project: the instances are the machine's, like the policies.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The instance every channel defaults to. Always present, editable, never deleted.
pub const DEFAULT_INSTANCE: &str = "user";

/// The kind that runs a process unchanged, as the user.
pub const USER_KIND: &str = "user";

/// A feature that starts processes from commands a user, an agent or a project file wrote. A
/// closed list in the base.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Agents,
    Shells,
    Tools,
    Runbook,
    Notebook,
    Tests,
    Drone,
}

impl Channel {
    /// Every channel, in the order the settings table lists them.
    pub const ALL: [Channel; 7] = [
        Channel::Agents,
        Channel::Shells,
        Channel::Tools,
        Channel::Runbook,
        Channel::Notebook,
        Channel::Tests,
        Channel::Drone,
    ];

    /// The name a person reads.
    pub fn label(self) -> &'static str {
        match self {
            Channel::Agents => "Agents",
            Channel::Shells => "Shells",
            Channel::Tools => "Tools",
            Channel::Runbook => "Runbook cells",
            Channel::Notebook => "Notebook kernels",
            Channel::Tests => "Tests",
            Channel::Drone => "Drone",
        }
    }

    /// Whether the channel's processes run on a pseudo-terminal (else on pipes).
    pub fn pty(self) -> bool {
        matches!(
            self,
            Channel::Agents | Channel::Shells | Channel::Tools | Channel::Drone
        )
    }

    /// Whether the channel's model is not bound here. Agents follow the `isolate_agents` host
    /// setting: `isolated` when it is on, `user` when it is off.
    pub fn follows_isolation(self) -> bool {
        self == Channel::Agents
    }
}

/// What a kind can do. A channel offers only the instances whose kind fits it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindCapabilities {
    /// It can wrap a launch on a pseudo-terminal.
    pub pty: bool,
    /// It can wrap a launch on pipes.
    pub pipes: bool,
    /// A host path and the path the process sees can differ.
    pub mapped_paths: bool,
    /// A person has to type a password, so it fits pty channels only.
    pub interactive_auth: bool,
}

impl KindCapabilities {
    /// Whether an instance of this kind can serve `channel`.
    pub fn fits(&self, channel: Channel) -> bool {
        if channel.pty() {
            self.pty
        } else {
            self.pipes && !self.interactive_auth
        }
    }
}

/// One kind the host has, as the settings page shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindInfo {
    /// The kind's id: `user`.
    pub kind: String,
    /// The name a person reads.
    pub label: String,
    pub capabilities: KindCapabilities,
    /// Why the kind cannot run on this host. `None` when it can.
    pub unavailable: Option<String>,
}

/// Where a process's inherited environment comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvSource {
    /// Kubiq's own environment, with the repaired `PATH`. Today's behaviour.
    #[default]
    App,
    /// The environment a login shell of the user has, as a new terminal window gets it.
    LoginShell,
}

/// An execution model instance: a kind plus its environment configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecInstance {
    /// Unique on the machine. A channel, a project or an item picks the instance by it.
    pub name: String,
    /// The kind's id.
    pub kind: String,
    #[serde(default)]
    pub source: EnvSource,
    /// Variables every process of this instance gets, over the inherited environment.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
}

impl ExecInstance {
    /// The shipped default: `user`, source App, no variables.
    pub fn default_user() -> Self {
        ExecInstance {
            name: DEFAULT_INSTANCE.to_string(),
            kind: USER_KIND.to_string(),
            source: EnvSource::App,
            vars: BTreeMap::new(),
        }
    }

    /// Whether this is the default instance, which cannot be renamed or deleted.
    pub fn is_default(&self) -> bool {
        self.name == DEFAULT_INSTANCE
    }
}

/// Which instance a channel runs under when nobody picks one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelBinding {
    pub channel: Channel,
    pub instance: String,
}

/// Everything the Execution settings page draws.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecSnapshot {
    pub kinds: Vec<KindInfo>,
    /// The default instance first, then the named ones by name.
    pub instances: Vec<ExecInstance>,
    /// One per channel that is bound here, in [`Channel::ALL`] order. Agents are not listed:
    /// they follow the `isolate_agents` setting.
    pub bindings: Vec<ChannelBinding>,
}

/// The execution family.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum ExecMessage {
    /// UI → host. Answered with [`ExecMessage::Snapshot`] to the asking client.
    List,
    /// Host → UI. Sent to the asker on `List`, and to every client after a change.
    Snapshot(ExecSnapshot),
    /// UI → host. Write an instance, creating it when its name names none. `replaces` is the
    /// name it was opened under when it is renamed. The default instance keeps its name and kind.
    SaveInstance {
        instance: ExecInstance,
        replaces: Option<String>,
    },
    /// UI → host. Remove a named instance. Refused for the default one and for one a channel
    /// is bound to.
    DeleteInstance { name: String },
    /// UI → host. Bind a channel's default to an instance. Refused for agents.
    SetBinding { channel: Channel, instance: String },
    /// Host → UI, to the asker. An operation was refused. A human-readable sentence.
    Error { error: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_kind_fits_every_channel_and_a_password_kind_only_pty_ones() {
        let user = KindCapabilities {
            pty: true,
            pipes: true,
            ..Default::default()
        };
        assert!(Channel::ALL.iter().all(|channel| user.fits(*channel)));
        let sudo = KindCapabilities {
            interactive_auth: true,
            ..user
        };
        assert!(sudo.fits(Channel::Shells));
        assert!(!sudo.fits(Channel::Tests));
    }
}
