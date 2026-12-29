//! Project providers: the remote projects a Kubiq project works with.
//!
//! A **project provider** is one connected remote project, repository or board. It has a tracker
//! half, which gives work items, a forge half, which gives pull requests, or both. One Kubiq
//! project has a list of them. Each one is a [`Binding`](crate::tasksrc::Binding), and what the
//! user configured on it is a [`Setup`].
//!
//! This module holds four things: the settings, the neutral vocabulary that a
//! [`RemoteItem`] and a pull request are described in, the rights, and the message family.
//!
//! Three rules hold it together:
//!
//! - **No code in the interface asks which provider it shows.** A difference between two providers
//!   is a word ([`Words`]), a member of a small closed set ([`Category`], [`Steps`], [`States`]),
//!   an absent [`Right`], or a custom field ([`FieldInfo`]).
//! - **A write goes to the provider first.** Kubiq keeps no copy of a live item, so there is
//!   nothing to merge.
//! - **Nothing here holds credential material.** A provider names a
//!   [`ConnectionId`](crate::ids::ConnectionId).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{BindingId, ConnectionId, DraftEntryId, ProjectId, TaskId, TaskSrcQueryId};
use crate::tasksrc::{
    Binding, FacetValue, ProviderInfo, RemoteCheckId, RemoteContainer, RemoteItem, RemoteItemId,
    Revision,
};

fn yes() -> bool {
    true
}

/// A list, or the one value that an earlier version wrote.
fn one_or_many<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Held {
        One(String),
        Many(Vec<String>),
    }
    Ok(match Held::deserialize(from)? {
        Held::One(one) => vec![one],
        Held::Many(many) => many,
    })
}

// ── closed sets ──────────────────────────────────────────────────────

/// Where a work item has got to. Only a category drives behaviour. A person reads the provider's
/// own word.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    #[default]
    Proposed,
    Active,
    Review,
    Done,
    Dropped,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::Proposed,
        Category::Active,
        Category::Review,
        Category::Done,
        Category::Dropped,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Proposed => "Proposed",
            Category::Active => "Active",
            Category::Review => "Review",
            Category::Done => "Done",
            Category::Dropped => "Dropped",
        }
    }

    /// Whether the work on the item is over.
    pub fn closed(self) -> bool {
        matches!(self, Category::Done | Category::Dropped)
    }
}

/// What one type of item means in Kubiq.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// An item that a person picks and works on.
    #[default]
    Task,
    /// A part of a task, drawn inside it.
    Step,
    /// Context: a breadcrumb and a filter.
    Group,
    /// Never fetched.
    Hidden,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Task, Role::Step, Role::Group, Role::Hidden];

    pub fn label(self) -> &'static str {
        match self {
            Role::Task => "Task",
            Role::Step => "Step",
            Role::Group => "Group",
            Role::Hidden => "Hidden",
        }
    }
}

/// What a step of an item is at this provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Steps {
    /// A step is an item: it has a key, a state and an assignee.
    Items,
    /// A step is a text and a tick.
    Checks,
    /// Nothing at the provider. Local steps still work.
    #[default]
    None,
}

/// How a state changes at this provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum States {
    /// To one of the states that this item can reach now.
    Workflow,
    /// To any column.
    Columns,
    /// Open or closed. Labels can stand for more states ([`Setup::state_labels`]).
    #[default]
    OpenClosed,
}

/// Where the item lives and where its steps live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// The item and its steps are at the provider. Kubiq has no task for it.
    Live,
    /// The item is at the provider and its steps are in Kubiq. A mission stands for the item.
    #[default]
    LocalSteps,
    /// Kubiq has its own task, with a link to the original.
    Copy,
}

impl Way {
    pub const ALL: [Way; 3] = [Way::LocalSteps, Way::Live, Way::Copy];

    pub fn label(self) -> &'static str {
        match self {
            Way::Live => "Live",
            Way::LocalSteps => "Live with local steps",
            Way::Copy => "Copy",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Way::Live => {
                "The work item and its steps stay in the project provider. Kubiq makes a branch \
                 and a workspace, and no task."
            }
            Way::LocalSteps => {
                "The work item stays in the project provider. A Kubiq mission holds the plan and \
                 the steps."
            }
            Way::Copy => {
                "Kubiq makes a task of your own, with a link to the original. It moves only when \
                 you push or pull."
            }
        }
    }
}

/// Where the new steps of a mission live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepsPolicy {
    #[default]
    Disposable,
    /// Each step becomes a child item. Needs [`Steps::Items`].
    Upstream,
}

/// A standard field of an item. A custom field can fill three of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandardField {
    Area,
    Estimate,
    Priority,
}

impl StandardField {
    pub const ALL: [StandardField; 3] = [
        StandardField::Area,
        StandardField::Estimate,
        StandardField::Priority,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StandardField::Area => "Area",
            StandardField::Estimate => "Estimate",
            StandardField::Priority => "Priority",
        }
    }
}

// ── the neutral item ─────────────────────────────────────────────────

/// One person at a provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// What a write names the person by. The provider's own, and opaque here.
    pub id: String,
    pub name: String,
    /// Whether this is the account that the connection signs in as. The host sets it.
    #[serde(default)]
    pub me: bool,
}

/// Who has an item: the ids of everybody it is assigned to. A request carries the owners that the
/// user saw, so the host can tell whether the answer of the user is about the item as it is now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owners {
    /// In lower case and in order, so two of them compare.
    pub ids: Vec<String>,
    /// Whether anybody read who has it. With no ids it is then nobody's.
    #[serde(default)]
    pub read: bool,
}

impl Owners {
    pub fn of(item: &RemoteItem) -> Self {
        let people = &item.facts.people;
        let mut ids: Vec<String> = people.iter().map(|one| one.id.to_lowercase()).collect();
        ids.sort();
        ids.dedup();
        Self {
            read: item.facts.people_read || !people.is_empty(),
            ids,
        }
    }
}

/// A priority: the provider's word, and a rank that every provider shares. 1 is the highest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriorityFact {
    pub name: String,
    pub rank: u8,
}

/// When an item is planned: an iteration, a sprint, a milestone or a due date.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cycle {
    pub id: String,
    pub name: String,
    /// Whether today is inside it. The provider sets it.
    #[serde(default)]
    pub current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<NaiveDate>,
}

/// A short form of another item: a parent, a step or a link.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemShort {
    pub id: RemoteItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub title: String,
    #[serde(default)]
    pub url: String,
    /// The provider's word for the type. Empty when the provider has none.
    #[serde(default)]
    pub kind: String,
    /// The provider's word for the state.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub category: Category,
    /// Set for a step that is a checklist entry and not an item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<RemoteCheckId>,
}

