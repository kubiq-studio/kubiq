//! The settings of one project provider: the page's draft, what the provider said about its
//! container, and the sentences that the closed groups show.
//!
//! The page edits a [`Binding`] of its own and sends it whole. Nothing here draws, and nothing here
//! asks which provider it is.

use std::collections::{BTreeMap, BTreeSet};

use gpui::Entity;
use gpui_component::input::InputState;
use kubiq_proto::ids::{BindingId, ConnectionId, TaskSrcQueryId};
use kubiq_proto::providers::{
    AgentRight, Category, CycleFilter, Description, FieldKind, FieldSetup, ItemView, Others,
    PullRow, Refusal, Role, Setup, StandardField, StateInfo, States, TestReport, Traits, TypeInfo,
    Whose,
};
use kubiq_proto::tasksrc::{Binding, ProviderInfo, RemoteContainer};

/// What the settings pages asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAsk {
    Containers,
    Describe,
    /// The Test button.
    Test,
    /// The count under the header, after a change.
    Count,
    /// The count of one row of the list.
    Row(BindingId),
    Explore,
}

/// Which picker is open. One menu of the window is open at a time, and this says which.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvidersMenu {
    /// The connection of a new project provider.
    AddConnection,
    Connection,
    Container,
    Person,
    /// The role of one type, by name.
    Type(String),
    /// The category of one state, by id.
    State(String),
    /// The category of one label that stands for a state, by position.
    Label(usize),
    Start,
    Pull,
    End,
    Teams,
    Repos,
    Areas,
    /// The standard field that one custom field fills, by key.
    Fills(String),
    NewType,
    /// The value of one required field, by key.
    Value(String),
}

/// The nine groups of settings, in drawn order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Scope,
    Assignee,
    Types,
    States,
    Filters,
    Fields,
    NewItem,
    Work,
    Agents,
}

impl Group {
    pub const ALL: [Group; 9] = [
        Group::Scope,
        Group::Assignee,
        Group::Types,
        Group::States,
        Group::Filters,
        Group::Fields,
        Group::NewItem,
        Group::Work,
        Group::Agents,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Scope => "Scope",
            Group::Assignee => "Assignee",
            Group::Types => "Types",
            Group::States => "States",
            Group::Filters => "Filters",
            Group::Fields => "Fields",
            Group::NewItem => "New item",
            Group::Work => "Work on this",
            Group::Agents => "Agents",
        }
    }

    /// Whether the group says something about this provider. All but three are about work items.
    pub fn shown(self, setup: &Setup) -> bool {
        match self {
            Group::Scope | Group::Work | Group::Agents => true,
            Group::NewItem => setup.tracker && !setup.view_only,
            _ => setup.tracker,
        }
    }
}

/// One thing that a draft needs before it can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Container,
    Use,
    Name,
    Pattern,
    Test,
}

impl Need {
    /// What the user does about it.
    pub fn verb(self, traits: &Traits) -> String {
        match self {
            Need::Container => format!("choose the {}", container_word(traits)),
            Need::Use => "tick what it is used for".into(),
            Need::Name => "type a name".into(),
            Need::Pattern => "correct the branch pattern".into(),
            Need::Test => "test".into(),
        }
    }
}

/// What the last test found. A change of the connection or the container clears it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Test {
    #[default]
    None,
    Running,
    Done(TestReport),
    Refused(Refusal),
}

impl Test {
    pub fn passed(&self) -> bool {
        matches!(self, Test::Done(report) if report.passed())
    }
}

/// The text fields of the page, by [`text_key`]. A buffer needs a window, so
/// `AppState::ensure_provider_inputs` makes them.
pub type Inputs = BTreeMap<String, Entity<InputState>>;

pub mod text_key {
    pub const NAME: &str = "name";
    pub const QUERY: &str = "query";
    pub const PATTERN: &str = "pattern";
    /// The label that *Add* turns into a state.
    pub const LABEL: &str = "label";
    /// The filter box of the Explore dialog.
    pub const EXPLORE: &str = "explore";

    /// The value of a required field.
    pub fn value(field: &str) -> String {
        format!("value:{field}")
    }
}

