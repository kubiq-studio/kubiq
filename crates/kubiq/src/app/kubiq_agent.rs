//! The Kubiq agent: one agent over every open project, on a page of the Dashboard (`D322`).
//!
//! It is an ordinary conversation of the **system project**, which the host makes at the first use
//! and which no list shows. The first chat tab of that project holds it, so a restart brings it back
//! as it brings back any chat. The window holds the project beside the ones it lists
//! ([`crate::state::windows::WindowSlot::system`]) and points at it only for its board and its wiki
//! (`D329`).

use super::*;
use crate::state::windows::WindowSlot;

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

    pub fn holds_kubiq_project(&self, cx: &App) -> bool {
        self.kubiq_project(cx).is_some()
    }

    /// The conversation on the page, if this window has it.
    pub fn kubiq_agent(&self, cx: &App) -> Option<AgentId> {
        self.kubiq_conversation(cx).map(|it| it.id)
    }

    pub fn kubiq_conversation(&self, cx: &App) -> Option<&Conversation> {
        let open = self.projects.get(&self.kubiq_project(cx)?)?;
        open.conversations.get(&open.chats.first()?.attached?)
    }

    /// The conversation that waits for the user to restore it, because automatic restore is off.
    pub fn stopped_kubiq_agent(&self, cx: &App) -> Option<AgentId> {
        let open = self.projects.get(&self.kubiq_project(cx)?)?;
        let agent = open.chats.first()?.attached?;
        open.stopped_chats.contains(&agent).then_some(agent)
    }

    /// The other window that holds the system project. A project is open in one window at a time.
    pub fn kubiq_elsewhere<'a>(&self, cx: &'a App) -> Option<&'a WindowSlot> {
        WindowRegistry::read(cx)
            .windows
            .iter()
            .find(|slot| slot.id != self.window_id && slot.system.is_some())
    }

    /// Go to the page.
    pub fn show_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        self.set_rail_mode(RailMode::CONTROL, cx);
        self.set_stats_tab(StatsTab::Kubiq, cx);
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

    /// The page is on screen: get its project, unless a window has it.
    pub(super) fn open_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        if self.kubiq_project(cx).is_none() && self.kubiq_elsewhere(cx).is_none() {
            self.ask_kubiq_agent(false, cx);
        }
    }

    pub fn start_kubiq_agent(&mut self, cx: &mut Context<Self>) {
        if self.kubiq_agent(cx).is_none() {
            // With no project yet, the first ask failed, and this one tries again.
            self.ask_kubiq_agent(self.kubiq_project(cx).is_some(), cx);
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
        self.stats.kubiq = KubiqPage {
            waiting: true,
            error: None,
        };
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
        self.stats.kubiq = KubiqPage {
            waiting: false,
            error,
        };
        let id = self.window_id;
        if let Some(project) = project
            && self.kubiq_project(cx).is_none()
        {
            cx.global_mut::<WindowRegistry>().hold_in(id, project);
            self.sync_projects(cx);
        }
        cx.notify();
    }

    /// Put a conversation of the system project on the page.
    pub(super) fn show_as_kubiq_agent(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let Some(project) = self.kubiq_project(cx) else {
            return;
        };
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(tab) = open.chats.first_mut()
        {
            tab.attached = Some(agent);
        }
        self.remember(project, cx);
        cx.notify();
    }
}