/// What an item is linked to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemLink {
    Branch { repo: String, name: String },
    Commit { repo: String, sha: String },
    Pull { repo: String, number: u64 },
    Item(ItemShort),
}

/// How the text of a body is written. A write goes back in the format it came in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyFormat {
    #[default]
    Markdown,
    Html,
}

/// How much of an item was read. A field that was not read must not look like an empty one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    /// What a list answers: no comments, no links, and steps only when they came for free.
    #[default]
    Short,
    Full,
}

/// The standard fields of a [`RemoteItem`] beyond the ones a sync compares.
///
/// `None` and an empty list mean *the provider said nothing*. [`Self::depth`] says whether it was
/// asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    #[serde(default)]
    pub depth: Depth,
    #[serde(default)]
    pub format: BodyFormat,
    /// The provider's word for the state. [`RemoteItem::lane`] is its id.
    #[serde(default)]
    pub state: String,
    /// The provider's own category for the state. [`Setup::category`] wins over it.
    #[serde(default)]
    pub category: Category,
    /// Everybody the item is assigned to, with the ids a write needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
    /// The provider read who the item is assigned to. Without it an empty [`Self::people`] does
    /// not mean that the item is nobody's.
    #[serde(default)]
    pub people_read: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Person>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<PriorityFact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<Cycle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ItemShort>,
    /// The steps. `steps_total` can be larger when a list answered only the counts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<ItemShort>,
    #[serde(default)]
    pub steps_done: u32,
    #[serde(default)]
    pub steps_total: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ItemLink>,
    /// The custom fields, by [`FieldInfo::key`], as text for reading.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
    /// The conversation is closed to new comments.
    #[serde(default)]
    pub locked: bool,
}

// ── what a provider declares about itself and about one container ───

/// The provider's own words, for the labels of the interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Words {
    /// `Project`, `Repository`, `Board`.
    pub container: String,
    /// `Work items`, `Issues`, `Cards`.
    pub items: String,
    /// `Sprint`, `Milestone`, `Due date`.
    pub cycle: String,
    /// The language of the free query, such as `WIQL`. `None` is a provider with none.
    pub query: Option<String>,
}

impl Default for Words {
    fn default() -> Self {
        Self {
            container: "Project".into(),
            items: "Work items".into(),
            cycle: "Cycle".into(),
            query: None,
        }
    }
}

/// What a provider is, whatever container it is connected to. A static fact of its code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Traits {
    pub words: Words,
    pub steps: Steps,
    pub states: States,
    /// Whether the provider has teams.
    pub teams: bool,
    /// Whether this provider can give work items.
    pub tracker: bool,
    /// Whether this provider can give pull requests.
    pub forge: bool,
    /// Whether the repositories of the pull requests are chosen apart from the container.
    pub repos: bool,
    /// Everything this provider can do. An action that is not here is [`Right::Absent`].
    pub actions: BTreeSet<Action>,
    /// The verdicts a review can publish, in drawn order.
    pub verdicts: Vec<Verdict>,
    /// Whether a review is published as one. When not, the entries go one by one.
    pub review_whole: bool,
}

/// One type of item that a container has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeInfo {
    pub name: String,
    /// What the provider suggests. [`Setup::types`] wins over it.
    pub role: Role,
    /// Whether the team added it to the provider's own set.
    #[serde(default)]
    pub custom: bool,
    /// The fields that a new item of this type must have, by [`FieldInfo::key`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
}

/// One state that a container has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateInfo {
    /// The id of the lane. Often the same text as the name.
    pub id: String,
    pub name: String,
    pub category: Category,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    Text,
    Number,
    Date,
    Bool,
    Choice,
    MultiChoice,
    Person,
    RichText,
    /// A kind this build does not know. It is shown as text and cannot be edited.
    Unknown,
}

impl FieldKind {
    pub fn label(self) -> &'static str {
        match self {
            FieldKind::Text => "Text",
            FieldKind::Number => "Number",
            FieldKind::Date => "Date",
            FieldKind::Bool => "Yes or no",
            FieldKind::Choice => "Choice",
            FieldKind::MultiChoice => "Several choices",
            FieldKind::Person => "Person",
            FieldKind::RichText => "Rich text",
            FieldKind::Unknown => "Text (read only)",
        }
    }
}

/// One custom field that a container has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldInfo {
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default)]
    pub writable: bool,
}

/// What one container is made of. The settings page is drawn from it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub teams: Vec<FacetValue>,
    pub repos: Vec<FacetValue>,
    pub types: Vec<TypeInfo>,
    pub states: Vec<StateInfo>,
    pub fields: Vec<FieldInfo>,
    pub people: Vec<Person>,
    pub cycles: Vec<Cycle>,
    pub areas: Vec<String>,
    pub labels: Vec<String>,
}

// ── rights ───────────────────────────────────────────────────────────

/// Everything that a person or an agent can ask a provider to change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    State,
    Assign,
    Title,
    Body,
    Labels,
    Priority,
    Cycle,
    Area,
    Estimate,
    Field,
    Comment,
    Create,
    /// Tick a step.
    Step,
    CreateStep,
    Link,
    OpenPull,
    /// Reply to a thread or open one.
    Thread,
    Resolve,
    Vote,
    Merge,
    AutoMerge,
    Rerun,
}

/// Whether one action can be done on one thing, now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    /// The control is not drawn.
    #[default]
    Absent,
    /// The control is drawn and disabled, with the reason.
    Denied(String),
    /// The control asks before it writes. The text says why, such as `Chen's item`.
    Ask(String),
    Allowed,
}

impl Right {
    pub fn drawn(&self) -> bool {
        *self != Right::Absent
    }

    pub fn usable(&self) -> bool {
        matches!(self, Right::Ask(_) | Right::Allowed)
    }
}

/// The rights of this user on one thing. An action that is not here is [`Right::Absent`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Rights(pub BTreeMap<Action, Right>);

impl Rights {
    pub fn of(&self, action: Action) -> &Right {
        self.0.get(&action).unwrap_or(&Right::Absent)
    }

    pub fn set(&mut self, action: Action, right: Right) {
        self.0.insert(action, right);
    }
}

// ── settings ─────────────────────────────────────────────────────────

/// Whose items a list shows at first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Whose {
    Me,
    Unassigned,
    /// Everybody of the teams in the scope.
    Team,
    Everyone,
    /// One person, by [`Person::id`]. `name` is for reading, and matches the person at another
    /// provider.
    Person {
        id: String,
        name: String,
    },
}

impl Whose {
    /// What every assignee filter starts on.
    pub fn start() -> Vec<Whose> {
        vec![Whose::Me, Whose::Unassigned]
    }

