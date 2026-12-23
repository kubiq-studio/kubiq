//! The verbs at a work item, the copies and the missions of the board, and an agent that gets an
//! item or a review as its task.

use super::*;

use kubiq_proto::ids::{ProjectId, TaskId, TaskSrcQueryId};
use kubiq_proto::providers::{ItemRef, ItemView, Note, ProvidersEvent, ProvidersRequest, Way};

use crate::state::items::{AgentStart, ItemsAsk, WorkTab, context_text};
use crate::state::items_dialogs::{CopyDialog, ItemsDialog, Verb};
use crate::state::new_agent::{NewAgentOpen, WorkspacePick};
use crate::state::providers::Ask;
use crate::state::settings::Status as Tone;

/// The tools an agent has for the item and the review of its workspace.
const ITEM_TOOLS: &str = "kubiq-items";

impl AppState {
    /// Send a verb. The item is marked until the answer. `None` when another change of the item is
    /// on its way.
    pub(super) fn ask_verb(
        &mut self,
        at: ItemRef,
        request: impl FnOnce(TaskSrcQueryId, ItemRef) -> ProvidersRequest,
        cx: &mut Context<Self>,
    ) -> Option<TaskSrcQueryId> {
        if self.item_busy(&at, cx) {
            return None;
        }
        self.items.refused.remove(&at);
        let ask = Ask::Items(ItemsAsk::Verb(at.clone()));
        Some(self.ask_providers(ask, |ask| request(ask, at)))
    }

    /// Send the verb of the dialog that is open. The dialog waits for its end.
    pub(super) fn ask_from_dialog(
        &mut self,
        at: ItemRef,
        request: impl FnOnce(TaskSrcQueryId, ItemRef) -> ProvidersRequest,
        cx: &mut Context<Self>,
    ) {
        if let Some(ask) = self.ask_verb(at, request, cx) {
            self.items.dialog_refused = None;
            self.items.dialog_ask = Some(ask);
        }
    }

    /// The first button of an item: work on it, or go to the work.
    pub fn work_or_resume(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        let Some(view) = self.items.known.get(&at) else {
            return;
        };
        let held = view.activity.clone();
        // A copy with no workspace has nothing to go to but its card.
        if held.workspace.is_none() && held.task.is_none() {
            let way = self.providers.work.way;
            self.open_work_on(at, way, cx);
            return;
        }
        if let Some(root) = held.workspace {
            self.switch_workspace(root, cx);
        }
        if let Some(task) = held.task {
            match held.way {
                Some(Way::LocalSteps) => self.open_mission_panel(task, cx),
                _ => {
                    self.show_work_tab(WorkTab::Tasks, cx);
                    self.select_task(task, cx);
                }
            }
        }
    }

    pub fn run_item_verb(
        &mut self,
        at: ItemRef,
        verb: Verb,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        match verb {
            Verb::Work(way) => self.open_work_on(at, way, cx),
            Verb::BreakDown => {
                self.ask_verb(
                    at,
                    |ask, item| ProvidersRequest::BreakDown { ask, item },
                    cx,
                );
            }
            Verb::OpenPull => self.open_pull_for(at, window, cx),
            Verb::Finish => self.open_finish(at, window, cx),
        }
        cx.notify();
    }

    pub fn update_item_workspace(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        self.ask_verb(at, |ask, item| ProvidersRequest::Update { ask, item }, cx);
        cx.notify();
    }

    /// What a verb did, one line for each part. The tone is the worst part's.
    pub(super) fn say_notes(&mut self, notes: &[Note], cx: &mut Context<Self>) {
        if notes.is_empty() {
            return;
        }
        let tone = if notes.iter().all(|note| note.ok) {
            Tone::Ok
        } else {
            Tone::Warning
        };
        let text: Vec<&str> = notes.iter().map(|note| note.text.as_str()).collect();
        self.toast(tone, &text.join(" "), cx);
    }

    /// *Finish* did not do everything. The dialog stays, with the notes and what is left. `false`
    /// for another dialog, and when there is nothing left to try.
    fn keep_finish(&mut self, notes: &[Note], cx: &App) -> bool {
        if notes.iter().all(|note| note.ok) {
            return false;
        }
        let comment = self.dialog_text(cx).1;
        let Some(ItemsDialog::Finish(held)) = &self.items.dialog else {
            return false;
        };
        let mut held = held.clone();
        let Some(view) = self.items.known.get(&held.item) else {
            return false;
        };
        if !held.keep_rest(view, &comment, notes) {
            return false;
        }
        self.items.dialog = Some(ItemsDialog::Finish(held));
        let notes: Vec<&str> = notes.iter().map(|note| note.text.as_str()).collect();
        self.items.dialog_refused = Some(notes.join(" "));
        true
    }