/// The page of one project provider.
pub struct ProviderPage {
    /// What the page shows and edits.
    pub binding: Binding,
    /// What the host holds.
    pub saved: Binding,
    /// `None` is a list that did not arrive yet.
    pub containers: Option<Vec<RemoteContainer>>,
    pub description: Option<Description>,
    /// The last refusal of a question about the connection or the container.
    pub refused: Option<Refusal>,
    pub test: Test,
    /// How many items the settings match, and how many are the user's.
    pub count: Option<(Option<u32>, Option<u32>)>,
    /// The newest edit that waits for a count. An older timer finds another number and does
    /// nothing.
    pub edits: u64,
    pub open: BTreeSet<Group>,
    pub inputs: Inputs,
}

impl ProviderPage {
    pub fn new(binding: Binding) -> Self {
        Self {
            saved: binding.clone(),
            binding,
            containers: None,
            description: None,
            refused: None,
            test: Test::None,
            count: None,
            edits: 0,
            open: BTreeSet::new(),
            inputs: Inputs::new(),
        }
    }

    pub fn dirty(&self) -> bool {
        self.binding != self.saved
    }

    pub fn located(&self) -> bool {
        !self.binding.container.as_str().is_empty()
    }

    /// Whether the name is still the page's own: empty, the container's, or what a new one starts
    /// with. A name that the user typed is never replaced.
    pub fn auto_name(&self) -> bool {
        let name = self.binding.setup.name.trim();
        name.is_empty()
            || name == self.binding.setup.container_name
            || (name.starts_with("New ") && name.ends_with(" project provider"))
    }

    /// Use another connection. Every answer below it belongs to the old one, so the settings start
    /// again. The name, the colour and the id stay.
    pub fn set_connection(&mut self, info: &ProviderInfo, connection: ConnectionId) {
        if self.binding.connection == connection && self.binding.provider == info.id {
            return;
        }
        if self.binding.provider == info.id {
            // Another account at the same provider can reach the same container.
            self.binding.connection = connection;
        } else {
            let auto = self.auto_name();
            let mut fresh = Binding::draft(info, connection);
            fresh.id = self.binding.id;
            fresh.setup.colour = self.binding.setup.colour;
            fresh.setup.draft = self.binding.setup.draft;
            fresh.setup.keep_in_step = self.binding.setup.keep_in_step;
            if !auto {
                fresh.setup.name = self.binding.setup.name.clone();
            }
            self.binding = fresh;
            self.description = None;
            self.inputs.clear();
        }
        self.containers = None;
        self.clear_answers();
    }

    /// Choose the container. Everything that names something inside the old one goes.
    pub fn set_container(&mut self, container: &RemoteContainer) {
        if self.binding.container == container.id {
            return;
        }
        let auto = self.auto_name();
        self.binding.container = container.id.clone();
        self.binding.lanes.clear();
        self.binding.kinds.clear();
        self.binding.priorities.clear();
        self.binding.filter = Default::default();
        let setup = &mut self.binding.setup;
        setup.container_name = container.name.clone();
        if auto {
            setup.name = container.name.clone();
        }
        setup.teams.clear();
        setup.repos.clear();
        setup
            .whose
            .retain(|one| !matches!(one, Whose::Person { .. }));
        setup.types.clear();
        setup.states.clear();
        setup.state_labels.clear();
        setup.start_state = None;
        setup.pull_state = None;
        setup.end_state = None;
        setup.areas.clear();
        setup.query.clear();
        setup.fields.clear();
        setup.new_type = None;
        setup.new_values.clear();
        self.description = None;
        self.inputs.clear();
        self.clear_answers();
    }

    fn clear_answers(&mut self) {
        self.refused = None;
        self.test = Test::None;
        self.count = None;
    }

    /// What a draft still needs before it can be used, in the order the page asks for it.
    pub fn missing(&self, traits: &Traits) -> Vec<String> {
        let needs = self.needs().into_iter();
        needs
            .filter(|(_, done)| !done)
            .map(|(need, _)| need.verb(traits))
            .collect()
    }