    pub fn label(&self) -> &str {
        match self {
            Whose::Me => "Me",
            Whose::Unassigned => "Unassigned",
            Whose::Team => "The team",
            Whose::Everyone => "Everyone",
            Whose::Person { name, .. } => name,
        }
    }
}

/// What happens before a change to an item of another person.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Others {
    #[default]
    Ask,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CycleFilter {
    /// The current one, when the provider has one. Otherwise everything.
    #[default]
    Current,
    Any,
}

/// What an agent can do without a person.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRight {
    Allowed,
    #[default]
    Ask,
    Never,
}

impl AgentRight {
    pub const ALL: [AgentRight; 3] = [AgentRight::Allowed, AgentRight::Ask, AgentRight::Never];

    pub fn label(self) -> &'static str {
        match self {
            AgentRight::Allowed => "Allowed",
            AgentRight::Ask => "Ask",
            AgentRight::Never => "Never",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRights {
    pub read: AgentRight,
    pub comment: AgentRight,
    pub state: AgentRight,
    pub pull: AgentRight,
}

impl Default for AgentRights {
    fn default() -> Self {
        Self {
            read: AgentRight::Allowed,
            comment: AgentRight::Ask,
            state: AgentRight::Ask,
            pull: AgentRight::Ask,
        }
    }
}

/// What the user said about one state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSetup {
    pub category: Category,
    #[serde(default)]
    pub hidden: bool,
}

/// Where one custom field shows, and which standard field it fills.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSetup {
    #[serde(default)]
    pub card: bool,
    #[serde(default)]
    pub filter: bool,
    #[serde(default)]
    pub detail: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fills: Option<StandardField>,
}

/// A label that stands for a state, at an open-or-closed tracker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateLabel {
    pub label: String,
    pub category: Category,
}

/// What the user configured on one project provider.
///
/// A binding from before this type has none, and reads as [`Setup::default`]: a tracker that
/// keeps its copies in step, which is what such a binding did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    /// The short name. Empty reads as the container's name.
    #[serde(default)]
    pub name: String,
    /// An index into the interface's project swatches. No colour crosses the bus.
    #[serde(default)]
    pub colour: usize,
    /// Not in use yet: it shows in the settings only.
    #[serde(default)]
    pub draft: bool,
    #[serde(default = "yes")]
    pub tracker: bool,
    #[serde(default)]
    pub forge: bool,
    /// What the container is called, for a page that has not asked the provider.
    #[serde(default)]
    pub container_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<FacetValue>,
    /// The repositories of the pull requests. Empty is every repository of the container.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<FacetValue>,
    #[serde(default = "Whose::start")]
    pub whose: Vec<Whose>,
    #[serde(default)]
    pub others: Others,
    /// Kubiq shows the items and writes nothing to them. The host refuses every write.
    #[serde(default)]
    pub view_only: bool,
    /// By [`TypeInfo::name`]. A type that is not here has the role the provider suggests.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub types: BTreeMap<String, Role>,
    /// By [`StateInfo::id`]. A state that is not here has the provider's category.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub states: BTreeMap<String, StateSetup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_labels: Vec<StateLabel>,
    /// The state that **Work on this** sets. `None` is the first active one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_state: Option<String>,
    /// The state that **Open pull request** offers. `None` offers nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_state: Option<String>,
    /// The state that **Finish** sets. `None` is the first done one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_state: Option<String>,
    #[serde(default)]
    pub cycle: CycleFilter,
    /// The areas whose items show, each with what is below it. Empty is every area. An earlier
    /// record holds one, under `area`.
    #[serde(
        default,
        alias = "area",
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub areas: Vec<String>,
    /// In the provider's own language ([`Words::query`]). Never parsed here.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// By [`FieldInfo::key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, FieldSetup>,
    /// The type of a new item. `None` is the first task type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_type: Option<String>,
    /// The values of a new item, by [`FieldInfo::key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub new_values: BTreeMap<String, String>,
    /// Which writes start ticked in the dialog of **Work on this**.
    #[serde(default = "yes")]
    pub work_assign: bool,
    #[serde(default = "yes")]
    pub work_state: bool,
    /// Whether the state starts ticked in the dialog of **Finish**.
    #[serde(default = "yes")]
    pub finish_state: bool,
    #[serde(default = "Setup::pattern")]
    pub branch_pattern: String,
    #[serde(default)]
    pub agents: AgentRights,
    /// Whether copies are synchronised on a timer. Off for a new provider.
    #[serde(default = "yes")]
    pub keep_in_step: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            name: String::new(),
            colour: 0,
            draft: false,
            tracker: true,
            forge: false,
            container_name: String::new(),
            teams: Vec::new(),
            repos: Vec::new(),
            whose: Whose::start(),
            others: Others::Ask,
            view_only: false,
            types: BTreeMap::new(),
            states: BTreeMap::new(),
            state_labels: Vec::new(),
            start_state: None,
            pull_state: None,
            end_state: None,
            cycle: CycleFilter::Current,
            areas: Vec::new(),
            query: String::new(),
            fields: BTreeMap::new(),
            new_type: None,
            new_values: BTreeMap::new(),
            work_assign: true,
            work_state: true,
            finish_state: true,
            branch_pattern: Setup::pattern(),
            agents: AgentRights::default(),
            keep_in_step: true,
        }
    }
}

impl Setup {
    /// The branch pattern of a new provider.
    pub fn pattern() -> String {
        "feature/{key}-{slug}".into()
    }

    /// What a new provider starts from: a draft that keeps nothing in step.
    pub fn draft(traits: &Traits) -> Self {
        Self {
            draft: true,
            tracker: traits.tracker,
            forge: traits.forge,
            keep_in_step: false,
            ..Self::default()
        }
    }

    /// The role of a type: the user's answer, then the provider's.
    pub fn role(&self, name: &str, suggested: Role) -> Role {
        self.types.get(name).copied().unwrap_or(suggested)
    }

    /// The category of a state: the user's answer, then the provider's.
    pub fn category(&self, state: &str, suggested: Category) -> Category {
        self.states
            .get(state)
            .map_or(suggested, |held| held.category)
    }

    /// The branch of an item, from the pattern. `{key}` loses its `#`.
    pub fn branch(&self, key: &str, title: &str) -> String {
        let key = crate::workspace::slug(key.trim_start_matches('#'));
        let slug = branch_words(title);
        let name = self
            .branch_pattern
            .replace("{key}", &key)
            .replace("{slug}", &slug);
        name.trim_end_matches(['-', '/', '.']).to_string()
    }

