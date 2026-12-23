//! The dialogs of the work items: what each one holds while it is open, and what its button sends.
//!
//! One is open at a time. Each dialog that writes at the provider shows its writes with a tick, and
//! the plan that goes to the host is made from the ticks alone.

use std::collections::{BTreeMap, BTreeSet};

use kubiq_proto::ids::{BindingId, TaskId, TaskSrcQueryId};
use kubiq_proto::providers::{
    Action, Category, CopyField, FinishPlan, ItemRef, ItemView, ItemWrite, NewItem, NewPull, Note,
    NotePart, Owners, PullRef, PullWrite, Refusal, Right, Setup, StateOption, Strategy, Way,
    WorkPlan,
};
use kubiq_proto::tasksrc::Revision;

use crate::state::items::{ItemsChoice, Listing};

#[derive(Clone, Debug, PartialEq)]
pub enum ItemsDialog {
    /// A write on an item of somebody else.
    Confirm {
        item: ItemRef,
        write: ItemWrite,
        who: String,
        owners: Owners,
        /// The item that the user changed.
        from: Revision,
    },
    /// The same for a pull request.
    ConfirmPull {
        pull: PullRef,
        write: PullWrite,
        /// The head that the user looked at when the question opened.
        head: String,
        who: String,
    },
    /// Several states fit the column that the card was dropped on.
    PickState {
        item: ItemRef,
        category: Category,
        options: Vec<StateOption>,
        picked: usize,
    },
    Work(WorkDialog),
    OpenPull(PullDialog),
    Finish(FinishDialog),
    /// Bind a branch that only the branch pattern matched.
    Link {
        item: ItemRef,
        branch: String,
    },
    Merge {
        pull: PullRef,
        strategy: Strategy,
        /// The head that the user looked at when the question opened.
        head: String,
        /// The person it asks about, when the pull request is not the user's own.
        who: Option<String>,
    },
    New(NewDialog),
    Browse(Box<Browse>),
    /// The item of a mission changed after its plan was made. `fields` arrives later.
    Changed {
        task: TaskId,
        fields: Option<Vec<CopyField>>,
    },
    Copy(CopyDialog),
    Publish {
        task: TaskId,
        provider: BindingId,
    },
}

impl ItemsDialog {
    /// The provider of the one item or pull request that the dialog is about.
    pub fn provider(&self) -> Option<BindingId> {
        match self {
            ItemsDialog::Confirm { item, .. }
            | ItemsDialog::PickState { item, .. }
            | ItemsDialog::Link { item, .. } => Some(item.provider),
            ItemsDialog::Work(held) => Some(held.item.provider),
            ItemsDialog::OpenPull(held) => Some(held.item.provider),
            ItemsDialog::Finish(held) => Some(held.item.provider),
            ItemsDialog::ConfirmPull { pull, .. } | ItemsDialog::Merge { pull, .. } => {
                Some(pull.provider)
            }
            ItemsDialog::New(held) => Some(held.provider),
            ItemsDialog::Browse(_)
            | ItemsDialog::Changed { .. }
            | ItemsDialog::Copy(_)
            | ItemsDialog::Publish { .. } => None,
        }
    }
}

/// A state write with its tick.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateTick {
    pub on: bool,
    pub options: Vec<StateOption>,
    pub picked: usize,
}

impl StateTick {
    /// The states of `category` that the item can reach. `first` is the one that the settings name.
    pub fn new(view: &ItemView, category: Category, first: Option<&str>, on: bool) -> Self {
        let may = view.rights.of(Action::State).usable();
        let options: Vec<StateOption> = view
            .states
            .iter()
            .filter(|one| one.reachable && one.category == category && one.id != view.state.id)
            .filter(|_| may)
            .cloned()
            .collect();
        let picked = first
            .and_then(|id| options.iter().position(|one| one.id == id))
            .unwrap_or(0);
        Self {
            on: on && !options.is_empty(),
            options,
            picked,
        }
    }

    pub fn state(&self) -> Option<String> {
        let picked = self.options.get(self.picked)?;
        self.on.then(|| picked.id.clone())
    }
}