    /// Everything that a draft needs, and whether it has it.
    pub fn needs(&self) -> Vec<(Need, bool)> {
        let setup = &self.binding.setup;
        vec![
            (Need::Container, self.located()),
            (Need::Use, setup.tracker || setup.forge),
            (Need::Name, !setup.name.trim().is_empty()),
            (
                Need::Pattern,
                Setup::pattern_error(&setup.branch_pattern).is_none(),
            ),
            (Need::Test, self.test.passed()),
        ]
    }

    /// Why Save is off for a provider in use, or `None`. It needs no new test, unless it now points
    /// at something else.
    pub fn cannot_save(&self, traits: &Traits) -> Option<String> {
        if !self.dirty() {
            return Some("No changes.".into());
        }
        let moved = self.binding.container != self.saved.container
            || self.binding.connection != self.saved.connection;
        let missing: Vec<String> = self
            .missing(traits)
            .into_iter()
            .filter(|what| moved || what != "test")
            .collect();
        (!missing.is_empty()).then(|| format!("To save: {}.", missing.join(", ")))
    }

    /// The types of the container. Empty until it answered.
    pub fn types(&self) -> &[TypeInfo] {
        self.description
            .as_ref()
            .map_or(&[], |described| &described.types)
    }

    pub fn states(&self) -> &[StateInfo] {
        self.description
            .as_ref()
            .map_or(&[], |described| &described.states)
    }

    /// The type of a new item: the picked one, or the first task type.
    pub fn new_type(&self) -> Option<&TypeInfo> {
        let setup = &self.binding.setup;
        let picked = setup.new_type.as_deref();
        self.types()
            .iter()
            .find(|one| Some(one.name.as_str()) == picked)
            .or_else(|| {
                self.types()
                    .iter()
                    .find(|one| setup.role(&one.name, one.role) == Role::Task)
            })
    }

    /// Make one custom field fill a standard one, or none. A standard field has one source, so the
    /// custom field that filled it before stops.
    pub fn set_fills(&mut self, key: &str, standard: Option<StandardField>) {
        let fields = &mut self.binding.setup.fields;
        if standard.is_some() {
            for held in fields.values_mut() {
                if held.fills == standard {
                    held.fills = None;
                }
            }
        }
        fields.entry(key.to_string()).or_default().fills = standard;
        fields.retain(|_, held| *held != FieldSetup::default());
    }

    /// Change where one custom field shows.
    pub fn set_field(&mut self, key: &str, change: impl FnOnce(&mut FieldSetup)) {
        let fields = &mut self.binding.setup.fields;
        change(fields.entry(key.to_string()).or_default());
        fields.retain(|_, held| *held != FieldSetup::default());
    }

    /// Tick or untick one of the people the list starts on. *Everyone* stands alone.
    pub fn toggle_whose(&mut self, one: Whose) {
        let whose = &mut self.binding.setup.whose;
        if let Some(at) = whose.iter().position(|held| *held == one) {
            whose.remove(at);
        } else if one == Whose::Everyone {
            *whose = vec![one];
        } else {
            whose.retain(|held| *held != Whose::Everyone);
            whose.push(one);
        }
    }

