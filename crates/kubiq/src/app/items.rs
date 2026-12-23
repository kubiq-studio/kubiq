//! The work items of the Tasks mode: its tabs, its lists, and one write at an item.
//!
//! A mutator changes the choice and nothing else. [`AppState::settle_work`] runs once a frame,
//! compares what the screen wants to know with what was asked, and asks the difference. So a
//! question is asked once, and an answer to an older one is dropped by its id.

use std::collections::BTreeMap;

use super::*;

use kubiq_proto::ids::{BindingId, TaskSrcQueryId};
use kubiq_proto::providers::{
    Action, Category, CycleFilter, Description, ItemQuery, ItemRef, ItemView, ItemWrite, Owners,
    Person, ProvidersEvent, ProvidersRequest, Refusal, Right, Whose,
};
use kubiq_proto::tasksrc::{Binding, Revision};

use crate::state::items::{
    Carry, ItemInputs, ItemsAsk, ItemsChoice, ItemsLayout, ItemsState, Listing, Move, Part,
    Question, Refused, Target, WorkMenu, WorkTab, key_of, offered, plan_move, revision,
    toggle_provider, web,
};
use crate::state::items_dialogs::{Browse, BrowseFor, ItemsDialog, Jump, names_item};
use crate::state::providers::Ask;
use crate::state::settings::Status as Tone;

/// How long a search field waits for the next key.
const TYPING: Duration = Duration::from_millis(300);
/// How often a view on screen is read again.
const MINUTE: Duration = Duration::from_secs(60);
/// How many cards of the board are asked for at the providers.
const CARDS_MAX: usize = 40;

impl AppState {
    // ── providers ───────────────────────────────────────────────────

    pub fn trackers(&self) -> Vec<BindingId> {
        offered(&self.providers.rows, Binding::tracks)
    }

    /// The trackers that can take a new item. A view only one takes no write.
    pub fn makers(&self) -> Vec<BindingId> {
        let mut ids = self.trackers();
        ids.retain(|id| self.binding(*id).is_some_and(|held| !held.setup.view_only));
        ids
    }

    pub fn forges(&self) -> Vec<BindingId> {
        offered(&self.providers.rows, Binding::forges)
    }

    pub fn binding(&self, id: BindingId) -> Option<&Binding> {
        self.providers.row(id).map(|row| &row.binding)
    }