    /// The key that a branch name carries, when it has the shape of the pattern. A guess.
    pub fn key_in<'a>(&self, branch: &'a str) -> Option<&'a str> {
        let (before, after) = self.branch_pattern.split_once("{key}")?;
        let rest = branch.strip_prefix(before)?;
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let (key, tail) = rest.split_at(end);
        // `feature/{key}-{slug}` must not read `feature/47` out of `feature/47x`.
        let separator = after.chars().next();
        let fits = tail.is_empty() || separator.is_none_or(|c| tail.starts_with(c));
        (!key.is_empty() && fits).then_some(key)
    }

    /// Why a branch pattern cannot be used, or `None`.
    pub fn pattern_error(pattern: &str) -> Option<&'static str> {
        if !pattern.contains("{key}") {
            Some("The pattern needs {key}. Without it, Kubiq cannot find the item of a branch.")
        } else if pattern.contains(char::is_whitespace)
            || pattern.contains("..")
            || pattern.starts_with(['/', '-'])
        {
            Some("Git does not accept this branch name.")
        } else {
            None
        }
    }
}

/// The title part of a branch: lowercase words joined by a dash, 40 characters at most.
fn branch_words(title: &str) -> String {
    let mut out = String::new();
    for word in title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        if !out.is_empty() && out.len() + 1 + word.len() > 40 {
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&word.to_ascii_lowercase());
    }
    out.truncate(40);
    out
}

impl Binding {
    /// A project provider that is still to be configured.
    pub fn draft(info: &ProviderInfo, connection: ConnectionId) -> Self {
        let mut held = Self::new(
            info.id,
            connection,
            crate::tasksrc::RemoteContainerId::new(""),
        );
        held.setup = Setup::draft(&info.traits);
        held.setup.name = format!("New {} project provider", info.label);
        held
    }

    /// What the interface calls it.
    pub fn title(&self) -> &str {
        [&self.setup.name, &self.setup.container_name]
            .into_iter()
            .map(|name| name.trim())
            .find(|name| !name.is_empty())
            .unwrap_or(self.container.as_str())
    }

    /// Whether it gives work items now.
    pub fn tracks(&self) -> bool {
        !self.setup.draft && self.setup.tracker && !self.container.as_str().is_empty()
    }

    /// Whether it gives pull requests now.
    pub fn forges(&self) -> bool {
        !self.setup.draft && self.setup.forge && !self.container.as_str().is_empty()
    }
}

/// How a project works with the items of all its providers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    #[serde(default)]
    pub way: Way,
    #[serde(default)]
    pub steps: StepsPolicy,
}

// ── errors ───────────────────────────────────────────────────────────

/// Why a provider did not do what it was asked. The text is the provider's own words where it had
/// any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The connection is refused or has no token. The interface offers **Reconnect**.
    Auth(String),
    /// The provider does not let this account do it.
    Denied(String),
    /// The item changed since it was read.
    Conflict(String),
    Missing(String),
    /// The provider asks to wait, for this many seconds when it says so.
    Slow {
        note: String,
        after: Option<u64>,
    },
    /// This provider has no such thing.
    Absent,
    /// Kubiq did not get an answer.
    Unreachable(String),
    Other(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Auth(note)
            | Refusal::Denied(note)
            | Refusal::Conflict(note)
            | Refusal::Missing(note)
            | Refusal::Slow { note, .. }
            | Refusal::Unreachable(note)
            | Refusal::Other(note) => f.write_str(note),
            Refusal::Absent => f.write_str("This project provider cannot do that."),
        }
    }
}

impl std::error::Error for Refusal {}

// ── work items on the wire ───────────────────────────────────────────

/// One work item, named across every provider of the project.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ItemRef {
    pub provider: BindingId,
    pub item: RemoteItemId,
}

/// What a list of items is asked for. Each provider answers for itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemQuery {
    /// Words of the title.
    #[serde(default)]
    pub text: String,
    /// Empty is everyone.
    #[serde(default)]
    pub whose: Vec<Whose>,
    /// Empty is every category.
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub cycle: CycleFilter,
    /// Custom fields, by key. Only sent when one provider is selected.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

/// The state of an item, as it is drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateView {
    pub id: String,
    pub name: String,
    pub category: Category,
    /// Why the category is not the one the provider says. `None` is the provider's own answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived: Option<String>,
}

/// One state an item can be moved to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateOption {
    pub id: String,
    pub name: String,
    pub category: Category,
    /// Whether the item can go there now.
    pub reachable: bool,
}

/// How the host knows that two parts belong to one activity. In the order the host asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// Kubiq wrote the binding on the workspace.
    Bound,
    /// The provider links the item and the branch or the pull request.
    Linked,
    /// The source branch of an open pull request.
    Source,
    /// The branch name has the shape of the pattern. Drawn as a guess.
    Guess,
    /// The user made the link.
    Manual,
}

/// The work on one item: a branch, a workspace, a pull request and the agents.
///
/// The host derives it. Every part is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// How the branch is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<PullRow>,
    /// The mission or the copy that stands for the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    /// How the item is worked on. `None` when nobody works on it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<Way>,
    /// A text that **Finish** can offer as its comment: the steps of the mission that are done.
    /// Only on an item that was opened, and only when a step is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl Activity {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A work item as the interface draws it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemView {
    pub provider: BindingId,
    pub item: RemoteItem,
    pub role: Role,
    pub state: StateView,
    /// Where the item can go. Only with [`Depth::Full`] at a [`States::Workflow`] provider: a list
    /// answers every state of the type as reachable.
    pub states: Vec<StateOption>,
    pub rights: Rights,
    #[serde(default)]
    pub activity: Activity,
}

impl ItemView {
    pub fn re(&self) -> ItemRef {
        ItemRef {
            provider: self.provider,
            item: self.item.id.clone(),
        }
    }

    /// Whether the item is assigned to the account of the connection.
    pub fn mine(&self) -> bool {
        self.item.facts.people.iter().any(|person| person.me)
    }
}

/// One change to a work item. A write names one thing, so a refusal names it too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemWrite {
    /// By [`StateOption::id`].
    State(String),
    /// The whole set, by [`Person::id`]. Empty takes everybody off.
    Assign(Vec<String>),
    AssignMe,
    Title(String),
    /// In the format of [`Facts::format`].
    Body(String),
    Labels(Vec<String>),
    /// By [`FieldInfo::key`]. An empty text clears it.
    Field {
        key: String,
        value: String,
    },
    Comment(String),
    /// Tick or untick one step.
    Step {
        step: ItemShort,
        done: bool,
    },
    CreateStep {
        title: String,
    },
    /// Link a pull request that exists.
    LinkPull {
        repo: String,
        number: u64,
    },
}

