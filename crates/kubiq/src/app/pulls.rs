//! The pull requests of the Tasks mode: the lists, the tabs, the writes, and the review draft.

use super::*;

use kubiq_proto::ids::{BindingId, DraftEntryId, TaskSrcQueryId};
use kubiq_proto::providers::{
    DraftAt, DraftBy, DraftEdit, DraftEntry, DraftState, ProvidersEvent, ProvidersRequest,
    PullFilter, PullRef, PullWrite, Refusal, ReviewDraft, Right, Side, Strategy, Verdict,
};

use crate::state::items::{AgentStart, WorkTab, toggle_provider, web};
use crate::state::items_dialogs::ItemsDialog;
use crate::state::providers::Ask;
use crate::state::pulls::{
    CheckedOut, CodeRef, DraftTool, MOVED, PullPage, PullsAsk, PullsChoice, anchor, decides,
    threads_prompt, with_typed,
};
use crate::state::settings::Status as Tone;

impl AppState {
    // ── the choice and the tabs ─────────────────────────────────────

    pub fn pulls_choice(&self, cx: &App) -> PullsChoice {
        self.open_project(cx)
            .map(|open| open.prefs.work_pulls.clone())
            .unwrap_or_default()
    }

    fn change_pulls(&mut self, change: impl FnOnce(&mut PullsChoice), cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(open) = self.projects.get_mut(&project) {
            change(&mut open.prefs.work_pulls);
        }
        self.store_prefs(project);
        cx.notify();
    }

    pub fn toggle_pulls_provider(&mut self, id: Option<BindingId>, cx: &mut Context<Self>) {
        let offered = self.forges();
        self.change_pulls(
            |choice| {
                choice.providers = match id {
                    Some(id) => toggle_provider(&choice.providers, &offered, id),
                    None => Vec::new(),
                }
            },
            cx,
        );
    }

    pub fn set_pulls_filter(&mut self, filter: PullFilter, cx: &mut Context<Self>) {
        self.change_pulls(|choice| choice.filter = filter, cx);
    }

    /// The providers whose pull requests are on screen.
    pub fn pulls_shown(&self, cx: &App) -> Vec<BindingId> {
        let choice = crate::state::items::ItemsChoice {
            providers: self.pulls_choice(cx).providers,
            ..Default::default()
        };
        choice.shown(&self.forges())
    }

    pub fn open_pull_tab(&mut self, at: PullRef, cx: &mut Context<Self>) {
        let held = at.clone();
        self.change_pulls(
            |choice| {
                if !choice.tabs.contains(&held) {
                    choice.tabs.push(held);
                }
            },
            cx,
        );
        self.show_work_tab(WorkTab::Pull(at), cx);
    }

    /// The tab of a pull request was closed. The list comes back.
    pub fn closed_work_panel(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        self.panels.remove(kind);
        let Some(WorkTab::Pull(at)) = kind.work_key().and_then(WorkTab::parse) else {
            return;
        };
        if !self.pulls_choice(cx).tabs.contains(&at) {
            return;
        }
        self.pulls.reviewing.remove(&at);
        let shown = self.items.tab == WorkTab::Pull(at.clone());
        self.change_pulls(|choice| choice.tabs.retain(|held| *held != at), cx);
        if shown && self.workbench.rail_mode == RailMode::TASKS {
            self.show_work_tab(WorkTab::Pulls, cx);
        }
    }

    // ── asking ──────────────────────────────────────────────────────

    /// The open pull requests of every forge. The filters are answered from them.
    pub(super) fn ask_pulls(&mut self) {
        let forges = self.forges();
        if let Some(old) = self.pulls.ask.take() {
            self.providers.asking.remove(&old);
        }
        self.pulls.waiting = forges.iter().copied().collect();
        self.pulls.asked = Some(forges.clone());
        let id = self.ask_providers(Ask::Pulls(PullsAsk::List), |ask| ProvidersRequest::Pulls {
            ask,
            providers: forges,
        });
        self.pulls.ask = Some(id);
    }

    pub fn ask_pull(&mut self, at: PullRef) {
        self.ask_providers(Ask::Pulls(PullsAsk::Open(at.clone())), |ask| {
            ProvidersRequest::Pull { ask, pull: at }
        });
    }

