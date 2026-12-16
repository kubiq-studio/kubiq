//! The discovery family on the window's side: the start dialog, the person's acts on the draft,
//! and what the host says about it (`state::discovery`, `ui::discovery`).
//!
//! The discovery's agent is an ordinary conversation. The view draws it in a chat tab of its own
//! that is not docked: the tab is minted at Start and attached when `ConversationStarted` lands,
//! through `pending_chat_attach`, the way a chat strip's `+` is.

use gpui::{Context, Window};
use kubiq_proto::discovery::{AgentPick, DiscoveryEvent, DiscoveryRequest};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;

use super::AppState;
use crate::state::PanelKind;
use crate::state::discovery::StartForm;
use crate::state::dock::ChatId;
use crate::state::settings::Status;

impl AppState {
    /// Ask the host something about a project's discovery.
    pub fn discovery_send(&self, project_id: ProjectId, request: DiscoveryRequest) {
        self.bus.send(Message::Discovery {
            project_id,
            request,
        });
    }

    /// Ask for a project's draft, once: a panel draw calls it.
    pub fn discovery_load(&self, project_id: ProjectId) {
        if self.discovery.asked.borrow_mut().insert(project_id) {
            self.discovery_send(project_id, DiscoveryRequest::GetDraft);
        }
    }

    /// Raise the start dialog for the project on screen. `only` ticks one section alone: a stale
    /// signal's.
    pub fn open_discovery_form(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let draft = self.discovery.drafts.get(&project);
        let mut form = StartForm::new(project, draft, only);
        // The only agent that can hold a conversation, when there is one.
        let agents = self.discovery_agents();
        if agents.len() == 1 {
            form.agent = Some(agents[0].0.clone());
        }
        self.discovery.form = Some(form);
        cx.notify();
    }

    pub fn close_discovery_form(&mut self, cx: &mut Context<Self>) {
        self.discovery.form = None;
        cx.notify();
    }

    /// The agents a discovery may start, as `(harness id, label)`: installed, with a structured
    /// conversation, because the view draws its chat panel.
    pub fn discovery_agents(&self) -> Vec<(String, String)> {
        self.workbench
            .agent_types
            .iter()
            .filter(|info| info.chat && info.available)
            .map(|info| (info.id.clone(), info.label.clone()))
            .collect()
    }

    pub fn pick_discovery_agent(&mut self, ix: usize, cx: &mut Context<Self>) {
        let agents = self.discovery_agents();
        if let (Some(form), Some((id, _))) = (self.discovery.form.as_mut(), agents.get(ix)) {
            form.agent = Some(id.clone());
        }
        cx.notify();
    }

    pub fn toggle_discovery_section(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some((_, _, ticked)) = self
            .discovery
            .form
            .as_mut()
            .and_then(|form| form.sections.get_mut(ix))
        {
            *ticked = !*ticked;
        }
        cx.notify();
    }

    /// Start the discovery the dialog describes, and open its view.
    pub fn start_discovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.discovery.form.clone() else {
            return;
        };
        if form.blocked().is_some() || self.project(cx) != Some(form.project) {
            return;
        }
        let Some(agent_type) = form.agent.clone() else {
            return;
        };
        let prompt = self.discovery_prompt.read(cx).value().trim().to_string();
        let agent_id = AgentId::generate();
        // The view's own chat tab, attached when the conversation starts.
        if let Some(chat) = self.open_chat_tab(cx) {
            self.discovery.chats.insert(form.project, chat);
            self.pending_chat_attach = Some(chat);
        }
        self.discovery_send(
            form.project,
            DiscoveryRequest::Start {
                agent: AgentPick {
                    agent_id,
                    session_id: self.session,
                    agent_type,
                    account: None,
                    definition: None,
                    model: None,
                    thinking: None,
                    mode: None,
                },
                sections: form.picked(),
                prompt,
            },
        );
        self.discovery.notice.remove(&form.project);
        self.discovery.form = None;
        self.reveal_kind(PanelKind::Discovery, window, cx);
    }

    /// Bring the discovery view on screen, its chat bound to the draft's agent.
    pub fn reveal_discovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.discovery_load(project);
            self.discovery_bind_chat(project, cx);
        }
        self.reveal_kind(PanelKind::Discovery, window, cx);
    }

    /// The discovery view's chat tab: the one minted at Start, else one attached now to the
    /// draft's agent, when the window holds that conversation.
    fn discovery_bind_chat(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        // A chat tab is minted in the project on screen.
        if self.project(cx) != Some(project) {
            return;
        }
        let Some(agent) = self
            .discovery
            .drafts
            .get(&project)
            .and_then(|draft| draft.agent.as_ref())
            .map(|pick| pick.agent_id)
        else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.conversations.contains_key(&agent) {
            return;
        }
        let held = self
            .discovery
            .chats
            .get(&project)
            .is_some_and(|chat| open.chats.iter().any(|tab| tab.id == *chat));
        if held {
            return;
        }
        if let Some(chat) = self.open_chat_tab(cx) {
            self.discovery.chats.insert(project, chat);
            self.attach_chat(chat, Some(agent), cx);
        }
    }

    /// The chat tab the discovery view of the project on screen draws.
    pub fn discovery_chat(&self, cx: &gpui::App) -> Option<ChatId> {
        let project = self.project(cx)?;
        let chat = *self.discovery.chats.get(&project)?;
        self.open_project(cx)?
            .chats
            .iter()
            .any(|tab| tab.id == chat)
            .then_some(chat)
    }

    /// Put the keyboard in the discovery chat's composer, to answer the agent's question.
    pub fn focus_discovery_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.discovery_chat(cx) else {
            return;
        };
        let slot = self
            .open_project(cx)
            .and_then(|open| open.chats.iter().find(|tab| tab.id == chat))
            .map(|tab| tab.slot);
        if let Some(input) = slot.and_then(|slot| self.column_inputs.get(slot).cloned()) {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    /// A person's act on the draft of the project on screen.
    pub fn discovery_act(&mut self, request: DiscoveryRequest, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.discovery_send(project, request);
        }
    }

    /// The discovery family. Answers with the message when it is not this family's.
    pub(super) fn receive_discovery(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        let Message::DiscoveryEvent { project_id, event } = message else {
            return Some(message);
        };
        match *event {
            DiscoveryEvent::Draft(Some(draft)) => {
                self.discovery.drafts.insert(project_id, *draft);
                // An open view binds its chat as soon as it knows the draft's agent.
                if self.panels.contains_key(&PanelKind::Discovery) {
                    self.discovery_bind_chat(project_id, cx);
                }
            }
            DiscoveryEvent::Draft(None) => {
                self.discovery.drafts.remove(&project_id);
            }
            DiscoveryEvent::Tried { .. } => {}
            DiscoveryEvent::Saved { written, error } => {
                let notice = match error {
                    Some(error) => (Status::Error, format!("Save failed: {error}")),
                    None => {
                        let count: usize = written.iter().map(|(_, n)| n).sum();
                        (Status::Ok, format!("Saved {count} items."))
                    }
                };
                self.discovery.notice.insert(project_id, notice);
                // The tests configuration is what a save wrote.
                self.tests_load(project_id, true);
            }
            DiscoveryEvent::Refused { reason } => {
                // A refused start leaves no conversation to attach the view's chat tab to.
                let chat = self.discovery.chats.get(&project_id).copied();
                if chat.is_some() && self.pending_chat_attach == chat {
                    self.pending_chat_attach = None;
                }
                self.discovery
                    .notice
                    .insert(project_id, (Status::Error, reason));
            }
        }
        cx.notify();
        None
    }
}