    /// What a closed group says: its value, so that the page can be read without opening one.
    pub fn summary(&self, group: Group, traits: &Traits) -> String {
        let setup = &self.binding.setup;
        if !self.located() {
            return format!("After the {}", container_word(traits));
        }
        match group {
            Group::Scope => self.scope(traits),
            Group::Assignee => {
                let whose = if setup.whose.is_empty() {
                    "No one".to_string()
                } else {
                    list(setup.whose.iter().map(Whose::label))
                };
                if setup.view_only {
                    return whose;
                }
                let others = match setup.others {
                    Others::Ask => "Ask",
                    Others::Never => "Never",
                };
                format!("{whose} \u{b7} changing someone else's item: {others}")
            }
            Group::Types => self.types_line(),
            Group::States => self.states_line(traits),
            Group::Filters => {
                let mut parts = vec![match setup.cycle {
                    CycleFilter::Current => {
                        format!("Current {}", traits.words.cycle.to_lowercase())
                    }
                    CycleFilter::Any => format!("Any {}", traits.words.cycle.to_lowercase()),
                }];
                if !setup.areas.is_empty() {
                    parts.push(format!(
                        "area{} {}",
                        if setup.areas.len() == 1 { "" } else { "s" },
                        list(setup.areas.iter().map(String::as_str))
                    ));
                }
                if let Some(language) = &traits.words.query
                    && !setup.query.trim().is_empty()
                {
                    parts.push(format!("{language}: {}", setup.query.trim()));
                }
                parts.join(" \u{b7} ")
            }
            Group::Fields => {
                let Some(described) = &self.description else {
                    return "The provider's own".into();
                };
                if described.fields.is_empty() {
                    return "None: this provider has no custom fields here".into();
                }
                let held = |key: &str| setup.fields.get(key).copied().unwrap_or_default();
                let shown = described
                    .fields
                    .iter()
                    .filter(|field| {
                        let one = held(&field.key);
                        one.card || one.filter || one.detail
                    })
                    .count();
                let filling = described
                    .fields
                    .iter()
                    .filter(|field| held(&field.key).fills.is_some())
                    .count();
                let mut out = format!("{shown} of {} shown", described.fields.len());
                if filling > 0 {
                    out.push_str(&format!(
                        " \u{b7} {filling} fill{} a standard field",
                        if filling == 1 { "s" } else { "" }
                    ));
                }
                out
            }
            Group::NewItem => match self.new_type() {
                Some(one) => match one.required.len() {
                    0 => one.name.clone(),
                    n => format!("{} \u{b7} {}", one.name, counted(n, "required field")),
                },
                None => setup
                    .new_type
                    .clone()
                    .unwrap_or_else(|| "The first task type".into()),
            },
            Group::Work => {
                if setup.view_only {
                    return format!("view only \u{b7} {}", setup.branch_pattern);
                }
                let mut writes = Vec::new();
                if setup.tracker && setup.work_assign {
                    writes.push("assign");
                }
                if setup.tracker && setup.work_state {
                    writes.push("change state");
                }
                let writes = if writes.is_empty() {
                    "no writes ticked".to_string()
                } else {
                    writes.join(", ")
                };
                format!("{writes} \u{b7} {}", setup.branch_pattern)
            }
            Group::Agents => {
                let agents = &setup.agents;
                let read = if agents.read == AgentRight::Never {
                    "No read"
                } else {
                    "Read"
                };
                // No agent writes to an item of a provider that is only looked at.
                let item = |right| match setup.view_only {
                    true => AgentRight::Never,
                    false => right,
                };
                let writes = [
                    (item(agents.comment), "comment"),
                    (item(agents.state), "change state"),
                    (agents.pull, "open pull requests"),
                ];
                let asks = writes
                    .iter()
                    .filter(|(right, _)| *right == AgentRight::Ask)
                    .count();
                let mut parts = vec![read.to_string()];
                if asks > 0 {
                    parts.push(counted(asks, "ask"));
                }
                parts.extend(
                    writes
                        .iter()
                        .filter(|(right, _)| *right == AgentRight::Allowed)
                        .map(|(_, what)| format!("{what} freely")),
                );
                parts.join(" \u{b7} ")
            }
        }
    }

    fn scope(&self, traits: &Traits) -> String {
        let setup = &self.binding.setup;
        let mut parts = vec![container_name(&self.binding).to_string()];
        if traits.teams && setup.tracker {
            parts.push(if setup.teams.is_empty() {
                "every team".into()
            } else {
                format!(
                    "team{} {}",
                    if setup.teams.len() == 1 { "" } else { "s" },
                    list(setup.teams.iter().map(|team| team.label.as_str()))
                )
            });
        }
        if setup.forge && traits.repos {
            parts.push(match setup.repos.len() {
                0 => "every repository for pull requests".into(),
                1 => "1 repository for pull requests".into(),
                n => format!("{n} repositories for pull requests"),
            });
        }
        parts.join(" \u{b7} ")
    }

