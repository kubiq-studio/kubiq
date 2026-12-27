//! The space family: small applications that Kubiq runs, each in a window's own list
//! (`kubiq-spaces`).
//!
//! The engine has a message set of its own, and this family carries it whole. An instance number
//! belongs to one window, so each window has an engine of its own and hears only its own events.
//! Spaces run on this machine and never on a drone, so no variant of [`crate::messages::Message`]
//! names a project: a request that needs one has it inside.

use serde::{Deserialize, Serialize};

use crate::ids::{ProjectId, SessionId};
use crate::work::{Activity, AgentId};

pub use kubiq_spaces::manifest::Manifest;
pub use kubiq_spaces::manifest_edit;
pub use kubiq_spaces::permissions;
pub use kubiq_spaces::proto::{Event, InstanceId, Request};
pub use kubiq_spaces::scopes::{SpaceRule, SpaceRules, SpaceScope};
pub use kubiq_spaces::work::{Listed, Place, TestReport, WorkOp, WorkReply};
pub use kubiq_spaces::{scopes, work};

/// Interface to host.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpacesRequest {
    /// A request of the engine. The first one starts the engine of the window.
    Engine { request: Box<Request> },
    /// What the window shows now. A space may see the current project and the state of its agents,
    /// and only the window reads that out of a conversation.
    Look { look: Look },
    /// The answer to [`SpacesEvent::Picture`]. The error is a sentence for the agent.
    Picture {
        ticket: u64,
        result: Box<Result<Picture, String>>,
    },
}

/// A picture of a space, or of one view of it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Picture {
    /// In pixels of the picture.
    pub width: u32,
    pub height: u32,
    /// The pixels of the picture for each logical pixel of the interface.
    pub scale: f32,
    /// What the picture does not show, in sentences.
    pub notes: Vec<String>,
    #[serde(with = "serde_bytes")]
    pub png: Vec<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Look {
    /// The project in front. For a linked workspace it is the project that owns it.
    pub project: Option<ProjectId>,
    pub agents: Vec<LookAgent>,
    /// The session of the window, for an agent that a space starts in it.
    pub session: Option<SessionId>,
    /// The roots that the window holds, the one in front first. An agent can start only in one of
    /// them, because the window shows no other.
    pub open: Vec<ProjectId>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LookAgent {
    pub id: AgentId,
    pub activity: Activity,
    pub model: String,
    pub context_percent: u8,
}

/// Host to interface.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpacesEvent {
    Engine {
        event: Box<Event>,
    },
    /// An agent asks the window to run this space, beside its source. The consent card is the
    /// answer of the user, so the window opens it as if the user did.
    Show {
        path: String,
        project: ProjectId,
    },
    /// An agent stops a space of its project. The window closes the tab, as the × does, and asks
    /// the engine to end the space.
    Stop {
        instance: InstanceId,
    },
    /// A space starts this agent. [`crate::messages::Message::ConversationStarted`] follows. A
    /// headless one gets no tab, and is in the lists of the agents as any other.
    Agent {
        agent: AgentId,
        headless: bool,
    },
    /// An agent asks for a picture of a space of its project. The window brings the view to the
    /// front and answers with [`SpacesRequest::Picture`] and this ticket.
    Picture {
        ticket: u64,
        instance: InstanceId,
        /// The id of a panel or of a surface. `None` is the whole space.
        view: Option<String>,
        /// The longest side of the picture, in pixels.
        max: u32,
    },
}

/// The switches of the settings: for the application, and for each project.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct SpaceSettings {
    #[serde(skip_serializing_if = "SpaceRules::is_empty")]
    pub app: SpaceRules,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub projects: std::collections::BTreeMap<ProjectId, SpaceRules>,
}

impl SpaceSettings {
    /// What holds for the space `id` in this project.
    pub fn effective(&self, project: Option<ProjectId>, id: &str) -> scopes::Effective {
        let of = project.and_then(|p| self.projects.get(&p));
        scopes::effective(&self.app, of, id)
    }

    /// Change the rules of a project, or of the application. Rules that say nothing go.
    pub fn change(&mut self, project: Option<ProjectId>, change: impl FnOnce(&mut SpaceRules)) {
        let Some(project) = project else {
            return change(&mut self.app);
        };
        let rules = self.projects.entry(project).or_default();
        change(rules);
        if rules.is_empty() {
            self.projects.remove(&project);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_that_say_nothing_leave_no_trace() {
        let mut settings = SpaceSettings::default();
        let project = ProjectId::generate();
        settings.change(Some(project), |r| r.set_enabled(None, Some(false)));
        assert!(!settings.effective(Some(project), "a.b").enabled);
        assert!(settings.effective(None, "a.b").enabled);
        settings.change(Some(project), |r| r.set_enabled(None, None));
        assert_eq!(settings, SpaceSettings::default());
    }

    /// Each host message crosses a socket too, so the engine's own encoding must survive msgpack.
    #[test]
    fn a_picture_crosses_the_wire() {
        let event = SpacesEvent::Engine {
            event: Box::new(Event::HtmlFrame {
                instance: 1,
                surface: "page".into(),
                w: 2,
                h: 3,
                png: std::sync::Arc::new(vec![0, 159, 146, 150]),
            }),
        };
        let bytes = rmp_serde::to_vec_named(&event).unwrap();
        let back: SpacesEvent = rmp_serde::from_slice(&bytes).unwrap();
        let SpacesEvent::Engine { event } = back else {
            panic!()
        };
        assert!(matches!(*event, Event::HtmlFrame { png, .. } if *png == [0, 159, 146, 150]));

        let sent = Picture {
            width: 2,
            height: 3,
            scale: 1.5,
            notes: vec!["A part is blank.".into()],
            png: vec![0, 159, 146, 150],
        };
        for result in [Ok(sent), Err("No picture.".to_string())] {
            let answer = SpacesRequest::Picture {
                ticket: 7,
                result: Box::new(result.clone()),
            };
            let bytes = rmp_serde::to_vec_named(&answer).unwrap();
            let back: SpacesRequest = rmp_serde::from_slice(&bytes).unwrap();
            let SpacesRequest::Picture {
                ticket: 7,
                result: heard,
            } = back
            else {
                panic!()
            };
            assert_eq!(*heard, result);
        }
    }
}