/// *Work on this* and *Copy to Kubiq*.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkDialog {
    pub item: ItemRef,
    /// Who had the item when the dialog opened. The yes of the user is about them.
    pub owners: Owners,
    /// The item that the dialog shows. The host replaces no newer value.
    pub revision: Revision,
    pub way: Way,
    /// `None` when the item is the user's, or when it cannot be assigned.
    pub assign: Option<bool>,
    pub state: StateTick,
    pub skip_plan: bool,
}

impl WorkDialog {
    pub fn new(view: &ItemView, setup: &Setup, way: Way) -> Self {
        let may_assign = view.rights.of(Action::Assign).usable() && !view.mine();
        // An item that is in progress already stays in its state.
        let starts = view.state.category == Category::Proposed && way != Way::Copy;
        let state = if starts {
            StateTick::new(
                view,
                Category::Active,
                setup.start_state.as_deref(),
                setup.work_state,
            )
        } else {
            StateTick::default()
        };
        Self {
            item: view.re(),
            owners: Owners::of(&view.item),
            revision: view.item.revision.clone(),
            way,
            assign: (may_assign && way != Way::Copy).then_some(setup.work_assign),
            state,
            skip_plan: false,
        }
    }

    pub fn plan(&self) -> WorkPlan {
        WorkPlan {
            way: self.way,
            assign: self.assign == Some(true),
            state: self.state.state(),
            skip_plan: self.skip_plan && self.way == Way::LocalSteps,
            owners: Some(self.owners.clone()),
            revision: Some(self.revision.clone()),
        }
    }
}

/// *Open pull request*. The title and the text are in the fields of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullDialog {
    pub item: ItemRef,
    /// As in [`WorkDialog`].
    pub owners: Owners,
    pub revision: Revision,
    pub draft: bool,
    pub state: StateTick,
}

impl PullDialog {
    pub fn new(view: &ItemView, setup: &Setup) -> Self {
        Self {
            item: view.re(),
            owners: Owners::of(&view.item),
            revision: view.item.revision.clone(),
            draft: true,
            state: StateTick::new(view, Category::Review, setup.pull_state.as_deref(), false),
        }
    }