    /// Read a pull request and its draft for the first time.
    pub(super) fn open_pull(&mut self, at: PullRef) {
        self.pulls.views.entry(at.clone()).or_default();
        self.send_providers(ProvidersRequest::Draft { pull: at.clone() });
        self.ask_pull(at);
    }

    pub fn pick_pull(&mut self, at: PullRef, cx: &mut Context<Self>) {
        if !self.pulls.views.contains_key(&at) {
            self.open_pull(at.clone());
        }
        self.pulls.picked = Some(at);
        self.show_work_side();
        cx.notify();
    }

    // ── answers ─────────────────────────────────────────────────────

    pub(super) fn apply_pulls(
        &mut self,
        id: TaskSrcQueryId,
        ask: PullsAsk,
        event: ProvidersEvent,
        cx: &mut Context<Self>,
    ) {
        match (ask, event) {
            (PullsAsk::List, event) => {
                if self.pulls.ask != Some(id) {
                    self.providers.asking.remove(&id);
                    return;
                }
                match event {
                    ProvidersEvent::Pulls { provider, rows, .. } => {
                        self.pulls.waiting.remove(&provider);
                        self.pulls.trouble.remove(&provider);
                        self.pulls.rows.insert(provider, rows);
                    }
                    ProvidersEvent::Refused { provider, why, .. } => {
                        self.pulls.refuse(provider, why)
                    }
                    _ => {}
                }
            }
            (ask @ (PullsAsk::Open(_) | PullsAsk::Write(..)), event) => {
                let (at, wrote) = match ask {
                    PullsAsk::Open(at) => (at, false),
                    PullsAsk::Write(at, _) => (at, true),
                    _ => return,
                };
                match event {
                    ProvidersEvent::Pull { detail, rights, .. } => {
                        self.pulls
                            .views
                            .entry(at)
                            .or_default()
                            .take(*detail, rights);
                    }
                    ProvidersEvent::Refused { why, .. } if wrote => self.pull_refused(at, why, cx),
                    ProvidersEvent::Refused { why, .. } => {
                        let view = self.pulls.views.entry(at).or_default();
                        view.trouble = Some(why);
                        // A later read must not change the head with no click.
                        view.reload = false;
                    }
                    _ => {}
                }
            }
            (
                PullsAsk::CheckOut(at, then),
                ProvidersEvent::Done {
                    notes, workspace, ..
                },
            ) => {
                self.say_notes(&notes, cx);
                if let Some(root) = workspace {
                    self.pulls.here.insert(at.clone(), root);
                    self.checked_out(at, root, then, cx);
                }
            }
            (PullsAsk::Publish(at), ProvidersEvent::Done { notes, .. }) => {
                self.say_notes(&notes, cx);
                let unsent: Vec<String> = notes
                    .into_iter()
                    .filter(|note| !note.ok)
                    .map(|note| note.text)
                    .collect();
                if !unsent.is_empty() {
                    self.pulls.unsent.insert(at.clone(), unsent);
                }
                self.ask_pull(at);
            }
            (PullsAsk::Publish(at), ProvidersEvent::Refused { why, .. }) => {
                self.pull_refused(at, why, cx)
            }
            (_, ProvidersEvent::Refused { why, .. }) => {
                self.toast(Tone::Error, &why.to_string(), cx)
            }
            _ => {}
        }
        cx.notify();
    }

    /// A write was refused. A conflict can mean that the user decided on changes that are not the
    /// last ones, so the pull request is read again, and the head says whether somebody pushed.
    fn pull_refused(&mut self, at: PullRef, why: Refusal, cx: &mut Context<Self>) {
        match why {
            Refusal::Conflict(why) => {
                self.pulls.views.entry(at.clone()).or_default().conflict = Some(why);
                self.ask_pull(at);
            }
            why => self.toast(Tone::Error, &why.to_string(), cx),
        }
    }

    pub fn reload_pull(&mut self, at: PullRef, cx: &mut Context<Self>) {
        if let Some(view) = self.pulls.views.get_mut(&at) {
            view.reload = true;
        }
        self.ask_pull(at);
        cx.notify();
    }

