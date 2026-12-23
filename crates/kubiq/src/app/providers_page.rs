//! The settings of the project providers: the list, the page of one, Explore, and Ways to work.
//!
//! A page edits its own copy of the binding and sends it whole. Every question about it carries
//! that copy, so a test runs on what is on screen and not on what was saved.

use super::*;

use gpui_component::input::InputEvent;
use kubiq_proto::ids::BindingId;
use kubiq_proto::providers::{
    AgentRight, Category, CycleFilter, Others, ProvidersEvent, ProvidersRequest, Role, StateLabel,
    StateSetup, StepsPolicy, Way, Whose, Work,
};
use kubiq_proto::tasksrc::{Binding, FacetValue, ProviderInfo};

use crate::state::providers::{Ask, Totals};
use crate::state::providers_page::{
    Explore, ExploreTab, Found, Group, ProviderPage, ProvidersMenu, SettingsAsk, Test, text_key,
    typed,
};

/// How long the page waits after a change before it counts the matches again.
const COUNT_AFTER: Duration = Duration::from_millis(700);

/// Which of the three ends of the work a state is picked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkEnd {
    Start,
    Pull,
    End,
}

/// One of the four rights of an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentAct {
    Read,
    Comment,
    State,
    Pull,
}

impl AppState {
    // ── The list ────────────────────────────────────────────────────

    /// Open the project settings on the project providers.
    pub fn open_providers_settings(&mut self, cx: &mut Context<Self>) {
        self.open_edit_project(cx);
        self.set_sink_project_nav(ProjectNav(ext_ids::PROJECT_PROVIDERS), cx);
    }

    /// The section arrives on screen: count what each provider in use matches.
    pub(crate) fn on_show_providers(&mut self, cx: &mut Context<Self>) {
        self.settle_providers(cx);
        self.bus.send(Message::ListConnections);
        let active: Vec<Binding> = self
            .providers
            .active()
            .filter(|row| row.refused.is_none())
            .map(|row| row.binding.clone())
            .collect();
        for binding in active {
            let ask = Ask::Settings(SettingsAsk::Row(binding.id));
            self.ask_providers(ask, |ask| ProvidersRequest::Test {
                ask,
                provider: Box::new(binding),
            });
        }
    }

    /// Open the *Add project provider* dialog. The only connection there is, is picked.
    pub fn open_add_provider(&mut self, cx: &mut Context<Self>) {
        let held = &self.workbench.settings.host.connections;
        let first = self.providers.connections(held).first().map(|one| one.id);
        self.providers.adding = Some(first);
        cx.notify();
    }

    pub fn close_add_provider(&mut self, cx: &mut Context<Self>) {
        self.providers.adding = None;
        self.close_providers_menu(cx);
    }

    pub fn pick_add_connection(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        self.providers.adding = Some(Some(connection));
        cx.notify();
    }

    /// Make a draft on a connection and open its page.
    pub fn create_provider_draft(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(mut binding) = self
            .connection(connection)
            .and_then(|held| self.providers.info_for(held))
            .map(|info| Binding::draft(info, connection))
        else {
            return;
        };
        binding.setup.colour = self.providers.rows.len();
        binding.setup.keep_in_step = self.providers.keeps_in_step();
        self.providers.adding = None;
        self.send_providers(ProvidersRequest::Save {
            provider: Box::new(binding.clone()),
        });
        self.show_provider_page(binding, cx);
    }

    pub fn open_provider(&mut self, id: BindingId, cx: &mut Context<Self>) {
        if let Some(binding) = self.providers.row(id).map(|row| row.binding.clone()) {
            self.show_provider_page(binding, cx);
        }
    }

    fn show_provider_page(&mut self, binding: Binding, cx: &mut Context<Self>) {
        self.close_providers_menu(cx);
        let page = ProviderPage::new(binding);
        self.detail_begin(page_values(&page));
        self.providers.page = Some(page);
        self.ask_provider_containers();
        self.ask_provider_description();
        cx.notify();
    }

    /// The host sent the configuration again. An open page takes the new values when it holds no
    /// change of its own, and closes when its provider is gone.
    pub(super) fn settle_provider_page(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.providers.page.as_ref() else {
            return;
        };
        let held = self
            .providers
            .row(page.saved.id)
            .map(|row| row.binding.clone());
        let Some(held) = held else {
            return;
        };
        if held == page.saved {
            return;
        }
        let clean = !page.dirty();
        if let Some(page) = &mut self.providers.page {
            page.saved = held.clone();
            if clean {
                page.binding = held;
                page.inputs.clear();
            }
            self.workbench.settings.detail.snapshot = vec![page_value(&page.saved)];
        }
        cx.notify();
    }

