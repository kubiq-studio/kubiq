//! The Kubiq agent: one agent over every open project (`D329`). Its chat is a side panel that the
//! rail opens in the mode on screen (`D345`), and a column or a chat tab of the modes that show
//! agents (`D342`).
//!
//! It is an ordinary conversation of the **system project**, which the host makes at the first use
//! and which no list shows. The first chat tab of that project holds it, so a restart brings it back
//! as it brings back any chat. The window holds the project beside the ones it lists
//! ([`crate::state::windows::WindowSlot::system`]) and points at it only for its board and its wiki
//! (`D336`).

use super::*;
use crate::state::windows::WindowSlot;
use kubiq_proto::messages::KUBIQ_DEFINITION;

/// Where the Kubiq agent is, for the surfaces that offer it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KubiqStatus {
    /// This window has its conversation.
    Here(AgentId),
    /// Another window holds the system project.
    Elsewhere,
    /// The host was asked, or the agent comes back.
    Starting,
    /// It waits for the user to restore it, because automatic restore is off.
    Stopped,
    Off,
}

impl AppState {
    /// Every project that the window keeps open: [`Self::window_projects`], and then the system
    /// project. What counts agents reads this one. What lets the user pick a project does not.
    pub fn held_projects(&self, cx: &App) -> Vec<ProjectId> {
        let mut held = self.window_projects(cx);
        held.extend(
            self.kubiq_project(cx)
                .filter(|id| self.projects.contains_key(id)),
        );
        held
    }

    fn kubiq_project(&self, cx: &App) -> Option<ProjectId> {
        WindowRegistry::read(cx).slot(self.window_id)?.system
    }

    pub(super) fn is_kubiq_project(&self, project: ProjectId, cx: &App) -> bool {
        self.kubiq_project(cx) == Some(project)
    }

    pub fn kubiq_status(&self, cx: &App) -> KubiqStatus {
        if let Some(agent) = self.kubiq_agent(cx) {
            return KubiqStatus::Here(agent);
        }
        if self.kubiq_elsewhere(cx).is_some() {
            return KubiqStatus::Elsewhere;
        }
        if self.stats.kubiq.waiting || self.stats.kubiq.wake {
            return KubiqStatus::Starting;
        }
        match self.stopped_kubiq_agent(cx) {
            Some(_) => KubiqStatus::Stopped,
            None => KubiqStatus::Off,
        }
    }

    /// Whether the side panel of the agent is where this conversation is read.
    pub fn in_kubiq_panel(&self, agent: AgentId, cx: &App) -> bool {
        self.kubiq_agent(cx) == Some(agent) && self.holds_kind(&PanelKind::KubiqAgent, cx)
    }

    /// Whether that panel is on screen now.
    pub fn kubiq_panel_shown(&self, cx: &App) -> bool {
        self.panels
            .get(&PanelKind::KubiqAgent)
            .is_some_and(|panel| dock::on_screen(&self.dock, panel, cx))
    }