    /// The head that is on screen. A write takes it at the click, not at its confirmation.
    pub(super) fn pull_head(&self, at: &PullRef) -> String {
        self.pulls
            .views
            .get(at)
            .map(crate::state::pulls::PullView::head)
            .unwrap_or_default()
    }

    pub(super) fn take_draft(&mut self, at: PullRef, draft: Option<Box<ReviewDraft>>) {
        match draft {
            Some(draft) => self.pulls.drafts.insert(at, *draft),
            None => self.pulls.drafts.remove(&at),
        };
    }

    // ── writes ──────────────────────────────────────────────────────

    pub fn write_pull(&mut self, at: PullRef, write: PullWrite, cx: &mut Context<Self>) {
        let Some(view) = self.pulls.views.get(&at) else {
            return;
        };
        if view.moved && decides(write.action()) {
            self.toast(Tone::Warning, MOVED, cx);
            return;
        }
        let head = view.head();
        match view.rights.of(write.action()).clone() {
            Right::Absent => {}
            Right::Denied(why) => self.toast(Tone::Warning, &why, cx),
            Right::Ask(who) => {
                self.show_items_dialog(
                    ItemsDialog::ConfirmPull {
                        pull: at,
                        write,
                        head,
                        who,
                    },
                    cx,
                );
            }
            Right::Allowed => self.send_pull_write(at, write, head, false, cx),
        }
    }

    pub(super) fn send_pull_write(
        &mut self,
        at: PullRef,
        write: PullWrite,
        head: String,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        // A question can be on screen while somebody pushes.
        if decides(write.action()) && self.pulls.views.get(&at).is_some_and(|view| view.moved) {
            self.toast(Tone::Warning, MOVED, cx);
            return;
        }
        let what = match &write {
            PullWrite::Reply { thread, .. } | PullWrite::Resolve { thread, .. } => thread.clone(),
            PullWrite::Rerun { check } => check.clone(),
            PullWrite::Vote(_) | PullWrite::Merge { .. } | PullWrite::AutoMerge { .. } => {
                String::new()
            }
        };
        let ask = Ask::Pulls(PullsAsk::Write(at.clone(), what));
        self.ask_providers(ask, |ask| ProvidersRequest::PullWrite {
            ask,
            pull: at,
            write,
            head,
            confirmed,
        });
        cx.notify();
    }

    /// Whether a write is on its way: to one thread or check by its id, or to the pull request
    /// itself with an empty text.
    pub fn pull_saving(&self, at: &PullRef, what: &str) -> bool {
        self.providers.asking.values().any(|ask| {
            matches!(ask, Ask::Pulls(PullsAsk::Write(held, one)) if held == at && one == what)
        })
    }

    pub fn pull_strategy(&self, at: &PullRef) -> Option<Strategy> {
        let offered = &self.pulls.views.get(at)?.detail.as_ref()?.strategies;
        self.pulls
            .strategy
            .get(at)
            .filter(|picked| offered.contains(picked))
            .or(offered.first())
            .copied()
    }

    // ── the workspace of the head ───────────────────────────────────

    pub fn check_out(&mut self, at: PullRef, then: CheckedOut, cx: &mut Context<Self>) {
        if then == CheckedOut::Review {
            self.pulls.reviewing.insert(at.clone());
            self.show_work_side();
        }
        let held = PullsAsk::CheckOut(at.clone(), then);
        if !self.checking_out(&at) {
            self.ask_providers(Ask::Pulls(held), |ask| ProvidersRequest::CheckOut {
                ask,
                pull: at,
            });
        }
        cx.notify();
    }

    pub fn checking_out(&self, at: &PullRef) -> bool {
        self.providers
            .asking
            .values()
            .any(|ask| matches!(ask, Ask::Pulls(PullsAsk::CheckOut(held, _)) if held == at))
    }

    fn checked_out(
        &mut self,
        at: PullRef,
        root: ProjectId,
        then: CheckedOut,
        cx: &mut Context<Self>,
    ) {
        match then {
            CheckedOut::Go => self.switch_workspace(root, cx),
            CheckedOut::Review => {}
            CheckedOut::Threads => {
                let detail = self
                    .pulls
                    .views
                    .get(&at)
                    .and_then(|view| view.detail.as_ref());
                if let Some(detail) = detail {
                    self.items.start = Some(AgentStart {
                        workspace: Some(root),
                        prompt: threads_prompt(detail),
                    });
                }
            }
        }
    }