    // ── The page: questions ─────────────────────────────────────────

    pub(super) fn ask_provider_containers(&mut self) {
        let Some(page) = &self.providers.page else {
            return;
        };
        let (provider, connection) = (page.binding.provider.clone(), page.binding.connection);
        self.ask_providers(Ask::Settings(SettingsAsk::Containers), |ask| {
            ProvidersRequest::Containers {
                ask,
                provider,
                connection,
            }
        });
    }

    fn ask_provider_description(&mut self) {
        let Some(provider) = self.page_to_send() else {
            return;
        };
        self.ask_providers(Ask::Settings(SettingsAsk::Describe), |ask| {
            ProvidersRequest::Describe { ask, provider }
        });
    }

    /// The page's binding, when it names a container.
    fn page_to_send(&self) -> Option<Box<Binding>> {
        self.providers
            .page
            .as_ref()
            .filter(|page| page.located())
            .map(|page| Box::new(page.binding.clone()))
    }

    /// Test the page as it stands.
    pub fn test_provider(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.page_to_send() else {
            return;
        };
        self.drop_settings_asks(&[SettingsAsk::Test, SettingsAsk::Count]);
        self.ask_providers(Ask::Settings(SettingsAsk::Test), |ask| {
            ProvidersRequest::Test { ask, provider }
        });
        if let Some(page) = &mut self.providers.page {
            page.test = Test::Running;
        }
        cx.notify();
    }

    /// Forget questions whose answer would now be about something else.
    fn drop_settings_asks(&mut self, which: &[SettingsAsk]) {
        self.providers
            .asking
            .retain(|_, ask| !matches!(ask, Ask::Settings(one) if which.contains(one)));
    }

