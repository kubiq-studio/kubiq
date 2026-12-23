//! The project providers of the project on screen: asking, and routing each answer.
//!
//! Every question goes out through [`AppState::ask_providers`], which remembers who asked. Every
//! answer comes back through [`AppState::receive_providers`] and goes to that asker. An answer that
//! nobody waits for, and one of another project, is dropped.

use super::*;

use kubiq_proto::ids::{BindingId, TaskSrcQueryId};
use kubiq_proto::providers::{ProviderRow, ProvidersEvent, ProvidersRequest};
use kubiq_proto::tasksrc::Binding;

use crate::state::providers::{Ask, ProvidersState, answers};
use crate::state::settings::Status as Tone;

impl AppState {
    /// Follow the project on screen: drop what was about the last one, and ask for this one's
    /// configuration and its copies. Run once a frame from `Render`. No `cx.notify()`: the answers
    /// bring the next frame.
    pub(crate) fn settle_providers(&mut self, cx: &mut Context<Self>) {
        let project = self.project(cx);
        if self.providers.project == project {
            return;
        }
        self.leave_work(cx);
        self.providers = ProvidersState {
            project,
            ..ProvidersState::default()
        };
        self.reset_work();
        if let Some(project) = project {
            self.send_providers(ProvidersRequest::Get);
            self.ask_task_source(project, cx);
        }
    }

    /// Send one message of the family for the project on screen.
    pub fn send_providers(&mut self, request: ProvidersRequest) {
        if let Some(project_id) = self.providers.project {
            self.bus.send(Message::Providers {
                project_id,
                request: Box::new(request),
            });
        }
    }

    /// Ask the providers something. `request` gets the id of the question, and `ask` says who gets
    /// the answer. The id is returned for a caller that must tell its newest question from an older
    /// one.
    pub fn ask_providers(
        &mut self,
        ask: Ask,
        request: impl FnOnce(TaskSrcQueryId) -> ProvidersRequest,
    ) -> TaskSrcQueryId {
        let id = TaskSrcQueryId::generate();
        self.providers.asking.insert(id, ask);
        self.send_providers(request(id));
        id
    }

    /// The project provider family. Answers with the message when it belongs to another family.
    pub(super) fn receive_providers(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::ProvidersEvent { project_id, event } => {
                if self.providers.project == Some(project_id) {
                    self.apply_providers_event(*event, cx);
                }
                None
            }
            other => Some(other),
        }
    }

    fn apply_providers_event(&mut self, event: ProvidersEvent, cx: &mut Context<Self>) {
        match answers(&event) {
            Some(id) => {
                let Some(ask) = self.providers.asking.get(&id).cloned() else {
                    return;
                };
                if !ask.waits_after(&event) {
                    self.providers.asking.remove(&id);
                }
                self.apply_providers_answer(id, ask, event, cx);
            }
            None => self.apply_providers_news(event, cx),
        }
        cx.notify();
    }

    // ── CONSUMERS HOOK IN HERE ──────────────────────────────────────
    //
    // The work items and the pull requests of the Tasks mode add their arms to the two functions
    // below, and nowhere else: an answer to their own `Ask` variant in the first, and a change that
    // every window hears about in the second.

    /// The answer to one question, for the one who asked it.
    fn apply_providers_answer(
        &mut self,
        id: TaskSrcQueryId,
        ask: Ask,
        event: ProvidersEvent,
        cx: &mut Context<Self>,
    ) {
        match ask {
            Ask::Settings(ask) => self.apply_provider_settings(id, ask, event, cx),
            Ask::Items(ask) => self.apply_items(id, ask, event, cx),
            Ask::Pulls(ask) => self.apply_pulls(id, ask, event, cx),
        }
    }

    /// A change that nobody asked for.
    fn apply_providers_news(&mut self, event: ProvidersEvent, cx: &mut Context<Self>) {
        let event = match event {
            ProvidersEvent::ItemChanged { item } => return self.items.learn(*item),
            ProvidersEvent::Draft { pull, draft } => return self.take_draft(pull, draft),
            ProvidersEvent::Unreadable { why } => return self.toast(Tone::Error, &why, cx),
            other => other,
        };
        if let ProvidersEvent::Config { rows, work, infos } = event {
            // The copies are kept in step by the same bindings, so both states move together.
            self.tasksrc.providers = infos.clone();
            if let Some(saved) = &mut self.tasksrc.saved
                && let Some(row) = rows.iter().find(|row| row.binding.id == saved.id)
            {
                *saved = row.binding.clone();
            }
            // A refusal that comes or goes changes the row alone. The lists are asked again only for
            // another configuration, or a provider that refuses would be asked without an end.
            let bindings = |rows: &[ProviderRow]| -> Vec<Binding> {
                rows.iter().map(|row| row.binding.clone()).collect()
            };
            let moved: Vec<BindingId> = (self.providers.rows.iter())
                .filter(|old| {
                    let old = &old.binding;
                    rows.iter().any(|row| {
                        let now = &row.binding;
                        now.id == old.id
                            && (now.connection, &now.provider, &now.container)
                                != (old.connection, &old.provider, &old.container)
                    })
                })
                .map(|old| old.binding.id)
                .collect();
            let changed = !self.providers.loaded
                || self.providers.work != work
                || self.providers.infos != infos
                || bindings(&self.providers.rows) != bindings(&rows);
            self.providers.rows = rows;
            self.providers.work = work;
            self.providers.infos = infos;
            self.providers.loaded = true;
            self.settle_provider_page(cx);
            if !moved.is_empty() {
                self.forget_moved(&moved, cx);
            }
            if changed {
                self.work_config_changed(cx);
            }
        }
    }
}