    /// What the product of a provider is called.
    pub fn provider_label(&self, id: BindingId) -> &'static str {
        self.binding(id)
            .and_then(|binding| self.providers.info(binding))
            .map_or("the project provider", |info| info.label)
    }

    /// The key of an item as the screen says it.
    pub fn item_key(&self, view: &ItemView) -> String {
        key_of(view, self.binding(view.provider), self.trackers().len() > 1)
    }

    // ── tabs ────────────────────────────────────────────────────────

    /// The project provider tabs of the project on screen. With no provider there is one, and it
    /// leads to the settings.
    pub(super) fn work_keys(&self, cx: &App) -> Vec<String> {
        if !self.providers.loaded || self.providers.project != self.project(cx) {
            return Vec::new();
        }
        let mut tabs = vec![WorkTab::Items];
        let forges = self.forges();
        if !forges.is_empty() {
            tabs.push(WorkTab::Pulls);
            let open = self.pulls_choice(cx).tabs;
            tabs.extend(
                open.into_iter()
                    .filter(|at| forges.contains(&at.provider))
                    .map(WorkTab::Pull),
            );
        }
        tabs.iter().filter_map(WorkTab::key).collect()
    }

    /// The tab of the Tasks mode that is on display. A tab that is gone is the board.
    pub fn work_tab(&self, cx: &App) -> WorkTab {
        let tab = &self.items.tab;
        let held = self.workbench.rail_mode == RailMode::TASKS
            && tab
                .key()
                .is_some_and(|key| self.work_keys(cx).contains(&key));
        if held { tab.clone() } else { WorkTab::Tasks }
    }

    /// The dock shows another tab of the Tasks mode.
    pub(super) fn work_displayed(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        let tab = match kind {
            PanelKind::Work(key) => WorkTab::parse(key),
            PanelKind::Centre | PanelKind::Board(_) => Some(WorkTab::Tasks),
            _ => None,
        };
        if let Some(tab) = tab
            && self.items.tab != tab
        {
            self.items.tab = tab;
            cx.notify();
        }
    }

    pub fn show_work_tab(&mut self, tab: WorkTab, cx: &mut Context<Self>) {
        if self.workbench.rail_mode != RailMode::TASKS {
            self.set_rail_mode(RailMode::TASKS, cx);
        }
        let kind = tab.key().map_or(PanelKind::Centre, PanelKind::Work);
        self.items.tab = tab;
        self.pending_panels.push(PanelEdit::Reveal(kind));
        cx.notify();
    }

    /// The right region shows what is picked in the centre.
    pub(super) fn show_work_side(&mut self) {
        self.pending_panels.push(PanelEdit::Reveal(PanelKind::Task));
    }

    // ── what the lists were left on ─────────────────────────────────

    pub fn items_choice(&self, cx: &App) -> ItemsChoice {
        self.open_project(cx)
            .map(|open| open.prefs.work_items.clone())
            .unwrap_or_default()
    }

    /// Change the choice of the work items, or of the browser while it is open.
    pub fn change_items(
        &mut self,
        browse: bool,
        change: impl FnOnce(&mut ItemsChoice, Option<&Binding>),
        cx: &mut Context<Self>,
    ) {
        let mut choice = match (&self.items.dialog, browse) {
            (Some(ItemsDialog::Browse(held)), true) => held.choice.clone(),
            _ => self.items_choice(cx),
        };
        let one = self.only(&choice).cloned();
        change(&mut choice, one.as_ref());
        if browse && let Some(ItemsDialog::Browse(held)) = &mut self.items.dialog {
            held.choice = choice.clone();
        }
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(open) = self.projects.get_mut(&project) {
            if browse {
                open.prefs.work_browse = choice;
            } else {
                open.prefs.work_items = choice;
            }
        }
        self.store_prefs(project);
        cx.notify();
    }

    /// The only provider that a choice shows. Its words, its states and its fields can be used.
    pub fn only(&self, choice: &ItemsChoice) -> Option<&Binding> {
        match choice.shown(&self.trackers())[..] {
            [one] => self.binding(one),
            _ => None,
        }
    }

    pub fn toggle_items_provider(
        &mut self,
        browse: bool,
        id: Option<BindingId>,
        cx: &mut Context<Self>,
    ) {
        let offered = self.trackers();
        self.change_items(
            browse,
            |choice, _| {
                choice.providers = match id {
                    Some(id) => toggle_provider(&choice.providers, &offered, id),
                    None => Vec::new(),
                }
            },
            cx,
        );
    }

    pub fn toggle_items_whose(&mut self, browse: bool, whose: Whose, cx: &mut Context<Self>) {
        self.change_items(browse, |choice, one| choice.toggle_whose(one, whose), cx);
    }

    /// Back to the user's own items and the free ones.
    pub fn reset_items_whose(&mut self, browse: bool, cx: &mut Context<Self>) {
        self.change_items(browse, |choice, _| choice.whose = Some(Whose::start()), cx);
    }

    pub fn set_items_cycle(&mut self, browse: bool, cycle: CycleFilter, cx: &mut Context<Self>) {
        self.change_items(browse, |choice, _| choice.cycle = Some(cycle), cx);
    }

    pub fn set_items_layout(&mut self, layout: ItemsLayout, cx: &mut Context<Self>) {
        self.change_items(false, |choice, _| choice.layout = layout, cx);
    }

    pub fn filter_items_field(&mut self, value: Option<String>, cx: &mut Context<Self>) {
        if let Some(key) = self.items.filtering.take() {
            match value {
                Some(value) => self.items.fields.insert(key, value),
                None => self.items.fields.remove(&key),
            };
        }
        cx.notify();
    }

    pub fn reset_items_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.items.fields.clear();
        self.items.text.clear();
        if let Some(inputs) = &self.items.inputs {
            let search = inputs.search.clone();
            search.update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.change_items(
            false,
            |choice, _| {
                choice.whose = None;
                choice.cycle = Some(CycleFilter::Any);
            },
            cx,
        );
    }

    // ── asking ──────────────────────────────────────────────────────

    /// The project leaves the screen: what is typed is kept, and an entry of a draft goes to its
    /// draft while the messages still go to that project.
    pub(super) fn leave_work(&mut self, cx: &mut Context<Self>) {
        self.keep_entry(cx);
        self.keep_typed(cx);
    }

    /// Everything here follows the project on screen. The tab stays: the dock says which one it is.
    /// The typed texts stay too, because each one is under an item of its own project.
    pub(super) fn reset_work(&mut self) {
        // The answers are not heard any more. A comment or a step can be there twice if it goes
        // again.
        let mut unsure = std::mem::take(&mut self.items.unsure);
        unsure.extend(
            std::mem::take(&mut self.items.sent)
                .into_iter()
                .filter(|((_, action), _)| matches!(action, Action::Comment | Action::CreateStep)),
        );
        self.items = ItemsState {
            unsure,
            tab: std::mem::take(&mut self.items.tab),
            inputs: self.items.inputs.take(),
            typed: std::mem::take(&mut self.items.typed),
            refill: true,
            clear_search: true,
            ..ItemsState::default()
        };
        self.pulls = Default::default();
    }

    /// The providers of the project changed: their tabs follow, and every question is asked again.
    pub(super) fn work_config_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_work_panels(cx);
        self.items.list = Listing::default();
        self.items.described.clear();
        self.items.minute = None;
        self.pulls.asked = None;
        // A provider that is gone has no rows and no count.
        let forges = self.forges();
        self.pulls.rows.retain(|id, _| forges.contains(id));
        self.pulls.trouble.retain(|id, _| forges.contains(id));
        if let Some(ItemsDialog::Browse(held)) = &mut self.items.dialog {
            held.list = Listing::default();
        }
    }

    /// These providers have another connection, provider or container now, so their numbers name
    /// other items and pull requests.
    pub(super) fn forget_moved(&mut self, moved: &[BindingId], cx: &mut Context<Self>) {
        self.keep_entry(cx);
        self.keep_typed(cx);
        for id in moved {
            self.providers.asking.retain(|_, ask| match ask {
                Ask::Items(ask) => ask.provider() != Some(*id),
                Ask::Pulls(ask) => ask.provider() != Some(*id),
                Ask::Settings(_) => true,
            });
            self.pulls.forget(*id);
            if self.items.forget(*id) {
                let text = format!(
                    "{} has another place now. The text that you typed for its work items is gone.",
                    self.provider_label(*id)
                );
                self.toast(Tone::Warning, &text, cx);
            }
        }
    }

    /// The custom fields filter one provider. With another one on screen, or several, they go.
    fn settle_fields(&mut self, cx: &App) {
        let one = self.only(&self.items_choice(cx)).map(|held| held.id);
        if self.items.fields_of != one {
            self.items.fields_of = one;
            self.items.fields.clear();
            self.items.filtering = None;
        }
    }

    fn items_question(&self, cx: &App) -> Option<Question> {
        let choice = self.items_choice(cx);
        let one = self.only(&choice);
        let providers = choice.shown(&self.trackers());
        let query = ItemQuery {
            text: self.items.text.clone(),
            whose: everyone_is_empty(choice.whose(one)),
            categories: match choice.layout {
                ItemsLayout::My => vec![Category::Proposed, Category::Active, Category::Review],
                ItemsLayout::Board | ItemsLayout::List => Vec::new(),
            },
            cycle: choice.cycle(one),
            fields: one.map(|_| self.items.fields.clone()).unwrap_or_default(),
        };
        (!providers.is_empty()).then_some(Question { providers, query })
    }

    fn browse_question(&self, browse: &Browse) -> Option<Question> {
        let one = self.only(&browse.choice);
        let providers = browse.choice.shown(&self.trackers());
        let query = ItemQuery {
            text: if browse.jump == Jump::None {
                browse.text.clone()
            } else {
                String::new()
            },
            whose: everyone_is_empty(browse.choice.whose(one)),
            categories: if browse.choice.closed {
                Vec::new()
            } else {
                vec![Category::Proposed, Category::Active, Category::Review]
            },
            cycle: browse.choice.cycle(one),
            fields: BTreeMap::new(),
        };
        (!providers.is_empty()).then_some(Question { providers, query })
    }

    fn drop_ask(&mut self, id: Option<TaskSrcQueryId>) {
        if let Some(id) = id {
            self.providers.asking.remove(&id);
        }
    }

    fn ask_items(&mut self, question: Question, browse: bool) {
        let ask = if browse {
            ItemsAsk::Browse
        } else {
            ItemsAsk::List
        };
        let (old, more) = match self.listing(browse) {
            Some(list) => (list.ask, list.more),
            None => return,
        };
        self.drop_ask(old);
        self.drop_ask(more);
        let asked = question.clone();
        let id = self.ask_providers(Ask::Items(ask), |ask| ProvidersRequest::Items {
            ask,
            providers: question.providers,
            query: Box::new(question.query),
            after: BTreeMap::new(),
        });
        if let Some(list) = self.listing(browse) {
            list.begin(asked, id);
        }
    }

    fn listing(&mut self, browse: bool) -> Option<&mut Listing> {
        if !browse {
            return Some(&mut self.items.list);
        }
        match &mut self.items.dialog {
            Some(ItemsDialog::Browse(held)) => Some(&mut held.list),
            _ => None,
        }
    }

    pub fn more_items(&mut self, browse: bool, cx: &mut Context<Self>) {
        let Some(list) = self.listing(browse) else {
            return;
        };
        let after = list.marks();
        let (Some(question), None, false) = (list.asked.clone(), list.more, after.is_empty())
        else {
            return;
        };
        let ask = if browse {
            ItemsAsk::BrowseMore
        } else {
            ItemsAsk::More
        };
        let asked = after.keys().copied().collect();
        let id = self.ask_providers(Ask::Items(ask), |ask| ProvidersRequest::Items {
            ask,
            providers: after.keys().copied().collect(),
            query: Box::new(question.query),
            after,
        });
        if let Some(list) = self.listing(browse) {
            list.more = Some(id);
            list.more_waiting = asked;
        }
        cx.notify();
    }

    /// The user reads what is on screen again, and can try again what was refused.
    pub fn refresh_work_now(&mut self, cx: &mut Context<Self>) {
        self.items.refused.clear();
        self.refresh_work(cx);
    }

    /// Read what is on screen again.
    pub fn refresh_work(&mut self, cx: &mut Context<Self>) {
        match self.work_tab(cx) {
            WorkTab::Tasks => self.items.card_turn += 1,
            WorkTab::Items => {
                if let Some(question) = self.items_question(cx) {
                    self.ask_items(question, false);
                }
                if let Some(at) = self.items.picked.clone() {
                    self.ask_item(at);
                }
            }
            WorkTab::Pulls => {
                self.ask_pulls();
                if let Some(at) = self.pulls.picked.clone() {
                    self.ask_pull(at);
                }
            }
            WorkTab::Pull(at) => self.ask_pull(at),
        }
        cx.notify();
    }

    /// Ask what the screen wants to know and was not asked yet. Run once a frame from `Render`.
    pub(crate) fn settle_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.providers.loaded {
            return;
        }
        self.ensure_item_inputs(window, cx);
        self.settle_agent_start(window, cx);
        self.settle_fields(cx);
        self.settle_browse();
        let on = self.workbench.rail_mode == RailMode::TASKS;
        let trackers = self.trackers();
        let forges = self.forges();
        if !on || (trackers.is_empty() && forges.is_empty()) {
            self.items.minute = None;
            return;
        }
        for id in trackers {
            self.describe(id);
        }
        // The count in the tab needs the list, whichever tab is on display.
        if !forges.is_empty() && self.pulls.asked.as_ref() != Some(&forges) {
            self.ask_pulls();
        }
        let tab = self.work_tab(cx);
        match &tab {
            WorkTab::Tasks => self.settle_cards(cx),
            WorkTab::Items => {
                let wanted = self.items_question(cx);
                if let Some(wanted) = wanted
                    && self.items.list.asked.as_ref() != Some(&wanted)
                {
                    self.ask_items(wanted, false);
                }
            }
            WorkTab::Pulls => {}
            WorkTab::Pull(at) => {
                if !self.pulls.views.contains_key(at) {
                    self.open_pull(at.clone());
                }
            }
        }
        self.settle_minute(tab, cx);
    }

    /// A view on screen is read again each minute. A hidden one is not, and it is read again when
    /// it comes back.
    fn settle_minute(&mut self, tab: WorkTab, cx: &mut Context<Self>) {
        if self
            .items
            .minute
            .as_ref()
            .is_some_and(|(held, _)| *held == tab)
        {
            return;
        }
        let back = self.items.seen.contains(&tab);
        if !back {
            self.items.seen.push(tab.clone());
        }
        let timer = cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(MINUTE).await;
                if this.update(cx, |this, cx| this.refresh_work(cx)).is_err() {
                    return;
                }
            }
        });
        self.items.minute = Some((tab, timer));
        if back {
            self.refresh_work(cx);
        }
    }

    pub(super) fn describe(&mut self, id: BindingId) {
        let ask = Ask::Items(ItemsAsk::Describe(id));
        if self.items.described.contains_key(&id)
            || self.providers.asking.values().any(|held| *held == ask)
        {
            return;
        }
        if let Some(binding) = self.binding(id).cloned() {
            self.ask_providers(ask, |ask| ProvidersRequest::Describe {
                ask,
                provider: Box::new(binding),
            });
        }
    }

    pub fn ask_item(&mut self, at: ItemRef) {
        self.ask_providers(Ask::Items(ItemsAsk::Open(at.clone())), |ask| {
            ProvidersRequest::Item { ask, item: at }
        });
    }

    /// The items behind the missions and the copies that are on the board. A refresh starts another
    /// turn. The ones that waited longest are first, so with many cards each one gets its turn.
    fn settle_cards(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open_project(cx) else {
            return;
        };
        let turn = self.items.card_turn;
        let asked = self.items.cards.values().filter(|one| **one == turn);
        let left = CARDS_MAX.saturating_sub(asked.count());
        let mut wanted: Vec<ItemRef> = open
            .work
            .tasks
            .iter()
            .filter(|task| !matches!(task.status, Status::Done | Status::Abandoned))
            .filter_map(|task| self.item_of_task(task.id))
            .filter(|at| self.items.cards.get(at) != Some(&turn))
            .collect();
        wanted.sort_by_key(|at| (self.items.cards.get(at).copied(), at.clone()));
        // Two tasks can be about one item.
        wanted.dedup();
        for at in wanted.into_iter().take(left) {
            self.items.cards.insert(at.clone(), turn);
            self.ask_providers(Ask::Items(ItemsAsk::Card(at.clone())), |ask| {
                ProvidersRequest::Item { ask, item: at }
            });
        }
    }

    /// The item that a task is a mission or a copy of.
    pub fn item_of_task(&self, task: kubiq_proto::ids::TaskId) -> Option<ItemRef> {
        let link = self.tasksrc.link(task)?;
        self.binding(link.binding)?;
        Some(ItemRef {
            provider: link.binding,
            item: link.item.clone(),
        })
    }

    // ── answers ─────────────────────────────────────────────────────

    pub(super) fn apply_items(
        &mut self,
        id: TaskSrcQueryId,
        ask: ItemsAsk,
        event: ProvidersEvent,
        cx: &mut Context<Self>,
    ) {
        match (ask, event) {
            (
                ask @ (ItemsAsk::List | ItemsAsk::More | ItemsAsk::Browse | ItemsAsk::BrowseMore),
                event,
            ) => self.apply_listing(id, ask, event),
            (ItemsAsk::Find, event) => self.apply_find(id, event),
            (ItemsAsk::Open(at), ProvidersEvent::Refused { why, .. }) => {
                if self.items.picked.as_ref() == Some(&at) {
                    self.items.trouble = Some(why);
                }
            }
            (ItemsAsk::Open(at), ProvidersEvent::Item { item, .. }) => {
                if self.items.picked.as_ref() == Some(&at) {
                    self.items.trouble = None;
                }
                self.items.learn(*item);
            }
            (ItemsAsk::Move(at, target), ProvidersEvent::Item { item, .. }) => {
                self.items.learn(*item);
                self.go_on_moving(at, target, cx);
            }
            (ItemsAsk::People(provider), ProvidersEvent::People { rows, .. }) => {
                self.items.people.insert(provider, rows);
            }
            (ItemsAsk::Describe(provider), ProvidersEvent::Described { description, .. }) => {
                self.items.described.insert(provider, *description);
            }
            // Without its description, a provider has the five categories and no fields. The next
            // change of the settings asks again.
            (ItemsAsk::Describe(provider), _) => {
                self.items
                    .described
                    .insert(provider, Description::default());
            }
            (ItemsAsk::Write(at, action), ProvidersEvent::Item { item, .. }) => {
                self.items.refused.remove(&at);
                let key = self.item_key(&item);
                self.items.learn(*item);
                self.wrote(&at, action, cx);
                let label = self.provider_label(at.provider);
                self.toast(Tone::Ok, &format!("{key} saved in {label}"), cx);
            }
            (ItemsAsk::Write(at, action), ProvidersEvent::Refused { why, .. }) => {
                self.item_refused(at, action, &why, cx)
            }
            (ItemsAsk::CreateStep(at), ProvidersEvent::Refused { why, .. }) => {
                self.item_refused(at, Action::CreateStep, &why, cx)
            }
            (ItemsAsk::CreateStep(at), ProvidersEvent::Item { item, .. }) => {
                self.providers.asking.insert(id, Ask::Items(ItemsAsk::Made));
                self.step_created(at, *item, cx);
            }
            (ItemsAsk::Card(_), ProvidersEvent::Item { item, .. }) => self.items.learn(*item),
            (ItemsAsk::Card(_), _) => {}
            (ItemsAsk::Verb(_) | ItemsAsk::Copy(_), ProvidersEvent::Item { item, .. }) => {
                self.items.learn(*item)
            }
            (ItemsAsk::Create(_), ProvidersEvent::Item { item, .. }) => {
                // The host says after it when a part was not done, and nothing when all was.
                self.providers.asking.insert(id, Ask::Items(ItemsAsk::Made));
                self.created(*item, cx);
            }
            (ask, event) => self.apply_verb(id, ask, event, cx),
        }
    }

    fn apply_listing(&mut self, id: TaskSrcQueryId, ask: ItemsAsk, event: ProvidersEvent) {
        let browse = matches!(ask, ItemsAsk::Browse | ItemsAsk::BrowseMore);
        let more = matches!(ask, ItemsAsk::More | ItemsAsk::BrowseMore);
        let newest = self
            .listing(browse)
            .and_then(|list| if more { list.more } else { list.ask });
        if newest != Some(id) {
            self.drop_ask(Some(id));
            return;
        }
        let mut done = false;
        match event {
            ProvidersEvent::Items {
                provider,
                rows,
                after,
                total,
                read_at,
                stale,
                ..
            } => {
                let part = Part {
                    rows: rows.iter().map(ItemView::re).collect(),
                    after,
                    total,
                    read_at: Some(read_at),
                    trouble: stale,
                };
                for row in rows {
                    self.items.learn(row);
                }
                // The list and the items are two fields of one state.
                let known = std::mem::take(&mut self.items.known);
                if let Some(list) = self.listing(browse) {
                    if more {
                        list.answer_more(provider, part);
                        done = list.more_answered(Some(provider));
                    } else {
                        list.answer(provider, part, &known);
                    }
                }
                self.items.known = known;
            }
            ProvidersEvent::Refused { provider, why, .. } => {
                if let Some(list) = self.listing(browse) {
                    list.refuse(provider, why);
                    if more {
                        done = list.more_answered(provider);
                    }
                }
            }
            _ => {}
        }
        if done {
            self.drop_ask(Some(id));
        }
    }

    // ── one item ────────────────────────────────────────────────────

    /// Show an item in the preview, and read it in full.
    pub fn pick_item(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        self.items.trouble = None;
        // What is typed is about the item it was typed under, so it does not follow to another.
        if self.items.picked.as_ref() != Some(&at) {
            self.keep_typed(cx);
            if matches!(self.workbench.open_menu, Some(MenuId::Work(_))) {
                self.close_menu(cx);
            }
            self.items.field = None;
            self.items.editing = self
                .items
                .typed
                .get(&at)
                .and_then(|typed| typed.edit.clone());
            self.items.refill = true;
        }
        self.items.picked = Some(at.clone());
        self.ask_item(at);
        self.show_work_side();
        cx.notify();
    }

    /// Whether something is on its way to the item.
    pub fn item_saving(&self, at: &ItemRef) -> bool {
        self.providers
            .asking
            .values()
            .any(|ask| matches!(ask, Ask::Items(ask) if ask.saving() == Some(at)))
    }

    /// Write one thing at an item. The rights of the item decide: a write to an item of somebody
    /// else asks the user first, and the host refuses it without the answer.
    pub fn write_item(&mut self, at: ItemRef, write: ItemWrite, cx: &mut Context<Self>) {
        if self.item_busy(&at, cx) {
            return;
        }
        let Some(view) = self.items.known.get(&at) else {
            return;
        };
        // An edit is a change of the text that was shown under it.
        let editing = self.items.editing.as_ref();
        let from = editing
            .filter(|edit| edit.sends(&at, write.action()))
            .map_or(&view.item.revision, |edit| &edit.revision)
            .clone();
        match view.rights.of(write.action()).clone() {
            Right::Absent => {}
            Right::Denied(why) => self.toast(Tone::Warning, &why, cx),
            Right::Ask(who) => {
                let question = ItemsDialog::Confirm {
                    owners: Owners::of(&view.item),
                    item: at,
                    write,
                    who,
                    from,
                };
                self.ask_in_dialog(question, cx);
            }
            Right::Allowed => self.send_item_write(at, write, None, from, cx),
        }
    }

    /// Ask about an item. The answer that leads here can be late, and must not replace the dialog
    /// that the user is in.
    fn ask_in_dialog(&mut self, question: ItemsDialog, cx: &mut Context<Self>) {
        if self.items.dialog.is_some() {
            self.toast(
                Tone::Warning,
                "The item did not move, because a dialog is open. Move it again.",
                cx,
            );
        } else {
            // The editor of a field stays open under the question.
            self.items.dialog = Some(question);
            cx.notify();
        }
    }

    /// `confirmed` is who the user was asked about, and said yes. `from` is the item that the user
    /// changed.
    pub(super) fn send_item_write(
        &mut self,
        at: ItemRef,
        write: ItemWrite,
        confirmed: Option<Owners>,
        from: Revision,
        cx: &mut Context<Self>,
    ) {
        if self.item_busy(&at, cx) {
            return;
        }
        self.items.refused.remove(&at);
        self.note_sent(&at, &write, cx);
        if let ItemWrite::CreateStep { title } = &write
            && self.steps_are_items(at.provider)
        {
            self.create_step(at, title.clone(), confirmed);
            cx.notify();
            return;
        }
        let ask = Ask::Items(ItemsAsk::Write(at.clone(), write.action()));
        self.ask_providers(ask, |ask| ProvidersRequest::Write {
            ask,
            item: at,
            write,
            confirmed: confirmed.is_some(),
            owners: confirmed,
            revision: Some(from),
        });
        cx.notify();
    }

    fn item_refused(&mut self, at: ItemRef, action: Action, why: &Refusal, cx: &mut Context<Self>) {
        let key = self
            .items
            .known
            .get(&at)
            .map_or_else(|| at.item.to_string(), |view| self.item_key(view));
        self.items.sent.remove(&(at.clone(), action));
        // The user needs the new value to decide again.
        if matches!(why, Refusal::Conflict(_)) {
            self.ask_item(at.clone());
        }
        let why = why.to_string();
        self.toast(Tone::Error, &format!("{key} was refused: {why}"), cx);
        self.items.refused.insert(at, Refused { action, why });
    }

    /// A second write is made from what the item had before the first one, so it would undo it.
    /// It waits for the user until the first one is answered.
    pub(super) fn item_busy(&mut self, at: &ItemRef, cx: &mut Context<Self>) -> bool {
        let busy = self.item_saving(at);
        if busy {
            self.toast(
                Tone::Warning,
                "The last change of this item is on its way",
                cx,
            );
        }
        busy
    }

    pub fn comment_item(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        let text = self
            .items
            .inputs
            .as_ref()
            .map(|inputs| inputs.comment.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if !text.is_empty() {
            self.write_item(at, ItemWrite::Comment(text), cx);
        }
    }

    /// Put a person on the item, or take the person off.
    pub fn toggle_assignee(&mut self, at: ItemRef, person: Person, cx: &mut Context<Self>) {
        let Some(view) = self.items.known.get(&at) else {
            return;
        };
        let mut ids: Vec<String> = view
            .item
            .facts
            .people
            .iter()
            .map(|p| p.id.clone())
            .collect();
        match ids.iter().position(|id| *id == person.id) {
            Some(held) => {
                ids.remove(held);
            }
            None => ids.push(person.id),
        }
        self.write_item(at, ItemWrite::Assign(ids), cx);
    }

    /// Open an address of a provider. Only a web page opens.
    pub fn open_provider_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if web(url) {
            self.open_web_link(url.trim().to_string(), cx);
        }
    }

    // ── moving ──────────────────────────────────────────────────────

    pub fn carry_item(&mut self, carry: Option<Carry>, cx: &mut Context<Self>) {
        if self.items.carry != carry {
            self.items.carry = carry;
            cx.notify();
        }
    }

    /// Move an item to a column. A list does not know where a workflow lets the item go, so the
    /// item is read in full first.
    pub fn move_item(&mut self, at: ItemRef, target: Target, cx: &mut Context<Self>) {
        self.items.carry = None;
        let Some(view) = self.items.known.get(&at) else {
            return;
        };
        let may = view.rights.of(Action::State).usable();
        let workflow = self
            .binding(at.provider)
            .and_then(|binding| self.providers.info(binding))
            .is_some_and(|info| info.traits.states == kubiq_proto::providers::States::Workflow);
        let known = view.item.facts.depth == kubiq_proto::providers::Depth::Full;
        if may && workflow && !known {
            let ask = Ask::Items(ItemsAsk::Move(at.clone(), target));
            self.ask_providers(ask, |ask| ProvidersRequest::Item { ask, item: at });
            cx.notify();
            return;
        }
        self.go_on_moving(at, target, cx);
    }

    fn go_on_moving(&mut self, at: ItemRef, target: Target, cx: &mut Context<Self>) {
        let Some(view) = self.items.known.get(&at) else {
            return;
        };
        let name = self
            .binding(at.provider)
            .map_or_else(String::new, |binding| binding.title().to_string());
        match plan_move(view, &target, &name) {
            Move::Nothing => {}
            Move::To(option) => self.write_item(at, ItemWrite::State(option.id), cx),
            Move::Pick(options) => {
                let question = ItemsDialog::PickState {
                    item: at,
                    category: options[0].category,
                    options,
                    picked: 0,
                };
                self.ask_in_dialog(question, cx);
            }
            Move::No(why) => self.toast(Tone::Warning, &why, cx),
        }
        cx.notify();
    }

    // ── the browser ─────────────────────────────────────────────────

    /// Open the browser. With no provider, the tab that leads to the settings opens instead.
    pub fn browse_items(
        &mut self,
        purpose: BrowseFor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        if self.trackers().is_empty() {
            self.show_work_tab(WorkTab::Items, cx);
            return;
        }
        let choice = self
            .open_project(cx)
            .map(|open| open.prefs.work_browse.clone())
            .unwrap_or_default();
        self.items.dialog = Some(ItemsDialog::Browse(Box::new(Browse::new(purpose, choice))));
        self.ensure_item_inputs(window, cx);
        if let Some(inputs) = &self.items.inputs {
            let field = inputs.browse.clone();
            field.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn settle_browse(&mut self) {
        let Some(ItemsDialog::Browse(held)) = &self.items.dialog else {
            return;
        };
        let wanted = self.browse_question(held);
        if let Some(wanted) = wanted
            && held.list.asked.as_ref() != Some(&wanted)
        {
            self.ask_items(wanted, true);
        }
    }

    pub fn set_browse_closed(&mut self, closed: bool, cx: &mut Context<Self>) {
        self.change_items(true, |choice, _| choice.closed = closed, cx);
    }

    /// Show an item of the browser on its right. With several picks, a click also ticks it.
    pub fn browse_pick(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        let Some(ItemsDialog::Browse(held)) = &mut self.items.dialog else {
            return;
        };
        if held.purpose.several() && !held.picked.remove(&at) {
            held.picked.insert(at.clone());
        }
        held.at = Some(at.clone());
        self.ask_item(at);
        cx.notify();
    }

    /// The text of the browser stood still: it names one item, or it filters the list.
    fn browse_typed(&mut self, text: String) {
        let Some(ItemsDialog::Browse(held)) = &mut self.items.dialog else {
            return;
        };
        if held.text == text {
            return;
        }
        held.text = text.clone();
        held.jump = Jump::None;
        if !names_item(&text) {
            return;
        }
        let id = self.ask_providers(Ask::Items(ItemsAsk::Find), |ask| ProvidersRequest::Find {
            ask,
            text,
        });
        if let Some(ItemsDialog::Browse(held)) = &mut self.items.dialog {
            held.jump = Jump::Asked(id);
        }
    }

    fn apply_find(&mut self, id: TaskSrcQueryId, event: ProvidersEvent) {
        let Some(ItemsDialog::Browse(held)) = &mut self.items.dialog else {
            return;
        };
        if held.jump != Jump::Asked(id) {
            return;
        }
        match event {
            ProvidersEvent::Item { item, .. } => {
                let at = item.re();
                held.jump = Jump::Found(at.clone(), revision());
                held.at = Some(at);
                self.items.learn(*item);
            }
            ProvidersEvent::Refused { why, .. } => held.jump = Jump::Refused(why),
            _ => held.jump = Jump::Nothing,
        }
    }

    // ── fields and menus ────────────────────────────────────────────

    pub fn open_work_menu(&mut self, menu: WorkMenu, cx: &mut Context<Self>) {
        let menu = MenuId::Work(menu);
        if self.workbench.open_menu == Some(menu) {
            self.close_menu(cx);
        } else {
            self.open_menu(menu, cx);
        }
    }

    pub fn work_menu_open(&self, menu: WorkMenu) -> bool {
        self.workbench.open_menu == Some(MenuId::Work(menu))
    }

    /// The people that the assignee filter and the assignee picker offer, for one search text.
    pub fn ask_people(&mut self, providers: Vec<BindingId>, text: String) {
        self.items.people_for = Some(text.clone());
        for provider in providers {
            let ask = Ask::Items(ItemsAsk::People(provider));
            let old: Vec<TaskSrcQueryId> = self
                .providers
                .asking
                .iter()
                .filter(|(_, held)| **held == ask)
                .map(|(id, _)| *id)
                .collect();
            for id in old {
                self.drop_ask(Some(id));
            }
            let text = text.clone();
            self.ask_providers(ask, |ask| ProvidersRequest::People {
                ask,
                provider,
                text,
            });
        }
    }

    /// Open the assignee filter or the assignee picker, with an empty search.
    pub fn open_people_menu(
        &mut self,
        menu: WorkMenu,
        providers: Vec<BindingId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_work_menu(menu, cx);
        if !self.work_menu_open(menu) {
            return;
        }
        if let Some(inputs) = &self.items.inputs {
            let field = inputs.person.clone();
            field.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        }
        self.ask_people(providers, String::new());
    }

    fn ensure_item_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refill_typed(window, cx);
        if self.items.inputs.is_some() {
            return;
        }
        let line = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let area = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 16)
                    .placeholder(hint)
            })
        };
        let inputs = ItemInputs {
            search: line("Search title or #id\u{2026}", window, cx),
            person: line("Find a person\u{2026}", window, cx),
            value: line("Value\u{2026}", window, cx),
            comment: area("Write a comment\u{2026}", window, cx),
            edit_title: line("Title", window, cx),
            edit_body: area("Description", window, cx),
            step: line("Add a step\u{2026}", window, cx),
            browse: line("Search title or #id, or paste a URL\u{2026}", window, cx),
            title: line("What needs doing?", window, cx),
            text: area("More, if it helps", window, cx),
            entry: area("Write the comment\u{2026}", window, cx),
            tool: line("File, line or code\u{2026}", window, cx),
        };
        cx.subscribe(&inputs.search, |this, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = field.read(cx).value().trim().to_string();
                this.items.typing = Some(later(cx, move |this| this.items.text = text));
            }
        })
        .detach();
        cx.subscribe(&inputs.browse, |this, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = field.read(cx).value().trim().to_string();
                this.items.typing = Some(later(cx, move |this| this.browse_typed(text)));
            }
        })
        .detach();
        cx.subscribe(&inputs.person, |this, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = field.read(cx).value().trim().to_string();
                if this.items.people_for.as_ref() == Some(&text) {
                    return;
                }
                let who = match this.workbench.open_menu {
                    Some(MenuId::Work(WorkMenu::AssignTo)) => {
                        this.items.picked.iter().map(|at| at.provider).collect()
                    }
                    Some(MenuId::Work(WorkMenu::BrowseAssignee)) => match &this.items.dialog {
                        Some(ItemsDialog::Browse(held)) => held.choice.shown(&this.trackers()),
                        _ => return,
                    },
                    _ => this.items_choice(cx).shown(&this.trackers()),
                };
                this.items.person_typing = Some(later(cx, move |this| this.ask_people(who, text)));
            }
        })
        .detach();
        cx.subscribe(&inputs.tool, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        // The count of *Publish* follows the entry that is typed.
        cx.subscribe(&inputs.entry, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        for field in [&inputs.title, &inputs.edit_title] {
            cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        cx.subscribe(&inputs.step, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(at) = this.items.picked.clone()
            {
                this.add_step(at, cx);
            }
            cx.notify();
        })
        .detach();
        self.items.inputs = Some(inputs);
    }
}

/// Do something when the keys stood still.
fn later(cx: &mut Context<AppState>, then: impl FnOnce(&mut AppState) + 'static) -> gpui::Task<()> {
    cx.spawn(async move |this: gpui::WeakEntity<AppState>, cx| {
        cx.background_executor().timer(TYPING).await;
        let _ = this.update(cx, |this, cx| {
            then(this);
            cx.notify();
        });
    })
}

/// *Everyone* is a filter that filters nothing.
fn everyone_is_empty(whose: Vec<Whose>) -> Vec<Whose> {
    if whose.contains(&Whose::Everyone) {
        Vec::new()
    } else {
        whose
    }
}