impl ItemWrite {
    pub fn action(&self) -> Action {
        match self {
            ItemWrite::State(_) => Action::State,
            ItemWrite::Assign(_) | ItemWrite::AssignMe => Action::Assign,
            ItemWrite::Title(_) => Action::Title,
            ItemWrite::Body(_) => Action::Body,
            ItemWrite::Labels(_) => Action::Labels,
            ItemWrite::Field { .. } => Action::Field,
            ItemWrite::Comment(_) => Action::Comment,
            ItemWrite::Step { .. } => Action::Step,
            ItemWrite::CreateStep { .. } => Action::CreateStep,
            ItemWrite::LinkPull { .. } => Action::Link,
        }
    }
}

/// A new item, on its way to a provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewItem {
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// `None` is [`Setup::new_type`].
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub assign_me: bool,
    /// The parent, for a step that is an item.
    #[serde(default)]
    pub parent: Option<RemoteItemId>,
}

/// What **Work on this** does. The writes are the ticks of its dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkPlan {
    pub way: Way,
    pub assign: bool,
    /// The state to set, by id. `None` changes nothing.
    pub state: Option<String>,
    /// The agent works on the mission itself, with no plan.
    #[serde(default)]
    pub skip_plan: bool,
    /// The owners that the dialog showed. `None` showed nobody, and answers no question.
    #[serde(default)]
    pub owners: Option<Owners>,
    /// The item that the dialog showed. A write that would replace another value is refused.
    /// `None` showed no value, so a write that replaces one is refused.
    #[serde(default)]
    pub revision: Option<Revision>,
}

/// What **Finish** does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishPlan {
    pub state: Option<String>,
    pub comment: Option<String>,
    pub remove_workspace: bool,
    pub delete_branch: bool,
    pub archive: bool,
    /// As in [`WorkPlan::owners`].
    #[serde(default)]
    pub owners: Option<Owners>,
    /// As in [`WorkPlan::revision`].
    #[serde(default)]
    pub revision: Option<Revision>,
}

/// One field of a copy that is not the same on the two sides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyField {
    /// `title`, `body`, `state`, `labels`.
    pub field: String,
    pub local: String,
    pub remote: String,
    /// Which side changed since the last push or pull.
    pub local_changed: bool,
    pub remote_changed: bool,
    pub push: Right,
}

// ── the forge ────────────────────────────────────────────────────────

/// One pull request, named across every provider of the project.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PullRef {
    pub provider: BindingId,
    /// The provider's id of the repository.
    pub repo: String,
    pub number: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    #[default]
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Failed,
    Running,
    #[default]
    Passed,
    Skipped,
}

impl CheckState {
    pub fn label(self) -> &'static str {
        match self {
            CheckState::Failed => "Failed",
            CheckState::Running => "Running",
            CheckState::Passed => "Passed",
            CheckState::Skipped => "Skipped",
        }
    }
}

/// A verdict of a review. A provider offers some of them ([`Traits::verdicts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approve,
    ApproveWithNotes,
    Wait,
    Reject,
    /// Publish the comments and give no verdict.
    Comment,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Approve => "Approve",
            Verdict::ApproveWithNotes => "Approve with notes",
            Verdict::Wait => "Wait for the author",
            Verdict::Reject => "Reject",
            Verdict::Comment => "Comment only",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reviewer {
    pub person: Person,
    /// `None` has not voted.
    #[serde(default)]
    pub verdict: Option<Verdict>,
    #[serde(default)]
    pub required: bool,
}

/// A pull request in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRow {
    /// The provider's id of the repository, and its name.
    pub repo: String,
    pub repo_name: String,
    pub number: u64,
    /// What a person says: `!312`, `#88`.
    pub key: String,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub author: Person,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub state: PullState,
    /// The head branch. The branch of a fork is `owner:branch`, which is no name that git takes, so
    /// it never looks like a branch of the repository itself.
    pub source: String,
    pub target: String,
    /// The worst check, or `None` when there is no check or it was not read.
    #[serde(default)]
    pub checks: Option<CheckState>,
    /// The open threads, or `None` when a list did not read them.
    #[serde(default)]
    pub open_threads: Option<u32>,
    #[serde(default)]
    pub reviewers: Vec<Reviewer>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

impl PullRow {
    /// Whether the account is asked for a review and did not vote yet.
    pub fn needs_me(&self) -> bool {
        self.state == PullState::Open
            && !self.author.me
            && self
                .reviewers
                .iter()
                .any(|one| one.person.me && one.verdict.is_none())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    /// The path before a rename.
    #[serde(default)]
    pub old_path: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    /// Hunks in the unified format. `None` is a binary or a file too large for the provider.
    #[serde(default)]
    pub patch: Option<String>,
    #[serde(default)]
    pub url: String,
}

impl ChangedFile {
    /// Whether a comment can be anchored to `line` of that side: the line is in a hunk.
    pub fn has_line(&self, side: Side, line: u32) -> bool {
        self.patch
            .as_deref()
            .is_some_and(|patch| patch_lines(patch).any(|row| row.at(side) == Some(line)))
    }
}

/// One line of a patch: its numbers on each side, its mark and its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatchLine<'a> {
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// `' '`, `'+'`, `'-'`, or `'@'` for the header of a hunk.
    pub mark: char,
    pub text: &'a str,
}

impl PatchLine<'_> {
    pub fn at(&self, side: Side) -> Option<u32> {
        match side {
            Side::Old => self.old,
            Side::New => self.new,
        }
    }
}

