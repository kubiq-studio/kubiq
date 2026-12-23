//! What this user can do to one item or one pull request, now.
//!
//! Three levels are joined: what the provider can do at all, what it refused to let this account
//! do, and the thing itself. The interface draws the answer, and the host asks the same function
//! again before it sends a write.

use std::collections::BTreeMap;

use kubiq_proto::providers::{
    Action, Description, Others, Owners, Person, PullDetail, PullState, Refusal, Right, Rights,
    StandardField, Traits,
};
use kubiq_proto::tasksrc::{Binding, RemoteItem};

/// The actions on a work item, apart from the ones on a pull request.
const ON_ITEM: [Action; 16] = [
    Action::State,
    Action::Assign,
    Action::Title,
    Action::Body,
    Action::Labels,
    Action::Priority,
    Action::Cycle,
    Action::Area,
    Action::Estimate,
    Action::Field,
    Action::Comment,
    Action::Create,
    Action::Step,
    Action::CreateStep,
    Action::Link,
    Action::OpenPull,
];

const ON_PULL: [Action; 6] = [
    Action::Thread,
    Action::Resolve,
    Action::Vote,
    Action::Merge,
    Action::AutoMerge,
    Action::Rerun,
];

/// Whether an action changes what the item says. A comment, a link and a pull request leave the
/// item as its owner made it, so nobody is asked about them.
fn changes(action: Action) -> bool {
    !matches!(
        action,
        Action::Comment | Action::Create | Action::Link | Action::OpenPull
    )
}

/// Mark the user on everybody an item names.
pub fn mark_me(item: &mut RemoteItem, me: &Person) {
    let facts = &mut item.facts;
    for person in facts.people.iter_mut().chain(&mut facts.author) {
        person.me |= !me.id.is_empty() && person.id.eq_ignore_ascii_case(&me.id);
    }
}

/// Whether nobody read who the item is assigned to. It can be anybody's.
fn unknown(item: &RemoteItem) -> bool {
    item.facts.people.is_empty() && !item.facts.people_read
}

/// `Chen's item`, when the item belongs to somebody and not to the user, or when nobody knows.
pub fn others(item: &RemoteItem) -> Option<String> {
    let people = &item.facts.people;
    if unknown(item) {
        return Some("It is not known who has this item".into());
    }
    if people.iter().any(|person| person.me) {
        return None;
    }
    let first = people.first()?;
    let name = first.name.split_whitespace().next().unwrap_or(&first.id);
    Some(format!("{name}'s item"))
}

/// Why nothing is written to the items of a provider that is only looked at.
const VIEW_ONLY: &str = "The settings of this project provider only let you view its items.";

/// The answer for every write to an item, when the settings allow none.
pub fn view_only(binding: &Binding) -> Option<Right> {
    let on = binding.setup.view_only;
    on.then(|| Right::Denied(VIEW_ONLY.into()))
}

/// What the owner of an item leaves to the user, by the settings of the provider.
pub fn of_owner(binding: &Binding, item: &RemoteItem) -> Right {
    if let Some(right) = view_only(binding) {
        return right;
    }
    match (others(item), binding.setup.others) {
        (None, _) => Right::Allowed,
        (Some(whose), Others::Ask) => Right::Ask(whose),
        (Some(whose), Others::Never) => Right::Denied(format!(
            "{whose}. The settings of this project provider do not let you change it."
        )),
    }
}

/// The rights on one item. `denied` is what the provider refused before. `open_pull` is the answer
/// of the project's pull request providers, because the code can be somewhere else than the item.
pub fn of_item(
    binding: &Binding,
    traits: &Traits,
    description: Option<&Description>,
    denied: &BTreeMap<Action, String>,
    open_pull: &Right,
    item: &RemoteItem,
) -> Rights {
    let mut rights = Rights::default();
    let owned = of_owner(binding, item);
    for action in ON_ITEM {
        if !traits.actions.contains(&action) {
            continue;
        }
        let right = if let Some(right) = view_only(binding) {
            right
        } else if let Some(why) = denied.get(&action) {
            Right::Denied(why.clone())
        } else if action == Action::Comment && item.facts.locked {
            Right::Denied("The conversation is locked.".into())
        } else {
            match changes(action) {
                true => owned.clone(),
                false => Right::Allowed,
            }
        };
        rights.set(action, right);
    }
    // A custom field that fills a standard one is written as a field.
    for (key, held) in &binding.setup.fields {
        let Some(target) = held.fills else { continue };
        let action = match target {
            StandardField::Area => Action::Area,
            StandardField::Estimate => Action::Estimate,
            StandardField::Priority => Action::Priority,
        };
        let writable = description
            .and_then(|held| held.fields.iter().find(|field| field.key == *key))
            .is_some_and(|field| field.writable);
        let right = match rights.of(Action::Field) {
            Right::Absent => Right::Absent,
            _ if !writable => Right::Denied("This field cannot be changed here.".into()),
            right => right.clone(),
        };
        rights.set(action, right);
    }
    rights.0.remove(&Action::OpenPull);
    if open_pull.drawn() {
        rights.set(Action::OpenPull, open_pull.clone());
    }
    rights
}

/// The rights on one pull request.
pub fn of_pull(traits: &Traits, denied: &BTreeMap<Action, String>, detail: &PullDetail) -> Rights {
    let row = &detail.row;
    let over = match row.state {
        PullState::Open => None,
        PullState::Merged => Some("The pull request is merged."),
        PullState::Closed => Some("The pull request is closed."),
    };
    let mut rights = Rights::default();
    for action in ON_PULL {
        if !traits.actions.contains(&action) {
            continue;
        }
        let talk = matches!(action, Action::Thread | Action::Resolve);
        let reason = denied
            .get(&action)
            .cloned()
            .or_else(|| over.filter(|_| !talk).map(str::to_string))
            .or_else(|| match action {
                Action::Merge => detail.blocked.clone().or_else(|| {
                    row.draft
                        .then(|| "The pull request is still a draft.".to_string())
                }),
                Action::Vote if row.author.me => {
                    Some("You cannot vote on your own pull request.".into())
                }
                _ => None,
            });
        rights.set(action, reason.map_or(Right::Allowed, Right::Denied));
    }
    rights
}

/// Whether the yes of a person holds for this item: the owners that the person saw have it now.
pub fn answered(shown: Option<&Owners>, item: &RemoteItem) -> bool {
    shown.is_some_and(|shown| *shown == Owners::of(item))
}

/// Refuse a write whose right does not allow it. `confirmed` says that a person answered.
pub fn enforce(right: &Right, confirmed: bool) -> Result<(), Refusal> {
    match right {
        Right::Allowed => Ok(()),
        Right::Ask(_) if confirmed => Ok(()),
        Right::Ask(why) => Err(Refusal::Denied(format!("{why}. Confirm the change first."))),
        Right::Denied(why) => Err(Refusal::Denied(why.clone())),
        Right::Absent => Err(Refusal::Absent),
    }
}