    /// Put the draft away. It stays in Kubiq.
    pub fn leave_review(&mut self, at: &PullRef, cx: &mut Context<Self>) {
        self.pulls.reviewing.remove(at);
        cx.notify();
    }

    // ── the pages ───────────────────────────────────────────────────

    pub fn show_pull_page(&mut self, at: &PullRef, page: PullPage, cx: &mut Context<Self>) {
        if let Some(view) = self.pulls.views.get_mut(at) {
            view.page = page;
            cx.notify();
        }
    }

    /// Follow a code reference to its line in the changes.
    pub fn follow_code(
        &mut self,
        at: &PullRef,
        path: &str,
        line: u32,
        side: Side,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .pulls
            .views
            .get_mut(at)
            .is_some_and(|view| view.go_to(path, line, side));
        if !found {
            self.toast(
                Tone::Warning,
                &format!("{path}:{line} is not in this diff. The globe opens it."),
                cx,
            );
        } else if self.items.tab != WorkTab::Pull(at.clone()) {
            self.open_pull_tab(at.clone(), cx);
        }
        cx.notify();
    }

    // ── the review draft ────────────────────────────────────────────

    pub fn edit_draft(&mut self, at: &PullRef, edit: DraftEdit, cx: &mut Context<Self>) {
        self.send_providers(ProvidersRequest::EditDraft {
            pull: at.clone(),
            edit,
        });
        cx.notify();
    }

    pub fn set_entry_state(
        &mut self,
        at: &PullRef,
        entry: DraftEntryId,
        state: DraftState,
        cx: &mut Context<Self>,
    ) {
        self.edit_draft(at, DraftEdit::SetState { entry, state }, cx);
    }

    /// The verdict that goes with the entries, or none.
    pub fn set_verdict(&mut self, at: &PullRef, next: Option<Verdict>, cx: &mut Context<Self>) {
        self.edit_draft(at, DraftEdit::Verdict(next), cx);
    }

    /// Add an entry of the user and edit it at once.
    pub fn add_entry(
        &mut self,
        at: &PullRef,
        place: DraftAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_entry(cx);
        // One place has one entry of the user. A second click edits the first.
        let held = self.pulls.drafts.get(at).and_then(|draft| {
            draft.entries.iter().find(|entry| {
                entry.at == place && entry.by == DraftBy::Me && entry.state != DraftState::Published
            })
        });
        let entry = held.cloned().unwrap_or_else(|| DraftEntry {
            id: DraftEntryId::generate(),
            by: DraftBy::Me,
            at: place,
            text: String::new(),
            state: DraftState::Accepted,
            invalid: None,
        });
        self.pulls.reviewing.insert(at.clone());
        self.show_work_side();
        self.start_entry(at, &entry, window, cx);
        self.edit_draft(at, DraftEdit::Put(entry), cx);
    }