/// Read the hunks of a patch, one line at a time. Both halves use it: the host to check a line
/// comment, and the interface to draw the diff.
pub fn patch_lines(patch: &str) -> impl Iterator<Item = PatchLine<'_>> {
    let (mut old, mut new) = (0u32, 0u32);
    patch.lines().filter_map(move |raw| {
        if let Some(header) = raw.strip_prefix("@@") {
            let mut ranges = header.split_whitespace();
            let start = |range: Option<&str>| {
                range
                    .and_then(|r| r[1..].split(',').next()?.parse::<u32>().ok())
                    .unwrap_or(1)
            };
            old = start(ranges.next().filter(|r| r.starts_with('-')));
            new = start(ranges.next().filter(|r| r.starts_with('+')));
            return Some(PatchLine {
                old: None,
                new: None,
                mark: '@',
                text: raw,
            });
        }
        if old == 0 && new == 0 {
            // A file header before the first hunk.
            return None;
        }
        let mark = raw.chars().next().unwrap_or(' ');
        let text = raw.get(1..).unwrap_or_default();
        let (was, is) = (old, new);
        let (o, n) = match mark {
            '+' => {
                new += 1;
                (None, Some(is))
            }
            '-' => {
                old += 1;
                (Some(was), None)
            }
            // `\ No newline at end of file`
            '\\' => return None,
            _ => {
                old += 1;
                new += 1;
                (Some(was), Some(is))
            }
        };
        Some(PatchLine {
            old: o,
            new: n,
            mark: if matches!(mark, '+' | '-') { mark } else { ' ' },
            text,
        })
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Old,
    #[default]
    New,
}

/// Where a line comment is anchored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub path: String,
    #[serde(default)]
    pub side: Side,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadComment {
    pub author: Person,
    pub text: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    /// `None` is a comment on the pull request itself, or on a line that is gone.
    #[serde(default)]
    pub at: Option<Anchor>,
    pub resolved: bool,
    /// Whether the provider can resolve this one.
    pub resolvable: bool,
    #[serde(default)]
    pub url: String,
    pub comments: Vec<ThreadComment>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub name: String,
    pub state: CheckState,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub note: String,
    /// Whether **Run again** can do anything.
    #[serde(default)]
    pub rerun: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    Merge,
    Squash,
    Rebase,
    /// Rebase, then a merge commit.
    SemiLinear,
}

impl Strategy {
    pub fn label(self) -> &'static str {
        match self {
            Strategy::Merge => "Merge",
            Strategy::Squash => "Squash",
            Strategy::Rebase => "Rebase",
            Strategy::SemiLinear => "Semi-linear",
        }
    }
}

/// Everything about one pull request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullDetail {
    pub row: PullRow,
    pub body: String,
    pub head: String,
    pub base: String,
    pub items: Vec<ItemShort>,
    pub files: Vec<ChangedFile>,
    pub threads: Vec<Thread>,
    pub checks: Vec<Check>,
    pub strategies: Vec<Strategy>,
    /// The provider merges it when the conditions pass.
    pub auto_merge: bool,
    /// Why it cannot be merged now, in the provider's terms. `None` is ready.
    #[serde(default)]
    pub blocked: Option<String>,
    /// What could not be read, one sentence each.
    #[serde(default)]
    pub missing: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullFilter {
    #[default]
    NeedsMe,
    Mine,
    All,
}

impl PullFilter {
    pub const ALL: [PullFilter; 3] = [PullFilter::NeedsMe, PullFilter::Mine, PullFilter::All];

    pub fn label(self) -> &'static str {
        match self {
            PullFilter::NeedsMe => "Needs my review",
            PullFilter::Mine => "Mine",
            PullFilter::All => "All open",
        }
    }

    pub fn keeps(self, row: &PullRow) -> bool {
        match self {
            PullFilter::NeedsMe => row.needs_me(),
            PullFilter::Mine => row.author.me,
            PullFilter::All => true,
        }
    }
}

/// A new pull request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPull {
    pub repo: String,
    pub source: String,
    pub target: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
    /// The item it does.
    #[serde(default)]
    pub item: Option<RemoteItemId>,
}

/// One change to a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullWrite {
    Reply {
        thread: String,
        text: String,
    },
    Resolve {
        thread: String,
        resolved: bool,
    },
    Vote(Verdict),
    Merge {
        strategy: Strategy,
    },
    /// Merge when the conditions pass, or stop that.
    AutoMerge {
        on: bool,
        strategy: Strategy,
    },
    Rerun {
        check: String,
    },
}

impl PullWrite {
    pub fn action(&self) -> Action {
        match self {
            PullWrite::Reply { .. } => Action::Thread,
            PullWrite::Resolve { .. } => Action::Resolve,
            PullWrite::Vote(_) => Action::Vote,
            PullWrite::Merge { .. } => Action::Merge,
            PullWrite::AutoMerge { .. } => Action::AutoMerge,
            PullWrite::Rerun { .. } => Action::Rerun,
        }
    }
}

// ── the review draft ─────────────────────────────────────────────────

/// Who wrote an entry of a draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftBy {
    Me,
    Agent(String),
}

/// What an entry of a draft is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftAt {
    Summary,
    Line(Anchor),
    /// A reply, by [`Thread::id`].
    Thread(String),
}

/// Where an entry has got to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftState {
    /// An entry of an agent that nobody accepted yet.
    #[default]
    Proposed,
    Accepted,
    Dropped,
    /// It is at the provider. A failure in the middle of a publish leaves the others behind.
    Published,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftEntry {
    pub id: DraftEntryId,
    pub by: DraftBy,
    pub at: DraftAt,
    pub text: String,
    pub state: DraftState,
    /// Why the entry cannot be published, as the host found it. `None` is a good one.
    #[serde(default)]
    pub invalid: Option<String>,
}

impl DraftEntry {
    /// Whether **Publish** sends it.
    pub fn goes(&self) -> bool {
        matches!(self.state, DraftState::Accepted | DraftState::Failed(_))
            && self.invalid.is_none()
            && !self.text.trim().is_empty()
    }
}

/// A review that is only in Kubiq until a person publishes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDraft {
    pub pull: PullRef,
    #[serde(default)]
    pub verdict: Option<Verdict>,
    #[serde(default)]
    pub entries: Vec<DraftEntry>,
}

/// One change to a draft. The host applies it and sends the whole draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftEdit {
    /// Add an entry, or replace the one with this id.
    Put(DraftEntry),
    SetState {
        entry: DraftEntryId,
        state: DraftState,
    },
    Verdict(Option<Verdict>),
    Discard,
}

// ── checks of a provider ─────────────────────────────────────────────

/// One thing a connection was tried for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// `Work items`, `Code`, `Builds`.
    pub label: String,
    pub ok: bool,
    #[serde(default)]
    pub note: String,
    /// The page at the provider where a person gives the right that is missing, or a wider one.
    #[serde(default)]
    pub link: Option<String>,
}

/// What a test of a project provider found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestReport {
    pub who: String,
    pub lines: Vec<Reach>,
    /// How many items the settings match, and how many are the user's. `None` was not counted.
    pub matches: Option<u32>,
    pub mine: Option<u32>,
}

impl TestReport {
    /// Whether the provider can be used: it answered for every half that is on.
    pub fn passed(&self) -> bool {
        !self.who.is_empty() && self.lines.first().is_some_and(|line| line.ok)
    }
}

// ── the family ───────────────────────────────────────────────────────