    /// A setting changed: count again once the user stops.
    fn count_later(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.providers.page else {
            return;
        };
        page.edits += 1;
        let (edits, id) = (page.edits, page.binding.id);
        if !page.located() || !page.binding.setup.tracker {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COUNT_AFTER).await;
            let _ = this.update(cx, |this, _| this.count_provider(id, edits));
        })
        .detach();
    }

    fn count_provider(&mut self, id: BindingId, edits: u64) {
        let current = self.providers.page.as_ref().is_some_and(|page| {
            page.binding.id == id && page.edits == edits && page.test != Test::Running
        });
        let Some(provider) = self.page_to_send().filter(|_| current) else {
            return;
        };
        self.drop_settings_asks(&[SettingsAsk::Count]);
        self.ask_providers(Ask::Settings(SettingsAsk::Count), |ask| {
            ProvidersRequest::Test { ask, provider }
        });
    }

    /// One answer for the settings pages.
    pub(super) fn apply_provider_settings(
        &mut self,
        id: kubiq_proto::ids::TaskSrcQueryId,
        ask: SettingsAsk,
        event: ProvidersEvent,
        cx: &mut Context<Self>,
    ) {
        if let SettingsAsk::Row(binding) = ask {
            self.apply_row_count(binding, event);
            return;
        }
        if ask == SettingsAsk::Explore {
            self.apply_explored(id, event);
            return;
        }
        let Some(page) = &mut self.providers.page else {
            return;
        };
        match (ask, event) {
            (SettingsAsk::Containers, ProvidersEvent::Containers { rows, .. }) => {
                // The names are the provider's, so a renamed container shows its new one.
                page.containers = Some(rows);
            }
            (SettingsAsk::Describe, ProvidersEvent::Described { description, .. }) => {
                page.description = Some(*description);
                self.count_later(cx);
            }
            (SettingsAsk::Test, ProvidersEvent::Tested { report, .. }) => {
                page.count = Some((report.matches, report.mine));
                page.refused = None;
                page.test = Test::Done(report);
            }
            (SettingsAsk::Count, ProvidersEvent::Tested { report, .. }) => {
                page.count = Some((report.matches, report.mine));
            }
            (SettingsAsk::Test, ProvidersEvent::Refused { why, .. }) => {
                page.test = Test::Refused(why);
                page.count = None;
            }
            (SettingsAsk::Count, ProvidersEvent::Refused { .. }) => page.count = None,
            (SettingsAsk::Containers, ProvidersEvent::Refused { why, .. }) => {
                page.containers = Some(Vec::new());
                page.refused = Some(why);
            }
            (_, ProvidersEvent::Refused { why, .. }) => page.refused = Some(why),
            _ => {}
        }
    }

    fn apply_row_count(&mut self, id: BindingId, event: ProvidersEvent) {
        match event {
            ProvidersEvent::Tested { report, .. } => {
                if let Some(matches) = report.matches {
                    let mine = report.mine.unwrap_or_default();
                    self.providers.totals.insert(id, Totals { matches, mine });
                }
            }
            ProvidersEvent::Refused { why, .. } => {
                self.providers.totals.remove(&id);
                if let Some(row) = self
                    .providers
                    .rows
                    .iter_mut()
                    .find(|row| row.binding.id == id)
                {
                    row.refused = Some(why);
                }
            }
            _ => {}
        }
    }

    // ── The page: edits ─────────────────────────────────────────────

    /// Change the page's settings, and count again.
    pub fn edit_provider(
        &mut self,
        change: impl FnOnce(&mut ProviderPage),
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = &mut self.providers.page {
            change(page);
        }
        self.count_later(cx);
        cx.notify();
    }

    pub fn pick_provider_connection(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(info) = self
            .connection(connection)
            .and_then(|held| self.providers.info_for(held))
            .cloned()
        else {
            return;
        };
        let Some(page) = &mut self.providers.page else {
            return;
        };
        page.set_connection(&info, connection);
        self.drop_page_asks();
        self.ask_provider_containers();
        self.ask_provider_description();
        cx.notify();
    }

    pub fn pick_provider_container(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(page) = &mut self.providers.page else {
            return;
        };
        let Some(container) = page
            .containers
            .as_ref()
            .and_then(|rows| rows.get(index))
            .cloned()
        else {
            return;
        };
        page.set_container(&container);
        self.drop_page_asks();
        self.ask_provider_description();
        cx.notify();
    }

    fn drop_page_asks(&mut self) {
        self.drop_settings_asks(&[
            SettingsAsk::Containers,
            SettingsAsk::Describe,
            SettingsAsk::Test,
            SettingsAsk::Count,
        ]);
    }

    /// *Use it for*: work items, or pull requests.
    pub fn toggle_provider_use(&mut self, tracker: bool, cx: &mut Context<Self>) {
        self.edit_provider(
            |page| {
                let setup = &mut page.binding.setup;
                if tracker {
                    setup.tracker = !setup.tracker;
                } else {
                    setup.forge = !setup.forge;
                }
                // The test tried what was ticked then.
                page.test = Test::None;
            },
            cx,
        );
    }

    pub fn toggle_provider_team(&mut self, team: FacetValue, cx: &mut Context<Self>) {
        self.edit_provider(|page| toggle(&mut page.binding.setup.teams, team), cx);
    }

    pub fn toggle_provider_repo(&mut self, repo: FacetValue, cx: &mut Context<Self>) {
        self.edit_provider(|page| toggle(&mut page.binding.setup.repos, repo), cx);
    }

    pub fn toggle_provider_area(&mut self, area: String, cx: &mut Context<Self>) {
        self.edit_provider(
            |page| {
                let areas = &mut page.binding.setup.areas;
                match areas.iter().position(|held| *held == area) {
                    Some(at) => {
                        areas.remove(at);
                    }
                    None => areas.push(area),
                }
            },
            cx,
        );
    }

    /// Whether Kubiq writes to the items, or only shows them.
    pub fn set_provider_view_only(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit_provider(|page| page.binding.setup.view_only = on, cx);
    }

    pub fn set_provider_colour(&mut self, colour: usize, cx: &mut Context<Self>) {
        self.edit_provider(|page| page.binding.setup.colour = colour, cx);
    }

    pub fn toggle_provider_group(&mut self, group: Group, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.providers.page
            && page.located()
            && !page.open.remove(&group)
        {
            page.open.insert(group);
        }
        cx.notify();
    }

    pub fn toggle_provider_whose(&mut self, one: Whose, cx: &mut Context<Self>) {
        self.edit_provider(|page| page.toggle_whose(one), cx);
    }

    pub fn set_provider_others(&mut self, others: Others, cx: &mut Context<Self>) {
        self.edit_provider(|page| page.binding.setup.others = others, cx);
    }

    /// The role of one type. The provider's own suggestion is not stored.
    pub fn set_provider_type(
        &mut self,
        name: String,
        role: Role,
        suggested: Role,
        cx: &mut Context<Self>,
    ) {
        self.edit_provider(
            |page| {
                let types = &mut page.binding.setup.types;
                if role == suggested {
                    types.remove(&name);
                } else {
                    types.insert(name, role);
                }
            },
            cx,
        );
    }

    /// Change what the user said about one state. What equals the provider's own is not stored.
    pub fn set_provider_state(
        &mut self,
        id: String,
        suggested: Category,
        change: impl FnOnce(&mut StateSetup),
        cx: &mut Context<Self>,
    ) {
        self.edit_provider(
            |page| {
                let own = StateSetup {
                    category: suggested,
                    hidden: false,
                };
                let states = &mut page.binding.setup.states;
                let mut held = states.get(&id).copied().unwrap_or(own);
                change(&mut held);
                if held == own {
                    states.remove(&id);
                } else {
                    states.insert(id, held);
                }
            },
            cx,
        );
    }

    /// Turn the typed label into a state. A new one stands for Review, the state that an
    /// open-or-closed tracker most often lacks.
    pub fn add_provider_label(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.providers.page else {
            return;
        };
        let label = page
            .inputs
            .get(text_key::LABEL)
            .map(|input| input.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let known = page
            .binding
            .setup
            .state_labels
            .iter()
            .any(|held| held.label == label);
        if label.is_empty() || known {
            return;
        }
        self.edit_provider(
            |page| {
                page.binding.setup.state_labels.push(StateLabel {
                    label,
                    category: Category::Review,
                });
                // Made again, empty, on the next frame.
                page.inputs.remove(text_key::LABEL);
            },
            cx,
        );
    }

    /// What Kubiq sets at one point of the work. `on` is off for *Do not change it*, and `state` is
    /// `None` for the first state that fits. A pull request sets only a state that was picked.
    pub fn set_provider_end(
        &mut self,
        end: WorkEnd,
        on: bool,
        state: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.edit_provider(
            |page| {
                let setup = &mut page.binding.setup;
                match end {
                    WorkEnd::Start => (setup.work_state, setup.start_state) = (on, state),
                    WorkEnd::Pull => setup.pull_state = state,
                    WorkEnd::End => (setup.finish_state, setup.end_state) = (on, state),
                }
            },
            cx,
        );
    }

    pub fn set_provider_cycle(&mut self, cycle: CycleFilter, cx: &mut Context<Self>) {
        self.edit_provider(|page| page.binding.setup.cycle = cycle, cx);
    }

    pub fn set_provider_agent(&mut self, act: AgentAct, right: AgentRight, cx: &mut Context<Self>) {
        self.edit_provider(
            |page| {
                let agents = &mut page.binding.setup.agents;
                match act {
                    AgentAct::Read => agents.read = right,
                    AgentAct::Comment => agents.comment = right,
                    AgentAct::State => agents.state = right,
                    AgentAct::Pull => agents.pull = right,
                }
            },
            cx,
        );
    }

    // ── The page: its end ───────────────────────────────────────────

    /// Save the page. `activate` takes the draft into use. The caller's button is off while
    /// something is missing, and this checks it again.
    pub fn save_provider(&mut self, activate: bool, cx: &mut Context<Self>) {
        let Some(page) = &self.providers.page else {
            return;
        };
        let Some(info) = self.providers.info(&page.binding) else {
            return;
        };
        let mut binding = page.binding.clone();
        let ready = if binding.setup.draft {
            !activate || page.missing(&info.traits).is_empty()
        } else {
            page.cannot_save(&info.traits).is_none()
        };
        if !ready {
            return;
        }
        if activate {
            binding.setup.draft = false;
        }
        let name = binding.title().to_string();
        let text = match (activate, binding.setup.draft) {
            (true, _) => format!("Activated {name}. Its items show in the Tasks mode."),
            (false, true) => format!("Saved the draft {name}."),
            (false, false) => format!("Saved {name}."),
        };
        self.send_providers(ProvidersRequest::Save {
            provider: Box::new(binding),
        });
        self.close_provider_page(cx);
        self.toast(crate::state::settings::Status::Ok, &text, cx);
    }

    /// Remove a provider in use, or discard a draft. The page asked in place first.
    pub fn remove_provider(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = &self.providers.page {
            let provider = page.saved.id;
            self.send_providers(ProvidersRequest::Remove { provider });
        }
        self.close_provider_page(cx);
    }

    /// The page's Back, Cancel and Escape, with the leave guard.
    pub fn provider_back(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.providers.page else {
            return;
        };
        if self.detail_may_leave(page_values(page), cx) {
            self.close_provider_page(cx);
        }
    }

    pub fn close_provider_page(&mut self, cx: &mut Context<Self>) {
        self.providers.page = None;
        self.drop_page_asks();
        self.workbench.settings.detail.confirm_back = false;
        self.workbench.settings.detail.confirm_delete = false;
        self.close_providers_menu(cx);
    }

    /// Leave the project for the form of the page's connection.
    pub fn reconnect_provider(
        &mut self,
        connection: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_detail_may_go(window, cx, move |this, window, cx| {
            this.open_connectors_settings(cx);
            this.reconnect(connection, window, cx);
        });
    }

    /// *New connection…*: leave the project for the page that makes one.
    pub fn new_provider_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.providers.adding = None;
        self.settings_detail_may_go(window, cx, |this, window, cx| {
            this.open_connectors_settings(cx);
            this.open_connect(window, cx);
        });
    }

    // ── Explore ─────────────────────────────────────────────────────

    /// Open the Explore dialog on the page as it stands. It only reads.
    pub fn open_explore(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.page_to_send() else {
            return;
        };
        let binding = (*provider).clone();
        let tab = if binding.setup.tracker {
            ExploreTab::Items
        } else {
            ExploreTab::Pulls
        };
        let ask = self.ask_providers(Ask::Settings(SettingsAsk::Explore), |ask| {
            ProvidersRequest::Explore { ask, provider }
        });
        self.providers.explore = Some(Explore {
            ask,
            binding,
            tab,
            found: None,
            refused: None,
            filter: None,
        });
        cx.notify();
    }

    fn apply_explored(&mut self, id: kubiq_proto::ids::TaskSrcQueryId, event: ProvidersEvent) {
        let Some(explore) = self
            .providers
            .explore
            .as_mut()
            .filter(|explore| explore.ask == id)
        else {
            return;
        };
        match event {
            ProvidersEvent::Explored {
                items,
                pulls,
                description,
                ..
            } => {
                explore.found = Some(Found {
                    items,
                    pulls,
                    description: *description,
                });
            }
            ProvidersEvent::Refused { why, .. } => explore.refused = Some(why),
            _ => {}
        }
    }

    pub fn set_explore_tab(&mut self, tab: ExploreTab, cx: &mut Context<Self>) {
        if let Some(explore) = &mut self.providers.explore {
            explore.tab = tab;
        }
        cx.notify();
    }

    pub fn close_explore(&mut self, cx: &mut Context<Self>) {
        self.providers.explore = None;
        cx.notify();
    }

    // ── Ways to work ────────────────────────────────────────────────

    pub fn set_default_way(&mut self, way: Way, cx: &mut Context<Self>) {
        self.set_work(|work| work.way = way, cx);
    }

    pub fn set_steps_policy(&mut self, steps: StepsPolicy, cx: &mut Context<Self>) {
        self.set_work(|work| work.steps = steps, cx);
    }

    fn set_work(&mut self, change: impl FnOnce(&mut Work), cx: &mut Context<Self>) {
        let mut work = self.providers.work;
        change(&mut work);
        if work != self.providers.work {
            self.providers.work = work;
            self.send_providers(ProvidersRequest::SetWork { work });
        }
        cx.notify();
    }

    /// *Keep copies in step automatically*. One switch, kept on every provider of the project.
    pub fn set_keep_in_step(&mut self, on: bool, cx: &mut Context<Self>) {
        let mut changed = Vec::new();
        for row in &mut self.providers.rows {
            if row.binding.setup.keep_in_step != on {
                row.binding.setup.keep_in_step = on;
                changed.push(row.binding.clone());
            }
        }
        for binding in changed {
            self.send_providers(ProvidersRequest::Save {
                provider: Box::new(binding),
            });
        }
        cx.notify();
    }

    // ── Menus and text fields ───────────────────────────────────────

    /// Open one picker of the settings pages, or close it.
    pub fn open_providers_menu(&mut self, menu: ProvidersMenu, cx: &mut Context<Self>) {
        if self.providers_menu_open(&menu) {
            self.close_providers_menu(cx);
            return;
        }
        self.providers.menu = Some(menu);
        self.open_menu(MenuId::Providers, cx);
    }

    pub fn providers_menu_open(&self, menu: &ProvidersMenu) -> bool {
        self.workbench.open_menu == Some(MenuId::Providers)
            && self.providers.menu.as_ref() == Some(menu)
    }

    pub fn close_providers_menu(&mut self, cx: &mut Context<Self>) {
        self.providers.menu = None;
        if self.workbench.open_menu == Some(MenuId::Providers) {
            self.close_menu(cx);
        }
        cx.notify();
    }

    /// Keep one text buffer for each text field that the page draws, seeded from its binding. Run
    /// once a frame from `Render`, where there is a window. No `cx.notify()`.
    pub(super) fn ensure_provider_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(explore) = &mut self.providers.explore
            && explore.filter.is_none()
        {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter\u{2026}"));
            // The list is filtered as it is drawn, so a key only has to draw it again.
            cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
            explore.filter = Some(input);
        }
        let Some(page) = &mut self.providers.page else {
            return;
        };
        let setup = &page.binding.setup;
        let mut wanted = vec![
            (
                text_key::NAME.to_string(),
                setup.name.clone(),
                String::new(),
            ),
            (
                text_key::QUERY.to_string(),
                setup.query.clone(),
                String::new(),
            ),
            (
                text_key::PATTERN.to_string(),
                setup.branch_pattern.clone(),
                kubiq_proto::providers::Setup::pattern(),
            ),
            (
                text_key::LABEL.to_string(),
                String::new(),
                "in review".to_string(),
            ),
        ];
        if let (Some(described), Some(new_type)) = (&page.description, page.new_type()) {
            for key in &new_type.required {
                let field = described.fields.iter().find(|field| field.key == *key);
                if field.is_none_or(|field| typed(field.kind, &field.values)) {
                    let value = setup.new_values.get(key).cloned().unwrap_or_default();
                    wanted.push((text_key::value(key), value, String::new()));
                }
            }
        }
        page.inputs
            .retain(|key, _| wanted.iter().any(|(want, ..)| want == key));
        let mut made = Vec::new();
        for (key, value, placeholder) in wanted {
            if page.inputs.contains_key(&key) {
                continue;
            }
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            });
            made.push((key, input));
        }
        for (key, input) in made {
            let field = key.clone();
            // The subscription lives as long as the buffer: it goes when the page drops it.
            cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.type_provider_text(&field, value, cx);
                }
            })
            .detach();
            if let Some(page) = &mut self.providers.page {
                page.inputs.insert(key, input);
            }
        }
    }

    /// One text field changed.
    pub fn type_provider_text(&mut self, key: &str, value: String, cx: &mut Context<Self>) {
        let value_of = key.strip_prefix("value:").map(str::to_string);
        self.edit_provider(
            |page| {
                let setup = &mut page.binding.setup;
                match (key, value_of) {
                    (text_key::NAME, _) => setup.name = value,
                    (text_key::QUERY, _) => setup.query = value,
                    (text_key::PATTERN, _) => setup.branch_pattern = value,
                    (_, Some(field)) => set_value(setup, field, value),
                    _ => {}
                }
            },
            cx,
        );
    }

    /// The value of one required field of a new item.
    pub fn set_provider_value(&mut self, field: String, value: String, cx: &mut Context<Self>) {
        self.edit_provider(|page| set_value(&mut page.binding.setup, field, value), cx);
    }

    /// What the page's provider is.
    pub fn provider_info(&self) -> Option<&ProviderInfo> {
        self.providers
            .page
            .as_ref()
            .and_then(|page| self.providers.info(&page.binding))
    }
}

fn set_value(setup: &mut kubiq_proto::providers::Setup, field: String, value: String) {
    if value.trim().is_empty() {
        setup.new_values.remove(&field);
    } else {
        setup.new_values.insert(field, value);
    }
}

fn toggle(held: &mut Vec<FacetValue>, one: FacetValue) {
    match held.iter().position(|value| value.id == one.id) {
        Some(at) => {
            held.remove(at);
        }
        None => held.push(one),
    }
}

/// The page's draft as the leave guard compares it.
fn page_values(page: &ProviderPage) -> Vec<String> {
    vec![page_value(&page.binding)]
}

fn page_value(binding: &Binding) -> String {
    serde_json::to_string(binding).unwrap_or_default()
}