    pub(super) fn apply_verb(
        &mut self,
        id: TaskSrcQueryId,
        ask: ItemsAsk,
        event: ProvidersEvent,
        cx: &mut Context<Self>,
    ) {
        if self.items.dialog_ask == Some(id) {
            self.items.dialog_ask = None;
            match &event {
                ProvidersEvent::Refused { why, .. } => {
                    self.items.dialog_refused = Some(why.to_string())
                }
                ProvidersEvent::Done { notes, .. } if self.keep_finish(notes, cx) => {
                    cx.notify();
                    return;
                }
                _ => self.close_items_dialog(cx),
            }
        }
        match (ask, event) {
            (
                ItemsAsk::Verb(_) | ItemsAsk::Copy(_) | ItemsAsk::Made,
                ProvidersEvent::Done { notes, pull, .. },
            ) => {
                self.say_notes(&notes, cx);
                if let Some(pull) = pull {
                    self.pulls.asked = None;
                    self.open_pull_tab(pull, cx);
                }
            }
            (
                ItemsAsk::CopyDiff(task),
                ProvidersEvent::CopyDiff {
                    fields,
                    owners,
                    revision,
                    whose,
                    ..
                },
            ) => match &mut self.items.dialog {
                Some(ItemsDialog::Copy(held)) if held.task == task => {
                    held.owners = owners;
                    held.revision = revision;
                    held.whose = whose;
                    held.fill(fields)
                }
                Some(ItemsDialog::Changed {
                    task: held,
                    fields: slot,
                }) if *held == task => *slot = Some(fields),
                _ => {}
            },
            (ask, ProvidersEvent::Refused { why, .. }) => {
                let why = why.to_string();
                self.toast(Tone::Error, &why, cx);
                match ask {
                    // The verb is not one write, so the mark says what was refused and no field.
                    ItemsAsk::Verb(at) => {
                        self.ask_item(at);
                    }
                    ItemsAsk::CopyDiff(_) => self.items.dialog = None,
                    _ => {}
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // ── the board ───────────────────────────────────────────────────

    fn ask_copy_diff(&mut self, task: TaskId) {
        self.ask_providers(Ask::Items(ItemsAsk::CopyDiff(task)), |ask| {
            ProvidersRequest::CopyDiff { ask, task }
        });
    }

    pub fn open_item_changed(&mut self, task: TaskId, cx: &mut Context<Self>) {
        self.show_items_dialog(ItemsDialog::Changed { task, fields: None }, cx);
        self.ask_copy_diff(task);
    }

    pub fn open_copy_dialog(&mut self, task: TaskId, cx: &mut Context<Self>) {
        self.show_items_dialog(ItemsDialog::Copy(CopyDialog::new(task)), cx);
        self.ask_copy_diff(task);
    }

    pub fn open_publish_task(&mut self, task: TaskId, cx: &mut Context<Self>) {
        if let Some(provider) = self.trackers().first().copied() {
            self.show_items_dialog(ItemsDialog::Publish { task, provider }, cx);
        }
    }

    /// Show the item behind a card in the preview of the work items.
    pub fn show_task_item(&mut self, task: TaskId, cx: &mut Context<Self>) {
        if let Some(at) = self.item_of_task(task) {
            self.show_work_tab(WorkTab::Items, cx);
            self.pick_item(at, cx);
        }
    }

    // ── agents ──────────────────────────────────────────────────────

    /// The newest running agent of a workspace that this window has, with the root that holds its
    /// conversation. An agent of a workspace that is not on screen can be held by the project's
    /// own root: then its session names the workspace.
    pub fn workspace_agent(
        &self,
        root: ProjectId,
        cx: &App,
    ) -> Option<(ProjectId, AgentId, &Conversation)> {
        let registry = WindowRegistry::read(cx);
        let workspaces = registry
            .project(registry.project_of(root))
            .map(|held| held.record.workspaces.as_slice())
            .unwrap_or_default();
        let place = |holder: ProjectId, open: &OpenProject, agent: AgentId| {
            let work = &open.work;
            work.agent(agent)
                .and_then(|one| work.sessions.iter().find(|held| held.id == one.session))
                .filter(|session| session.worktree)
                .and_then(|session| {
                    workspaces.iter().find(|one| {
                        one.name == session.name
                            || (!session.branch.is_empty()
                                && one.branch.as_deref() == Some(session.branch.as_str()))
                    })
                })
                .map_or(holder, |one| one.id)
        };
        self.projects
            .iter()
            .flat_map(|(holder, open)| {
                let held = open.conversations.iter();
                held.map(move |(id, one)| (*holder, open, *id, one))
            })
            .filter(|(holder, open, id, one)| one.running() && place(*holder, open, *id) == root)
            .max_by_key(|(_, _, id, _)| *id)
            .map(|(holder, _, id, one)| (holder, id, one))
    }

    /// Items as context: the New agent dialog opens with them in its first prompt, and the user
    /// writes the task above them.
    pub(super) fn give_items_as_context(
        &mut self,
        picks: &[ItemRef],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<(String, &ItemView)> = picks
            .iter()
            .filter_map(|at| self.items.known.get(at))
            .map(|view| (self.item_key(view), view))
            .collect();
        let prompt = format!("\n\n{}", context_text(&items));
        self.start_agent_with(
            AgentStart {
                workspace: None,
                prompt,
            },
            window,
            cx,
        );
    }

    /// An agent start that a message asked for. It waits for a frame, because it needs the window.
    pub(super) fn settle_agent_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A workspace that was just made arrives in its own message.
        if let Some(root) = self.items.start.as_ref().and_then(|start| start.workspace)
            && WindowRegistry::read(cx)
                .project(WindowRegistry::read(cx).project_of(root))
                .is_none()
        {
            return;
        }
        if let Some(start) = self.items.start.take() {
            self.start_agent_with(start, window, cx);
        }
    }

    /// Give a text to the agent that runs in the workspace. With none, the New agent dialog opens
    /// there with the text as its first prompt.
    fn start_agent_with(&mut self, start: AgentStart, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = start.workspace
            && let Some((holder, agent, _)) = self.workspace_agent(root, cx)
        {
            self.prompt_or_hold(holder, agent, start.prompt);
            self.toast(Tone::Ok, "The agent of the workspace has the task", cx);
            return;
        }
        self.open_new_agent(
            NewAgentOpen {
                initial_prompt: Some(start.prompt),
                mcps: vec![ITEM_TOOLS.to_string()],
                ..NewAgentOpen::default()
            },
            window,
            cx,
        );
        self.aim_start(NewAgentSurface::Chat, cx);
        if let Some(root) = start.workspace {
            self.pick_new_agent_workspace(WorkspacePick::Root(root), window, cx);
        }
    }
}