/// What the interface asks of the project providers of one project.
///
/// `ask` names the question. The interface mints it, and an answer to a question nobody waits for
/// is dropped. `confirmed` says that a person answered the dialog of an [`Right::Ask`] action, and
/// `owners` says whose item that dialog showed. The host refuses such a write without both, and
/// when the item has other owners now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvidersRequest {
    /// Everything that is configured. Answered with [`ProvidersEvent::Config`].
    Get,
    /// Add a provider, or replace the one with this id.
    Save {
        provider: Box<Binding>,
    },
    /// Drop a provider. Tasks and missions stay, and lose their link.
    Remove {
        provider: BindingId,
    },
    SetWork {
        work: Work,
    },
    /// The containers of a connection. Answered with [`ProvidersEvent::Containers`].
    Containers {
        ask: TaskSrcQueryId,
        provider: String,
        connection: ConnectionId,
    },
    Describe {
        ask: TaskSrcQueryId,
        provider: Box<Binding>,
    },
    Test {
        ask: TaskSrcQueryId,
        provider: Box<Binding>,
    },
    /// A sample of everything the provider gives, read only.
    Explore {
        ask: TaskSrcQueryId,
        provider: Box<Binding>,
    },
    /// Items of the named providers, or of all of them. One [`ProvidersEvent::Items`] or
    /// [`ProvidersEvent::Refused`] comes for each provider.
    Items {
        ask: TaskSrcQueryId,
        providers: Vec<BindingId>,
        query: Box<ItemQuery>,
        /// Where each provider goes on from, for **Load more**.
        #[serde(default)]
        after: BTreeMap<BindingId, String>,
    },
    /// An id, a key or an address that was typed. It goes past every filter.
    Find {
        ask: TaskSrcQueryId,
        text: String,
    },
    Item {
        ask: TaskSrcQueryId,
        item: ItemRef,
    },
    People {
        ask: TaskSrcQueryId,
        provider: BindingId,
        text: String,
    },
    Write {
        ask: TaskSrcQueryId,
        item: ItemRef,
        write: ItemWrite,
        #[serde(default)]
        confirmed: bool,
        /// Whose item the user confirmed, as in [`WorkPlan::owners`].
        #[serde(default)]
        owners: Option<Owners>,
        /// The item that the change was made from, as in [`WorkPlan::revision`]. The answer is
        /// `Conflict` when the written field has another value since.
        #[serde(default)]
        revision: Option<Revision>,
    },
    Create {
        ask: TaskSrcQueryId,
        provider: BindingId,
        new: Box<NewItem>,
        /// The user said yes, for a step below an item of another person.
        #[serde(default)]
        confirmed: bool,
        /// The owners of the parent, as in [`WorkPlan::owners`].
        #[serde(default)]
        owners: Option<Owners>,
    },
    /// Make or repair the branch, the workspace and the mission, then write what is ticked.
    WorkOn {
        ask: TaskSrcQueryId,
        item: ItemRef,
        plan: WorkPlan,
    },
    /// Make a mission for an item that is worked on live.
    BreakDown {
        ask: TaskSrcQueryId,
        item: ItemRef,
    },
    /// Merge the base branch into the workspace of the item.
    Update {
        ask: TaskSrcQueryId,
        item: ItemRef,
    },
    Finish {
        ask: TaskSrcQueryId,
        item: ItemRef,
        plan: FinishPlan,
    },
    /// Link an item to a branch by hand, or drop that link with `None`.
    LinkBranch {
        ask: TaskSrcQueryId,
        item: ItemRef,
        branch: Option<String>,
    },
    /// The two sides of a copy, or of a mission whose item changed.
    CopyDiff {
        ask: TaskSrcQueryId,
        task: TaskId,
    },
    /// Move the named fields of a copy. A field is in one list only.
    CopyMove {
        ask: TaskSrcQueryId,
        task: TaskId,
        push: Vec<String>,
        pull: Vec<String>,
        /// The ones of [`ProvidersEvent::CopyDiff`].
        #[serde(default)]
        owners: Option<Owners>,
        /// The one of [`ProvidersEvent::CopyDiff`], as in [`WorkPlan::revision`].
        #[serde(default)]
        revision: Option<Revision>,
    },
    /// The user saw that the item of a mission changed, and keeps the plan.
    KeepPlan {
        ask: TaskSrcQueryId,
        task: TaskId,
    },
    /// Make an item of a local task, and link the two as a copy.
    PublishTask {
        ask: TaskSrcQueryId,
        task: TaskId,
        provider: BindingId,
    },
    /// Open pull requests of the named providers, or of all of them. Answered for each one.
    Pulls {
        ask: TaskSrcQueryId,
        providers: Vec<BindingId>,
    },
    Pull {
        ask: TaskSrcQueryId,
        pull: PullRef,
    },
    PullWrite {
        ask: TaskSrcQueryId,
        pull: PullRef,
        write: PullWrite,
        /// [`PullDetail::head`] that the user looked at. A vote and a merge are refused with
        /// [`Refusal::Conflict`] when the pull request has another one now, and when this is empty.
        #[serde(default)]
        head: String,
        #[serde(default)]
        confirmed: bool,
    },
    /// Push the branch of the item and open a draft pull request that is linked to it.
    OpenPull {
        ask: TaskSrcQueryId,
        item: ItemRef,
        new: Box<NewPull>,
        /// The state to set on the item, by id.
        state: Option<String>,
        /// As in [`WorkPlan::owners`].
        #[serde(default)]
        owners: Option<Owners>,
        /// As in [`WorkPlan::revision`].
        #[serde(default)]
        revision: Option<Revision>,
    },
    /// Open the head of a pull request in a workspace.
    CheckOut {
        ask: TaskSrcQueryId,
        pull: PullRef,
    },
    Draft {
        pull: PullRef,
    },
    EditDraft {
        pull: PullRef,
        edit: DraftEdit,
    },
    /// Send every entry that [`DraftEntry::goes`], and the verdict.
    PublishDraft {
        ask: TaskSrcQueryId,
        pull: PullRef,
        /// As in [`ProvidersRequest::PullWrite`], for a draft that has a verdict.
        #[serde(default)]
        head: String,
    },
}

/// One provider as the interface holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRow {
    pub binding: Binding,
    /// The last refusal of the whole provider, until something works again.
    #[serde(default)]
    pub refused: Option<Refusal>,
}

