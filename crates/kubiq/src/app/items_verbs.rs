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
    /// Send a verb and close its dialog. The item is marked until the answer.
    pub(super) fn ask_verb(
        &mut self,
        at: ItemRef,
        request: impl FnOnce(TaskSrcQueryId, ItemRef) -> ProvidersRequest,
    ) {
        self.items.dialog = None;
        self.items.refused.remove(&at);
        self.ask_providers(Ask::Items(ItemsAsk::Verb(at.clone())), |ask| {
            request(ask, at)
        });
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
                self.ask_verb(at, |ask, item| ProvidersRequest::BreakDown { ask, item })
            }
            Verb::OpenPull => self.open_pull_for(at, window, cx),
            Verb::Finish => self.open_finish(at, window, cx),
        }
        cx.notify();
    }

    pub fn update_item_workspace(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        self.ask_verb(at, |ask, item| ProvidersRequest::Update { ask, item });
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

    pub(super) fn apply_verb(
        &mut self,
        ask: ItemsAsk,
        event: ProvidersEvent,
        cx: &mut Context<Self>,
    ) {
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
            (ItemsAsk::CopyDiff(task), ProvidersEvent::CopyDiff { fields, .. }) => {
                match &mut self.items.dialog {
                    Some(ItemsDialog::Copy(held)) if held.task == task => held.fill(fields),
                    Some(ItemsDialog::Changed {
                        task: held,
                        fields: slot,
                    }) if *held == task => *slot = Some(fields),
                    _ => {}
                }
            }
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

    /// The newest running agent of a workspace that this window holds.
    pub fn workspace_agent(&self, root: ProjectId) -> Option<(AgentId, &Conversation)> {
        self.projects
            .get(&root)?
            .conversations
            .iter()
            .filter(|(_, held)| held.running())
            .max_by_key(|(id, _)| **id)
            .map(|(id, held)| (*id, held))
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
            && let Some((agent, _)) = self.workspace_agent(root)
        {
            self.prompt_or_hold(root, agent, start.prompt);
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