    /// Edit one entry in the field of the panel.
    pub fn start_entry(
        &mut self,
        at: &PullRef,
        entry: &DraftEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_entry(cx);
        self.pulls.editing = Some((at.clone(), entry.clone()));
        self.pulls.tool = None;
        if let Some(inputs) = &self.items.inputs {
            let field = inputs.entry.clone();
            let text = entry.text.clone();
            field.update(cx, |state, cx| {
                state.set_value(text, window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn entry_text(&self, cx: &App) -> String {
        self.items
            .inputs
            .as_ref()
            .map(|inputs| inputs.entry.read(cx).value().to_string())
            .unwrap_or_default()
    }

    /// The draft of a pull request as *Publish* sends it, with the text that is typed now.
    pub fn draft_now(&self, at: &PullRef, cx: &App) -> Option<ReviewDraft> {
        let draft = self.pulls.drafts.get(at)?;
        match &self.pulls.editing {
            Some((held, entry)) if held == at => {
                Some(with_typed(draft, entry.id, &self.entry_text(cx)))
            }
            _ => Some(draft.clone()),
        }
    }

    /// Send the text that is edited to the draft, and end the edit. An edit is no acceptance: an
    /// entry keeps its state.
    pub fn keep_entry(&mut self, cx: &mut Context<Self>) {
        self.pulls.tool = None;
        let Some((at, start)) = self.pulls.editing.take() else {
            return;
        };
        let text = self.entry_text(cx);
        let mut entry = self
            .pulls
            .drafts
            .get(&at)
            .and_then(|draft| draft.entries.iter().find(|entry| entry.id == start.id))
            .cloned()
            .unwrap_or(start);
        if entry.text != text {
            entry.text = text;
            self.edit_draft(&at, DraftEdit::Put(entry), cx);
        }
        cx.notify();
    }

    pub fn open_draft_tool(
        &mut self,
        tool: Option<DraftTool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pulls.tool = if self.pulls.tool == tool { None } else { tool };
        self.pulls.bad_link = false;
        if let Some(inputs) = &self.items.inputs {
            let field = inputs.tool.clone();
            field.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// Put a code reference into the text that is edited, or start a comment on that line.
    pub fn pick_reference(
        &mut self,
        at: &PullRef,
        reference: CodeRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.pulls.tool.take() {
            Some(DraftTool::NewLine) => self.add_entry(at, anchor(&reference), window, cx),
            _ => self.insert_text(
                &format!("@{}:{}", reference.path, reference.line),
                window,
                cx,
            ),
        }
        cx.notify();
    }

    pub fn insert_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self
            .items
            .inputs
            .as_ref()
            .map(|inputs| inputs.tool.read(cx).value().trim().to_string())
            .unwrap_or_default();
        self.pulls.bad_link = !web(&url) || url.contains(char::is_whitespace);
        if !self.pulls.bad_link {
            self.pulls.tool = None;
            self.insert_text(&url, window, cx);
        }
        cx.notify();
    }

    /// Put a text at the cursor of the entry that is edited, as a word of its own.
    pub fn insert_text(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.entry_text(cx);
        if let Some(inputs) = &self.items.inputs {
            let field = inputs.entry.clone();
            field.update(cx, |state, cx| {
                let picked = state.selected_range();
                let before = text.get(..picked.start).unwrap_or(&text);
                let after = text.get(picked.end..).unwrap_or_default();
                let gap = |open: bool| if open { " " } else { "" };
                let word = format!(
                    "{}{what}{}",
                    gap(before.ends_with(|c: char| !c.is_whitespace())),
                    gap(!after.starts_with(char::is_whitespace)),
                );
                state.insert(word, window, cx);
                state.focus(window, cx);
            });
        }
    }

    /// Forget the whole draft. The panel asked before.
    pub fn discard_draft(&mut self, at: &PullRef, cx: &mut Context<Self>) {
        // The entry of another pull request can be in the field.
        self.pulls.editing.take_if(|(held, _)| held == at);
        self.pulls.discarding = None;
        self.leave_review(at, cx);
        self.edit_draft(at, DraftEdit::Discard, cx);
    }

    /// Why *Publish* cannot send the verdict of the draft: it would be about older changes.
    pub fn verdict_is_old(&self, at: &PullRef) -> bool {
        let verdict = self
            .pulls
            .drafts
            .get(at)
            .is_some_and(|draft| draft.verdict.is_some());
        verdict && self.pulls.views.get(at).is_some_and(|view| view.moved)
    }

    pub fn publish_draft(&mut self, at: &PullRef, cx: &mut Context<Self>) {
        self.keep_entry(cx);
        if self.publishing(at) || self.verdict_is_old(at) {
            return;
        }
        self.pulls.unsent.remove(at);
        let (pull, head) = (at.clone(), self.pull_head(at));
        self.ask_providers(Ask::Pulls(PullsAsk::Publish(at.clone())), |ask| {
            ProvidersRequest::PublishDraft { ask, pull, head }
        });
        cx.notify();
    }

    pub fn publishing(&self, at: &PullRef) -> bool {
        self.providers
            .asking
            .values()
            .any(|ask| matches!(ask, Ask::Pulls(PullsAsk::Publish(held)) if held == at))
    }
}