/// What the host says about the project providers of one project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvidersEvent {
    /// To the asker of [`ProvidersRequest::Get`], and to every window after a change.
    Config {
        rows: Vec<ProviderRow>,
        work: Work,
        /// What this build has.
        infos: Vec<ProviderInfo>,
    },
    /// The file of the project providers cannot be read, and `why`. [`ProvidersEvent::Config`] is
    /// then empty, and Kubiq saves nothing, so the file is not lost.
    Unreadable { why: String },
    Containers {
        ask: TaskSrcQueryId,
        rows: Vec<RemoteContainer>,
    },
    Described {
        ask: TaskSrcQueryId,
        description: Box<Description>,
    },
    Tested {
        ask: TaskSrcQueryId,
        report: TestReport,
    },
    Explored {
        ask: TaskSrcQueryId,
        items: Vec<ItemView>,
        pulls: Vec<PullRow>,
        description: Box<Description>,
    },
    Items {
        ask: TaskSrcQueryId,
        provider: BindingId,
        rows: Vec<ItemView>,
        /// Where the next page starts. `None` is the end.
        after: Option<String>,
        /// How many there are, when the provider says.
        total: Option<u32>,
        read_at: DateTime<Utc>,
        /// This is the last good answer, and the provider did not answer now.
        #[serde(default)]
        stale: Option<Refusal>,
    },
    /// The answer to `Item`, `Find`, `Write` and `Create`, and the item after a verb.
    Item {
        ask: TaskSrcQueryId,
        item: Box<ItemView>,
    },
    /// The answer to `Find` when nothing has that id.
    NotFound { ask: TaskSrcQueryId },
    People {
        ask: TaskSrcQueryId,
        rows: Vec<Person>,
    },
    /// A question about one provider or one item was refused.
    Refused {
        ask: TaskSrcQueryId,
        #[serde(default)]
        provider: Option<BindingId>,
        why: Refusal,
    },
    /// A verb is done. `notes` says what each part did, one sentence each.
    Done {
        ask: TaskSrcQueryId,
        notes: Vec<Note>,
        #[serde(default)]
        workspace: Option<ProjectId>,
        #[serde(default)]
        task: Option<TaskId>,
        #[serde(default)]
        pull: Option<PullRef>,
    },
    CopyDiff {
        ask: TaskSrcQueryId,
        task: TaskId,
        fields: Vec<CopyField>,
        /// Who has the item now. [`ProvidersRequest::CopyMove`] says it back.
        #[serde(default)]
        owners: Option<Owners>,
        /// The item that the fields are from. [`ProvidersRequest::CopyMove`] says it back.
        #[serde(default)]
        revision: Option<Revision>,
        /// `Chen's item`, for the user to read before a push. Empty when the user needs no yes.
        #[serde(default)]
        whose: Option<String>,
    },
    Pulls {
        ask: TaskSrcQueryId,
        provider: BindingId,
        rows: Vec<PullRow>,
    },
    Pull {
        ask: TaskSrcQueryId,
        provider: BindingId,
        detail: Box<PullDetail>,
        rights: Rights,
    },
    /// The draft of a pull request, to every window after each change. `None` is none.
    Draft {
        pull: PullRef,
        draft: Option<Box<ReviewDraft>>,
    },
    /// An item changed through Kubiq. A window that shows it draws this one.
    ItemChanged { item: Box<ItemView> },
}

/// What a [`Note`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotePart {
    State,
    Comment,
    Assignee,
    Branch,
    Workspace,
    /// The mission, or the task of a copy.
    Mission,
    PullRequest,
    Steps,
}

/// What one part of a verb did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub ok: bool,
    pub text: String,
    /// `None` when no part of a dialog is meant.
    #[serde(default)]
    pub part: Option<NotePart>,
}

impl Note {
    pub fn ok(text: impl Into<String>) -> Self {
        Self {
            ok: true,
            text: text.into(),
            part: None,
        }
    }

    pub fn failed(text: impl Into<String>) -> Self {
        Self {
            ok: false,
            text: text.into(),
            part: None,
        }
    }

    pub fn about(mut self, part: NotePart) -> Self {
        self.part = Some(part);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_takes_the_key_and_the_words_and_gives_the_key_back() {
        let setup = Setup::default();
        let branch = setup.branch("#4711", "Retry failed payments!");
        assert_eq!(branch, "feature/4711-retry-failed-payments");
        assert_eq!(setup.key_in(&branch), Some("4711"));
        assert_eq!(setup.key_in("feature/4711"), Some("4711"));
        assert_eq!(setup.key_in("feature/4711_x"), None);
        assert_eq!(setup.key_in("main"), None);
        assert_eq!(setup.branch("#4", "???"), "feature/4");
    }

    #[test]
    fn an_earlier_record_with_one_area_reads_as_a_list() {
        let old: Setup = serde_json::from_str(r#"{ "area": "Shop\\Web" }"#).unwrap();
        assert_eq!(old.areas, ["Shop\\Web"]);
        assert!(!old.view_only && old.finish_state);
        let again: Setup = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(again, old);
        assert!(
            serde_json::from_str::<Setup>("{}")
                .unwrap()
                .areas
                .is_empty()
        );
    }

    #[test]
    fn a_pattern_without_the_key_is_refused() {
        assert!(Setup::pattern_error("feature/{slug}").is_some());
        assert!(Setup::pattern_error("a b/{key}").is_some());
        assert!(Setup::pattern_error(&Setup::pattern()).is_none());
    }

    #[test]
    fn an_action_nobody_set_is_absent() {
        let mut rights = Rights::default();
        assert_eq!(rights.of(Action::Merge), &Right::Absent);
        assert!(!rights.of(Action::Merge).drawn());
        rights.set(Action::Merge, Right::Denied("no".into()));
        assert!(rights.of(Action::Merge).drawn());
        assert!(!rights.of(Action::Merge).usable());
    }

    #[test]
    fn a_patch_numbers_both_sides_and_says_which_lines_take_a_comment() {
        let patch = "@@ -10,3 +10,4 @@ fn x()\n a\n-b\n+c\n+d\n e\n\\ No newline at end of file";
        let rows: Vec<_> = patch_lines(patch).collect();
        assert_eq!(rows.len(), 6);
        assert_eq!((rows[1].old, rows[1].new), (Some(10), Some(10)));
        assert_eq!((rows[2].old, rows[2].new), (Some(11), None));
        assert_eq!((rows[4].old, rows[4].new), (None, Some(12)));
        assert_eq!((rows[5].old, rows[5].new), (Some(12), Some(13)));
        let file = ChangedFile {
            path: "x.rs".into(),
            patch: Some(patch.into()),
            ..Default::default()
        };
        assert!(file.has_line(Side::New, 12));
        assert!(!file.has_line(Side::New, 88));
        assert!(!file.has_line(Side::Old, 13));
    }

    #[test]
    fn a_binding_from_before_the_settings_keeps_its_copies_in_step() {
        let setup: Setup = serde_json::from_str("{}").expect("every field has a default");
        assert_eq!(setup, Setup::default());
        assert!(setup.keep_in_step && setup.tracker && !setup.forge && !setup.draft);
        assert!(!Setup::draft(&Traits::default()).keep_in_step);
    }
}