    /// The rail's entry: open the panel in the mode on screen, or close it there.
    pub fn toggle_kubiq_panel(&mut self, cx: &mut Context<Self>) {
        if self.kubiq_panel_shown(cx) {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::KubiqAgent));
            cx.notify();
        } else {
            self.show_kubiq_agent(cx);
        }
    }

    /// The Kubiq agent, if this window has it.
    pub fn kubiq_agent(&self, cx: &App) -> Option<AgentId> {
        self.kubiq_conversation(cx).map(|it| it.id)
    }

    pub fn kubiq_conversation(&self, cx: &App) -> Option<&Conversation> {
        let open = self.projects.get(&self.kubiq_project(cx)?)?;
        let attached = open.chats.iter().find_map(|tab| tab.attached);
        attached
            .and_then(|id| open.conversations.get(&id))
            // One that runs with no chat tab is still the Kubiq agent, and not a reason to start
            // a second one.
            .or_else(|| {
                open.work
                    .agents
                    .iter()
                    .filter(|it| it.parent.is_none())
                    .filter(|it| it.definition.as_deref() == Some(KUBIQ_DEFINITION))
                    .find_map(|it| open.conversations.get(&it.id))
            })
    }

    /// The conversation that waits for the user to restore it, because automatic restore is off.
    pub fn stopped_kubiq_agent(&self, cx: &App) -> Option<AgentId> {
        let open = self.projects.get(&self.kubiq_project(cx)?)?;
        let agent = open.chats.iter().find_map(|tab| tab.attached)?;
        open.stopped_chats.contains(&agent).then_some(agent)
    }

    /// The other window that holds the system project. A project is open in one window at a time.
    pub fn kubiq_elsewhere<'a>(&self, cx: &'a App) -> Option<&'a WindowSlot> {
        WindowRegistry::read(cx)
            .windows
            .iter()
            .find(|slot| slot.id != self.window_id && slot.system.is_some())
    }

    /// Show the agent in its side panel, in the mode on screen.
    pub fn show_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::KubiqAgent));
        self.stats.kubiq.error = None;
        self.open_kubiq_agent(cx);
        cx.notify();
    }

    /// Show the agent in the mode on screen: its card in **All Teams**, a column in the modes of
    /// columns, and the side panel in every other one.
    fn reveal_kubiq_agent(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        match self.workbench.rail_mode {
            RailMode::TEAMS_ALL => self.select_in_teams(TeamsSelection::Agent(agent), cx),
            mode if mode.is_columns() => self.reveal_agent(agent, cx),
            _ => self.show_kubiq_agent(cx),
        }
    }

    /// The one gesture on the agent: show it if it runs, go to the window that has it, or bring it
    /// back or start it, and show it when it arrives.
    pub fn wake_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        match self.kubiq_status(cx) {
            KubiqStatus::Here(agent) => self.reveal_kubiq_agent(agent, cx),
            KubiqStatus::Elsewhere => self.show_kubiq_agent_elsewhere(cx),
            KubiqStatus::Starting => {
                self.stats.kubiq.reveal = true;
                // The panel may have asked for the project alone. Then this click is the start.
                self.stats.kubiq.wake |= self.kubiq_project(cx).is_none();
            }
            KubiqStatus::Stopped => {
                self.stats.kubiq.reveal = true;
                self.restore_kubiq_agent(cx);
            }
            KubiqStatus::Off => {
                self.stats.kubiq.reveal = true;
                self.start_kubiq_agent(cx);
            }
        }
        cx.notify();
    }

    /// The first row of the **New agent** dialog: show the agent in its side panel and start it.
    /// `prompt` is what the user typed there. It becomes the draft, so nothing typed is lost.
    pub fn pick_kubiq_agent(&mut self, prompt: String, cx: &mut Context<Self>) {
        if self.kubiq_elsewhere(cx).is_some() {
            self.show_kubiq_agent_elsewhere(cx);
            return;
        }
        if !prompt.trim().is_empty() {
            self.stats.kubiq.draft = Some(prompt);
            if let Some(agent) = self.kubiq_agent(cx) {
                self.settle_kubiq_draft(agent, cx);
            }
        }
        self.show_kubiq_agent(cx);
        match self.kubiq_status(cx) {
            KubiqStatus::Here(_) | KubiqStatus::Elsewhere => {}
            // The panel asked for the project alone.
            KubiqStatus::Starting => self.stats.kubiq.wake |= self.kubiq_project(cx).is_none(),
            KubiqStatus::Stopped => self.restore_kubiq_agent(cx),
            KubiqStatus::Off => self.start_kubiq_agent(cx),
        }
    }

    /// A draft that the agent already has stays.
    fn settle_kubiq_draft(&mut self, agent: AgentId, cx: &App) {
        let Some(draft) = self.stats.kubiq.draft.take() else {
            return;
        };
        if let Some(open) = self
            .kubiq_project(cx)
            .and_then(|id| self.projects.get_mut(&id))
            && let Some(conversation) = open.conversations.get_mut(&agent)
            && conversation.draft.is_empty()
        {
            conversation.draft = draft;
        }
    }

    /// Open the settings page of the agent (`D345`).
    pub fn open_kubiq_settings(&mut self, cx: &mut Context<Self>) {
        let page = SettingsSection(crate::ext::ids::KUBIQ_AGENT);
        if self.workbench.settings.open {
            self.set_settings_nav(page, cx);
        } else {
            // Opening Settings runs the arrival of this page.
            self.workbench.settings.nav = page;
            self.toggle_settings(cx);
        }
    }

    /// Whether the settings page of the agent is the section of the application settings.
    pub(super) fn on_kubiq_settings(&self) -> bool {
        self.workbench.settings.nav == SettingsSection(crate::ext::ids::KUBIQ_AGENT)
    }

    /// The page is on screen: get what its form offers, and the definition. The host writes the
    /// definition when there is none. It is always the host of this machine, so Settings goes to
    /// that host.
    pub(crate) fn on_show_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        self.bus.set_active(HostRef::Local);
        self.workbench.settings.definition_form = None;
        self.workbench.settings.kubiq_written = None;
        self.workbench.settings.detail = Default::default();
        for ask in [
            Message::ListAccounts,
            Message::ListAgentTypes,
            Message::ListMcps,
            Message::ListPolicies,
            Message::EnsureKubiqDefinition { reset: false },
        ] {
            self.bus.send(ask);
        }
        self.on_show_catalog(cx);
    }

    /// Write the built-in definition over the stored one, once the page confirmed it.
    pub fn reset_kubiq_definition(&mut self, cx: &mut Context<Self>) {
        self.workbench.settings.errors.clear();
        self.workbench.settings.detail.confirm_delete = false;
        self.workbench.settings.kubiq_written = Some("The default settings are back.");
        self.bus.send_to(
            HostRef::Local,
            Message::EnsureKubiqDefinition { reset: true },
        );
        cx.notify();
    }

    /// A list of definitions replaced `before`. True when the settings page of the agent keeps its
    /// form: the definition is the same, or the form has changes and the page wrote nothing.
    pub(super) fn settle_kubiq_definition(
        &mut self,
        before: &[AgentDefinition],
        cx: &Context<Self>,
    ) -> bool {
        if !self.workbench.settings.open || !self.on_kubiq_settings() {
            return false;
        }
        let kubiq =
            |list: &[AgentDefinition]| list.iter().find(|it| it.id == KUBIQ_DEFINITION).cloned();
        let settings = &self.workbench.settings;
        let found = kubiq(&settings.definitions);
        let changed = self.definition_form_values(cx) != settings.detail.snapshot;
        if settings.definition_form.is_some()
            && settings.kubiq_written.is_none()
            && (changed || found == kubiq(before))
        {
            return true;
        }
        self.workbench.settings.kubiq_found = found;
        false
    }

    /// Open the form of the settings page on the definition that arrived.
    pub(super) fn fill_kubiq_definition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(definition) = self.workbench.settings.kubiq_found.take() else {
            return;
        };
        self.open_definition_form(Some(definition), None, window, cx);
        if let Some(text) = self.workbench.settings.kubiq_written.take() {
            self.workbench.settings.errors.insert(
                SettingsSection(crate::ext::ids::KUBIQ_AGENT),
                crate::state::settings::Notice::new(crate::state::settings::Status::Ok, text),
            );
        }
    }

    /// Show the board or the wiki of the Kubiq agent. The window points at the system project until
    /// another mode is entered. False when this window does not hold that project.
    pub fn show_kubiq_place(&mut self, mode: RailMode, cx: &mut Context<Self>) -> bool {
        let Some(project) = self.kubiq_project(cx) else {
            return false;
        };
        if self.project(cx) != Some(project) {
            // Entering a project restores its own mode, so that is where the mode is said.
            if let Some(open) = self.projects.get_mut(&project) {
                open.prefs.rail_mode = mode;
            }
            let id = self.window_id;
            self.drop_nav_off_project(Some(project));
            cx.global_mut::<WindowRegistry>().point_at_system(id, true);
            self.send_record(Message::OpenedProject {
                project_id: project,
            });
            self.sync_projects(cx);
            self.close_menu(cx);
            self.note_move();
        }
        self.set_rail_mode(mode, cx);
        true
    }

    /// The window enters `mode`: point it back at the user's own project, unless the mode is one
    /// that shows a place of the Kubiq agent.
    pub(super) fn leave_kubiq_project(&mut self, mode: RailMode, cx: &mut Context<Self>) {
        let on = self
            .project(cx)
            .is_some_and(|project| self.is_kubiq_project(project, cx));
        if !on || mode == RailMode::TASKS || mode == RailMode::KB {
            return;
        }
        let id = self.window_id;
        cx.global_mut::<WindowRegistry>().point_at_system(id, false);
        if let Some(project) = self.project(cx) {
            self.send_record(Message::OpenedProject {
                project_id: project,
            });
        }
        self.sync_projects(cx);
    }

    /// Go to the window that has the agent.
    pub fn show_kubiq_agent_elsewhere(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.kubiq_elsewhere(cx).map(|slot| slot.id) else {
            return;
        };
        if let Some(view) = OpenWindows::get(cx, id) {
            view.update(cx, |state, cx| state.show_kubiq_agent(cx));
            focus_window(id, cx);
        }
    }

    /// The panel is on screen: get the project of the agent, unless a window has it. An error stays
    /// until the user acts.
    pub(super) fn open_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        if self.kubiq_project(cx).is_none()
            && self.kubiq_elsewhere(cx).is_none()
            && self.stats.kubiq.error.is_none()
        {
            self.ask_kubiq_agent(false, cx);
        }
    }

    pub fn start_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        if self.kubiq_agent(cx).is_some() {
            return;
        }
        let held = self.kubiq_project(cx).is_some();
        // The window has no project yet, so the start waits for it.
        self.stats.kubiq.wake = !held;
        self.ask_kubiq_agent(held, cx);
    }

    /// The preferences of the system project arrived, and with them the chat it was left with. A
    /// chat that comes back by itself needs nothing.
    pub(super) fn wake_restored_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.stats.kubiq.wake) || self.kubiq_agent(cx).is_some() {
            return;
        }
        if self.stopped_kubiq_agent(cx).is_some() {
            self.restore_kubiq_agent(cx);
            return;
        }
        let comes_back = self
            .kubiq_project(cx)
            .and_then(|id| self.projects.get(&id))
            .is_some_and(|open| open.chats.iter().any(|tab| tab.attached.is_some()));
        if !comes_back {
            self.ask_kubiq_agent(true, cx);
        }
    }

    pub fn restore_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        if let (Some(project), Some(agent)) = (self.kubiq_project(cx), self.stopped_kubiq_agent(cx))
        {
            self.restore_stopped_chat_in(project, agent, cx);
        }
    }

    /// Always the host of this machine: its agent works with the projects that this window holds.
    fn ask_kubiq_agent(&mut self, start: bool, cx: &mut Context<Self>) {
        if self.stats.kubiq.waiting {
            return;
        }
        self.stats.kubiq.waiting = true;
        self.stats.kubiq.error = None;
        self.bus
            .send_to(HostRef::Local, Message::OpenKubiqAgent { start });
        cx.notify();
    }

    pub(super) fn kubiq_agent_answered(
        &mut self,
        project: Option<ProjectId>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.stats.kubiq.waiting = false;
        if let Some(error) = &error {
            tracing::warn!("the Kubiq agent did not start: {error}");
            self.stats.kubiq.wake = false;
            self.stats.kubiq.reveal = false;
        }
        self.stats.kubiq.error = error;
        let id = self.window_id;
        if let Some(project) = project
            && self.kubiq_project(cx).is_none()
        {
            cx.global_mut::<WindowRegistry>().hold_in(id, project);
            self.sync_projects(cx);
        }
        cx.notify();
    }

    /// Make a conversation of the system project the Kubiq agent. **Close** removes the chat tab with
    /// the conversation, so this one makes a tab when there is none.
    pub(super) fn show_as_kubiq_agent(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let Some(project) = self.kubiq_project(cx) else {
            return;
        };
        if let Some(open) = self.projects.get_mut(&project)
            && teams::reuse_or_mint_chat(open).is_some()
            && let Some(tab) = open.chats.first_mut()
        {
            tab.attached = Some(agent);
        }
        self.stats.kubiq.waiting = false;
        self.stats.kubiq.wake = false;
        self.settle_kubiq_draft(agent, cx);
        self.remember(project, cx);
        if std::mem::take(&mut self.stats.kubiq.reveal) {
            self.reveal_kubiq_agent(agent, cx);
        }
        cx.notify();
    }
}