    fn types_line(&self) -> String {
        let setup = &self.binding.setup;
        if self.types().is_empty() {
            return "The provider's own".into();
        }
        let named = |role: Role| -> Vec<String> {
            self.types()
                .iter()
                .filter(|one| setup.role(&one.name, one.role) == role)
                .map(|one| one.name.to_lowercase())
                .collect()
        };
        let say = |names: Vec<String>, one: &str, many: &str| {
            (!names.is_empty()).then(|| {
                let is = if names.len() == 1 { one } else { many };
                format!("{} {is}", names.join(", "))
            })
        };
        let parts: Vec<String> = [
            say(named(Role::Task), "is a task", "are tasks"),
            say(named(Role::Step), "is a step", "are steps"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            "No type is a task".into()
        } else {
            parts.join(" \u{b7} ")
        }
    }

    fn states_line(&self, traits: &Traits) -> String {
        let setup = &self.binding.setup;
        let hidden = setup.states.values().filter(|state| state.hidden).count();
        let mapped = self.states().len();
        let mut out = if mapped == 0 {
            "The provider's own".to_string()
        } else {
            format!("{} mapped", counted(mapped, "state"))
        };
        if hidden > 0 {
            out.push_str(&format!(" \u{b7} {hidden} hidden"));
        }
        if traits.states == States::OpenClosed && !setup.state_labels.is_empty() {
            out.push_str(&format!(
                " \u{b7} {}",
                counted(setup.state_labels.len(), "label")
            ));
        }
        let start = self
            .state_name(setup.start_state.as_deref(), Category::Active)
            .filter(|_| setup.work_state && !setup.view_only);
        let end = self
            .state_name(setup.end_state.as_deref(), Category::Done)
            .filter(|_| setup.finish_state && !setup.view_only);
        let ends: Vec<String> = [("start", start), ("end", end)]
            .into_iter()
            .filter_map(|(word, name)| name.map(|name| format!("{word} {name}")))
            .collect();
        if !ends.is_empty() {
            out.push_str(&format!(" \u{b7} {}", ends.join(", ")));
        }
        out
    }

    /// The name of a chosen state, or of the first state of the category that stands for *not
    /// chosen*.
    pub fn state_name(&self, id: Option<&str>, category: Category) -> Option<String> {
        let setup = &self.binding.setup;
        self.states()
            .iter()
            .find(|state| match id {
                Some(id) => state.id == id,
                None => {
                    setup.category(&state.id, state.category) == category
                        && !setup.states.get(&state.id).is_some_and(|held| held.hidden)
                }
            })
            .map(|state| state.name.clone())
    }
}

/// What a container is called in a sentence: `project`, `repository`, `board`.
pub fn container_word(traits: &Traits) -> String {
    traits.words.container.to_lowercase()
}

/// What a draft in the list still needs. A test is not kept, so a draft always needs one.
pub fn to_do(binding: &Binding, traits: &Traits) -> String {
    if binding.container.as_str().is_empty() {
        format!("To do: choose the {}, test", container_word(traits))
    } else {
        "To do: test, activate".to_string()
    }
}

/// "42 match · 6 yours", for a row of the list.
pub fn totals_line(matches: u32, mine: u32) -> String {
    format!("{matches} match \u{b7} {mine} yours")
}

/// "42 items match · 6 are yours", for the page. `None` while nothing was counted.
pub fn count_line(count: Option<(Option<u32>, Option<u32>)>) -> Option<String> {
    let (matches, mine) = count?;
    let matches = matches?;
    let mut out = format!(
        "{} match{}",
        counted(matches as usize, "item"),
        if matches == 1 { "es" } else { "" }
    );
    if let Some(mine) = mine {
        out.push_str(&format!(
            " \u{b7} {mine} {} yours",
            if mine == 1 { "is" } else { "are" }
        ));
    }
    Some(out)
}

/// `1 state`, `6 states`.
pub fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

/// Whether a value of this kind is typed. The others are picked from a list.
pub fn typed(kind: FieldKind, values: &[String]) -> bool {
    values.is_empty() && !matches!(kind, FieldKind::Bool)
}

/// The Explore dialog: what a provider's settings give, to look at.
pub struct Explore {
    pub ask: TaskSrcQueryId,
    /// The provider that is explored, as it was sent.
    pub binding: Binding,
    pub tab: ExploreTab,
    pub found: Option<Found>,
    pub refused: Option<Refusal>,
    pub filter: Option<Entity<InputState>>,
}

/// What Explore answered with.
pub struct Found {
    pub items: Vec<ItemView>,
    pub pulls: Vec<PullRow>,
    pub description: Description,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExploreTab {
    #[default]
    Items,
    Pulls,
    Types,
    States,
    Fields,
    People,
}

impl Explore {
    /// The tabs of this provider, each with its label. A tab for a thing the provider does not have
    /// is not drawn.
    pub fn tabs(&self, traits: &Traits) -> Vec<(ExploreTab, String)> {
        let count = |n: Option<usize>| n.map_or(String::new(), |n| format!(" \u{b7} {n}"));
        let setup = &self.binding.setup;
        let mut out = Vec::new();
        if setup.tracker {
            let n = count(self.found.as_ref().map(|found| found.items.len()));
            out.push((ExploreTab::Items, format!("{}{n}", traits.words.items)));
        }
        if setup.forge {
            let n = count(self.found.as_ref().map(|found| found.pulls.len()));
            out.push((ExploreTab::Pulls, format!("Pull requests{n}")));
        }
        if setup.tracker {
            out.push((ExploreTab::Types, "Types".into()));
            out.push((ExploreTab::States, "States".into()));
            out.push((ExploreTab::Fields, "Fields".into()));
        }
        out.push((ExploreTab::People, "People".into()));
        out
    }