    pub fn plan(&self, title: &str, body: &str) -> (NewPull, Option<String>) {
        let new = NewPull {
            title: title.trim().into(),
            body: body.trim().into(),
            draft: self.draft,
            item: Some(self.item.item.clone()),
            // The host fills in the repository of this project, the branch of the item and the
            // default branch.
            ..NewPull::default()
        };
        (new, self.state.state())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishDialog {
    pub item: ItemRef,
    /// As in [`WorkDialog`].
    pub owners: Owners,
    pub revision: Revision,
    pub state: StateTick,
    /// `None` when comments are not allowed.
    pub comment: Option<bool>,
    /// Each is `None` when there is nothing to remove or to archive.
    pub workspace: Option<bool>,
    pub branch: Option<bool>,
    pub archive: Option<bool>,
}

impl FinishDialog {
    pub fn new(view: &ItemView, setup: &Setup) -> Self {
        let held = &view.activity;
        let done = view.state.category.closed();
        Self {
            item: view.re(),
            owners: Owners::of(&view.item),
            revision: view.item.revision.clone(),
            state: StateTick::new(
                view,
                Category::Done,
                setup.end_state.as_deref(),
                !done && setup.finish_state,
            ),
            // The tick is on when there is a summary of a mission to post.
            comment: view
                .rights
                .of(Action::Comment)
                .usable()
                .then_some(held.summary.is_some()),
            workspace: held.workspace.map(|_| true),
            // A branch is only deleted with its workspace, and only a branch that is bound.
            branch: (held.branch.is_some() && held.workspace.is_some()).then_some(true),
            archive: (held.task.is_some() && held.way == Some(Way::LocalSteps)).then_some(true),
        }
    }

    pub fn plan(&self, comment: &str) -> FinishPlan {
        let comment = comment.trim();
        let gone = self.workspace == Some(true);
        FinishPlan {
            state: self.state.state(),
            comment: (self.comment == Some(true) && !comment.is_empty()).then(|| comment.into()),
            remove_workspace: gone,
            delete_branch: gone && self.branch == Some(true),
            archive: self.archive == Some(true),
            owners: Some(self.owners.clone()),
            revision: Some(self.revision.clone()),
        }
    }

    /// A part was not done. Take out what the notes say is done, so that the rest can go again.
    /// `false` when nothing is left.
    pub fn keep_rest(&mut self, view: &ItemView, comment: &str, notes: &[Note]) -> bool {
        let done = |part| {
            let mut about = notes
                .iter()
                .filter(|note| note.part == Some(part))
                .peekable();
            about.peek().is_some() && about.all(|note| note.ok)
        };
        if done(NotePart::Comment) {
            self.comment = self.comment.map(|_| false);
        }
        if done(NotePart::State) {
            self.state = StateTick::default();
        }
        // The user read why, and the dialog is about the item as it is now.
        self.revision = view.item.revision.clone();
        if done(NotePart::Workspace) {
            self.workspace = None;
        }
        // A branch is only deleted with its workspace.
        if self.workspace.is_none() || done(NotePart::Branch) {
            self.branch = None;
        }
        if done(NotePart::Mission) {
            self.archive = None;
        }
        let rest = self.plan(comment);
        rest.state.is_some() || rest.comment.is_some() || rest.remove_workspace || rest.archive
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDialog {
    pub provider: BindingId,
    pub kind: Option<String>,
    pub assign: bool,
    /// The title was empty when *Create* was pressed.
    pub untitled: bool,
}

impl NewDialog {
    pub fn plan(&self, title: &str, body: &str, values: BTreeMap<String, String>) -> NewItem {
        NewItem {
            title: title.trim().into(),
            body: body.trim().into(),
            kind: self.kind.clone(),
            values,
            assign_me: self.assign,
            parent: None,
        }
    }
}

/// What a pick in the browser is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseFor {
    Open,
    Work(Way),
    Context,
}

impl BrowseFor {
    pub fn title(self) -> &'static str {
        match self {
            BrowseFor::Open => "Work items",
            BrowseFor::Work(Way::Live) => "New workspace from an item",
            BrowseFor::Work(_) => "New mission from an item",
            BrowseFor::Context => "Add items to an agent",
        }
    }

    pub fn confirm(self, picks: usize) -> String {
        match self {
            BrowseFor::Open => "Open".into(),
            BrowseFor::Work(_) => "Work on this".into(),
            BrowseFor::Context => format!("Add as context ({picks})"),
        }
    }

    pub fn several(self) -> bool {
        self == BrowseFor::Context
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Browse {
    pub purpose: BrowseFor,
    pub choice: ItemsChoice,
    pub list: Listing,
    /// The text that the list was asked with.
    pub text: String,
    /// The item that is shown on the right.
    pub at: Option<ItemRef>,
    pub picked: BTreeSet<ItemRef>,
    /// The item that the text names: a number or an address.
    pub jump: Jump,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Jump {
    #[default]
    None,
    Asked(TaskSrcQueryId),
    /// The item, and a number for the row that shows it.
    Found(ItemRef, u64),
    Nothing,
    Refused(Refusal),
}

/// Whether a text names one item: `4711`, `#88`, `PAY-12` or an address.
pub fn names_item(text: &str) -> bool {
    let text = text.trim();
    if crate::state::items::web(text) {
        return true;
    }
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    let bare = text.trim_start_matches(['#', '!']);
    digits(bare)
        || bare.split_once('-').is_some_and(|(before, after)| {
            digits(after)
                && before
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase())
                && before.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

impl Browse {
    pub fn new(purpose: BrowseFor, choice: ItemsChoice) -> Self {
        Self {
            purpose,
            choice,
            list: Listing::default(),
            text: String::new(),
            at: None,
            picked: BTreeSet::new(),
            jump: Jump::None,
        }
    }

    /// The items that the button takes.
    pub fn picks(&self) -> Vec<ItemRef> {
        if self.purpose.several() {
            self.picked.iter().cloned().collect()
        } else {
            self.at.iter().cloned().collect()
        }
    }
}

/// Which side a field of a copy takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Push,
    Pull,
}

/// Move the fields of a copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyDialog {
    pub task: TaskId,
    pub fields: Option<Vec<CopyField>>,
    /// Who had the item when the table was made.
    pub owners: Option<Owners>,
    /// The item that the table is from.
    pub revision: Option<Revision>,
    /// `Chen's item`, when it is not the user's.
    pub whose: Option<String>,
    /// The ticked fields, each with its side.
    pub picks: BTreeMap<String, Pick>,
}

/// The side that can move without a choice. `None` is a field that changed on both.
pub fn side_of(field: &CopyField) -> Option<Pick> {
    match (field.local_changed, field.remote_changed) {
        (true, false) => Some(Pick::Push),
        (false, _) => Some(Pick::Pull),
        (true, true) => None,
    }
}

impl CopyDialog {
    pub fn new(task: TaskId) -> Self {
        Self {
            task,
            fields: None,
            owners: None,
            revision: None,
            whose: None,
            picks: BTreeMap::new(),
        }
    }

    /// Take the table. A field that changed on one side is ticked. One that changed on both waits
    /// for the user, because each side would lose something.
    pub fn fill(&mut self, fields: Vec<CopyField>) {
        self.picks = fields
            .iter()
            .filter_map(|field| Some((field.field.clone(), side_of(field)?, field)))
            .filter(|(_, pick, field)| *pick == Pick::Pull || field.push.usable())
            .map(|(name, pick, _)| (name, pick))
            .collect();
        self.fields = Some(fields);
    }

    pub fn toggle(&mut self, field: &str, pick: Pick) {
        if self.picks.get(field) == Some(&pick) {
            self.picks.remove(field);
        } else {
            self.picks.insert(field.into(), pick);
        }
    }

    /// The fields to push and the fields to pull.
    pub fn plan(&self) -> (Vec<String>, Vec<String>) {
        let of = |side: Pick| {
            self.picks
                .iter()
                .filter(|(_, pick)| **pick == side)
                .map(|(name, _)| name.clone())
                .collect()
        };
        (of(Pick::Push), of(Pick::Pull))
    }
}

/// Which verbs an item offers. The state of the item decides, and never its provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Work(Way),
    BreakDown,
    OpenPull,
    Finish,
}

/// The menu of *Work on this*, with the reason of each verb that is off.
pub fn verbs(view: &ItemView, forges: bool) -> Vec<(Verb, Option<&'static str>)> {
    let held = &view.activity;
    let here = held.workspace.is_some();
    let mut out = vec![
        (Verb::Work(Way::LocalSteps), None),
        (Verb::Work(Way::Live), None),
        (
            Verb::Work(Way::Copy),
            (held.way == Some(Way::Copy)).then_some("There is a copy already"),
        ),
        (
            Verb::BreakDown,
            if held.is_empty() {
                Some("Start the work first")
            } else if held.task.is_some() {
                Some("There is a mission or a copy already")
            } else {
                None
            },
        ),
    ];
    let right = view.rights.of(Action::OpenPull);
    if forges && right.drawn() {
        let off = if !here {
            Some("It needs a workspace on this machine")
        } else if held.pull.is_some() {
            Some("There is a pull request already")
        } else if matches!(right, Right::Denied(_)) {
            Some("This account cannot open a pull request here")
        } else {
            None
        };
        out.push((Verb::OpenPull, off));
    }
    out.push((
        Verb::Finish,
        held.is_empty().then_some("Nothing was started"),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, local: bool, remote: bool, push: Right) -> CopyField {
        CopyField {
            field: name.into(),
            local: "a".into(),
            remote: "b".into(),
            local_changed: local,
            remote_changed: remote,
            push,
        }
    }

    #[test]
    fn a_field_that_changed_on_both_sides_waits_for_a_choice() {
        let mut dialog = CopyDialog::new(TaskId::generate());
        dialog.fill(vec![
            field("title", true, false, Right::Allowed),
            field("body", false, true, Right::Absent),
            field("labels", true, true, Right::Allowed),
            field("state", true, false, Right::Denied("no".into())),
        ]);
        assert_eq!(dialog.plan(), (vec!["title".into()], vec!["body".into()]));
        dialog.toggle("labels", Pick::Push);
        dialog.toggle("labels", Pick::Pull);
        dialog.toggle("title", Pick::Push);
        assert_eq!(
            dialog.plan(),
            (vec![], vec!["body".into(), "labels".into()])
        );
    }

    #[test]
    fn a_number_a_key_and_an_address_name_an_item() {
        for text in ["4711", "#88", "PAY-12", " https://x.example/i/1 "] {
            assert!(names_item(text), "{text}");
        }
        for text in ["", "#", "retry", "retry-2", "file:///x", "12 fixes"] {
            assert!(!names_item(text), "{text}");
        }
    }
}