    /// The rows of the tab on screen that contain `filter`: a leading short text, a title, and a
    /// trailing detail.
    pub fn rows(&self, filter: &str) -> Vec<[String; 3]> {
        let Some(found) = &self.found else {
            return Vec::new();
        };
        let setup = &self.binding.setup;
        let described = &found.description;
        let names = |people: &[kubiq_proto::providers::Person]| {
            list(people.iter().map(|person| person.name.as_str()))
        };
        let rows: Vec<[String; 3]> = match self.tab {
            ExploreTab::Items => found
                .items
                .iter()
                .map(|view| {
                    [
                        view.item.key.clone().unwrap_or_default(),
                        view.item.title.clone(),
                        details([
                            view.item.kind_hint.clone().unwrap_or_default(),
                            view.state.name.clone(),
                            names(&view.item.facts.people),
                        ]),
                    ]
                })
                .collect(),
            ExploreTab::Pulls => found
                .pulls
                .iter()
                .map(|pull| {
                    [
                        pull.key.clone(),
                        pull.title.clone(),
                        details([
                            pull.repo_name.clone(),
                            format!("{} \u{2192} {}", pull.source, pull.target),
                            pull.author.name.clone(),
                        ]),
                    ]
                })
                .collect(),
            ExploreTab::Types => described
                .types
                .iter()
                .map(|one| {
                    [
                        String::new(),
                        one.name.clone(),
                        details([
                            setup.role(&one.name, one.role).label().to_string(),
                            if one.custom { "custom" } else { "" }.to_string(),
                            String::new(),
                        ]),
                    ]
                })
                .collect(),
            ExploreTab::States => described
                .states
                .iter()
                .map(|state| {
                    [
                        String::new(),
                        state.name.clone(),
                        setup
                            .category(&state.id, state.category)
                            .label()
                            .to_string(),
                    ]
                })
                .collect(),
            ExploreTab::Fields => described
                .fields
                .iter()
                .map(|field| {
                    [
                        String::new(),
                        field.label.clone(),
                        details([
                            field.kind.label().to_string(),
                            field.values.join(", "),
                            String::new(),
                        ]),
                    ]
                })
                .collect(),
            ExploreTab::People => described
                .people
                .iter()
                .map(|person| {
                    [
                        String::new(),
                        person.name.clone(),
                        if person.me { "you" } else { "" }.to_string(),
                    ]
                })
                .collect(),
        };
        let needle = filter.trim().to_lowercase();
        rows.into_iter()
            .filter(|row| {
                needle.is_empty() || row.iter().any(|part| part.to_lowercase().contains(&needle))
            })
            .collect()
    }
}

fn details(parts: [String; 3]) -> String {
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// The container's name, or its id before a list gave one.
pub fn container_name(binding: &Binding) -> &str {
    let name = binding.setup.container_name.trim();
    if name.is_empty() {
        binding.container.as_str()
    } else {
        name
    }
}
