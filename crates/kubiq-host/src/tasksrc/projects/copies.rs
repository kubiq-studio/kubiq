//! Copies of an item, and the mark of a mission whose item changed after its plan.

use std::collections::BTreeMap;

use chrono::Utc;
use kubiq_proto::ids::{BindingId, TaskId, TaskSrcQueryId};
use kubiq_proto::providers::{
    Category, CopyField, CycleFilter, Depth, ItemQuery, ItemWrite, NewItem, Note, Owners,
    ProvidersEvent, Refusal, Right, StateInfo, Way,
};
use kubiq_proto::tasksrc::{Binding, LinkState, RemoteItem, Revision, TaskLink};
use kubiq_proto::work::{Status, TaskRecord};

use super::{Call, Side};
use crate::tasksrc::outbound::{local_hashes, local_text, remote_text};
use crate::tasksrc::rights;
use crate::tasksrc::sync::{
    FIELD_BODY, FIELD_LABELS, FIELD_LANE, FIELD_TITLE, Pass, Reconcile, hashes,
};

/// The fields of a copy that move by hand: the word on the wire, and the key of a link row.
const FIELDS: [(&str, &str); 4] = [
    ("title", FIELD_TITLE),
    ("body", FIELD_BODY),
    ("state", FIELD_LANE),
    ("labels", FIELD_LABELS),
];

/// Give a board column to each state that has none. The user's own columns stay.
pub fn fill_lanes(binding: &mut Binding, states: &[StateInfo]) {
    for state in states {
        let status = match binding.setup.category(&state.id, state.category) {
            Category::Proposed => Status::Backlog,
            Category::Active => Status::InProgress,
            Category::Review => Status::InReview,
            Category::Done => Status::Done,
            Category::Dropped => Status::Abandoned,
        };
        binding.lanes.entry(state.id.clone()).or_insert(status);
    }
}

/// A new row between a task and an item, in step as of now.
pub fn link_row(binding: &Binding, task: &TaskRecord, item: &RemoteItem, way: Way) -> TaskLink {
    TaskLink {
        binding: binding.id,
        task: task.id,
        item: item.id.clone(),
        container: binding.container.clone(),
        revision: item.revision.clone(),
        hash: hashes(binding, item),
        local: local_hashes(task),
        drift: Vec::new(),
        synced_at: Utc::now(),
        state: LinkState::Linked,
        way,
        changed: false,
    }
}

fn differs(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>, field: &str) -> bool {
    // A field that was never compared did not change.
    old.get(field)
        .is_some_and(|held| Some(held) != new.get(field))
}

impl Call {
    /// Store a new link row and tell every window. Its provider can be removed since it was read.
    pub fn put_link(&self, row: TaskLink) -> Result<(), Refusal> {
        let held = self
            .edit(|file| {
                let held = file.binding(row.binding).is_some();
                if held {
                    file.put_link(row.clone());
                }
                held
            })
            .ok_or_else(unsaved)?;
        if !held {
            return Err(Refusal::Missing(
                "This project provider is no longer in the project.".into(),
            ));
        }
        self.sinks.everyone.send(self.link_message(row));
        Ok(())
    }

    /// Change the link row that is there now, and tell every window. `read` is the row as it was
    /// when the work on it started. When that link is gone, or is to another item, nothing changes.
    pub fn change_link(
        &self,
        read: &TaskLink,
        change: impl FnOnce(&mut TaskLink),
    ) -> Result<(), Refusal> {
        let row = self
            .edit(|file| {
                let row = file.links.iter_mut().find(|row| {
                    (row.task, row.binding, &row.item) == (read.task, read.binding, &read.item)
                })?;
                change(row);
                Some(row.clone())
            })
            .ok_or_else(unsaved)?;
        if let Some(row) = row {
            self.sinks.everyone.send(self.link_message(row));
        }
        Ok(())
    }

    /// Mark the mission of an item that is not the one its plan was made for. A list does not
    /// carry a whole body, so the body counts only when the item was opened.
    pub fn note_change(&self, binding: &Binding, item: &RemoteItem) {
        let now = hashes(binding, item);
        let stale = |row: &TaskLink| {
            row.binding == binding.id
                && row.item == item.id
                && row.way == Way::LocalSteps
                && !row.changed
                && (differs(&row.hash, &now, FIELD_TITLE)
                    || (item.facts.depth == Depth::Full && differs(&row.hash, &now, FIELD_BODY)))
        };
        // Every row of every list comes here, so the file is written only for a real change.
        let open = |row: &TaskLink| {
            self.task(row.task)
                .is_some_and(|task| !matches!(task.status, Status::Done | Status::Abandoned))
        };
        if !self.file().links.iter().any(|row| stale(row) && open(row)) {
            return;
        }
        let marked = self.edit(|file| {
            let mut marked = Vec::new();
            for row in file.links.iter_mut().filter(|row| stale(row)) {
                row.changed = true;
                marked.push(row.clone());
            }
            marked
        });
        for row in marked.unwrap_or_default() {
            self.sinks.everyone.send(self.link_message(row));
        }
    }

    /// The copy of an item: the one that is there, or a new one.
    pub fn copy_of(&self, side: &Side, item: &RemoteItem) -> Result<(TaskId, bool), Refusal> {
        let tasks = super::ids(&self.shared.work, self.project);
        let made = self
            .edit(|file| {
                let held = file.links.iter().find(|row| {
                    row.binding == side.binding.id
                        && row.item == item.id
                        && row.way == Way::Copy
                        && row.state != LinkState::Unlinked
                        && tasks.contains(&row.task)
                });
                if let Some(row) = held {
                    return (Some(row.task), None);
                }
                let mut pass = Pass::default();
                Reconcile::new(side.provider, &side.who, &self.shared.work, self.project).import(
                    &side.binding,
                    file,
                    item,
                    Utc::now(),
                    &mut pass,
                );
                (None, Some(pass))
            })
            .ok_or_else(unsaved)?;
        match made {
            (Some(task), _) => Ok((task, false)),
            (None, pass) => {
                let pass = pass.unwrap_or_default();
                let task = pass.created.first().copied();
                for message in pass.messages {
                    self.sinks.everyone.send(message);
                }
                for row in pass.links {
                    self.sinks.everyone.send(self.link_message(row));
                }
                task.map(|task| (task, true))
                    .ok_or_else(|| Refusal::Other("The task could not be made.".into()))
            }
        }
    }

    /// The link of a task, its provider and the item as it is now.
    fn linked(&self, task: TaskId) -> Result<(TaskLink, TaskRecord, Side<'_>), Refusal> {
        let gone = || Refusal::Missing("This task has no work item.".into());
        let row = self.file().link(task).cloned().ok_or_else(gone)?;
        let record = self.task(task).ok_or_else(gone)?;
        let side = self.side_of(row.binding)?;
        Ok((row, record, side))
    }

    pub fn copy_diff(&self, ask: TaskSrcQueryId, task: TaskId) -> Result<(), Refusal> {
        let (row, record, side) = self.linked(task)?;
        let item = side.open(&row.item)?;
        let fields = self.fields(&row, &record, &side, &item);
        self.tell(ProvidersEvent::CopyDiff {
            ask,
            task,
            fields,
            owners: Some(Owners::of(&item)),
            revision: Some(item.revision.clone()),
            whose: rights::others(&item),
        });
        Ok(())
    }

    fn fields(
        &self,
        row: &TaskLink,
        record: &TaskRecord,
        side: &Side,
        item: &RemoteItem,
    ) -> Vec<CopyField> {
        let binding = &side.binding;
        let (here, there) = (local_hashes(record), hashes(binding, item));
        let rights = side.rights(&self.local(&[]), item);
        FIELDS
            .iter()
            // A mission stands for a live item. Only what its plan was made from is compared.
            .filter(|(name, _)| row.way == Way::Copy || matches!(*name, "title" | "body"))
            .filter_map(|(name, field)| {
                let (local, remote) =
                    (local_text(record, field), remote_text(binding, item, field));
                if local == remote {
                    return None;
                }
                let push = if row.way != Way::Copy {
                    Right::Absent
                } else if *field == FIELD_LANE && binding.lane_of(record.status).is_none() {
                    Right::Denied("No state of the project provider stands for this column.".into())
                } else {
                    write_of(binding, record, field)
                        .map_or(Right::Absent, |write| rights.of(write.action()).clone())
                };
                Some(CopyField {
                    field: name.to_string(),
                    local,
                    remote,
                    local_changed: differs(&row.local, &here, field),
                    remote_changed: differs(&row.hash, &there, field),
                    push,
                })
            })
            .collect()
    }

    /// Move the named fields. The user picked each one beside its two values and the owner of the
    /// item, and that is the confirmation, as long as `owners` still have it. A pushed field must
    /// have the value of `revision` still. A field that fails stays as it was, and the others go on.
    pub fn copy_move(
        &self,
        ask: TaskSrcQueryId,
        task: TaskId,
        push: Vec<String>,
        pull: Vec<String>,
        owners: Option<Owners>,
        revision: Option<Revision>,
    ) -> Result<(), Refusal> {
        let (row, record, side) = self.linked(task)?;
        let mut notes = Vec::new();
        let mut moved = Vec::new();
        let mut item = side.open(&row.item)?;
        // The writes here change the item, and those changes are not a surprise.
        let before = item.clone();
        let local = self.local(&[]);
        for name in &push {
            let field = FIELDS.iter().find(|(wire, _)| wire == name);
            let write = field
                .filter(|_| row.way == Way::Copy && !pull.contains(name))
                .and_then(|(_, field)| write_of(&side.binding, &record, field));
            let (Some((_, field)), Some(write)) = (field, write) else {
                notes.push(Note::failed(format!("The {name} cannot be pushed.")));
                continue;
            };
            let answer = side
                .same(&write, revision.as_ref(), &before)
                .and_then(|()| side.write(&local, &item, &write, owners.as_ref()));
            match answer {
                Ok(after) => {
                    item = after;
                    moved.push(*field);
                    notes.push(Note::ok(format!("Pushed the {name}.")));
                }
                Err(why) => notes.push(Note::failed(format!("The {name} was not pushed: {why}"))),
            }
        }
        for name in &pull {
            let Some((_, field)) = FIELDS.iter().find(|(wire, _)| wire == name) else {
                notes.push(Note::failed(format!("The {name} cannot be pulled.")));
                continue;
            };
            match self.pull_field(&side.binding, task, &item, field) {
                Ok(()) => {
                    moved.push(*field);
                    notes.push(Note::ok(format!("Pulled the {name}.")));
                }
                Err(why) => notes.push(Note::failed(format!("The {name} was not pulled: {why}"))),
            }
        }
        self.settle(&row, &side.binding, &item, &moved)?;
        self.done(ask, notes, None, Some(task), None);
        Ok(())
    }

    fn pull_field(
        &self,
        binding: &Binding,
        task: TaskId,
        item: &RemoteItem,
        field: &str,
    ) -> Result<(), String> {
        let project = self.project;
        match field {
            FIELD_TITLE => {
                self.work(|work| work.update(project, task, Some(item.title.clone()), None, None));
            }
            FIELD_BODY => {
                self.work(|work| work.update(project, task, None, Some(item.body.clone()), None));
            }
            FIELD_LANE => {
                let status = binding
                    .status_of(&item.lane)
                    .ok_or("No column stands for the state of the item.")?;
                self.work(|work| work.move_task(project, task, status, None));
            }
            FIELD_LABELS => {
                let held = self.task(task).map(|held| held.labels).unwrap_or_default();
                let labels = item
                    .labels
                    .iter()
                    .map(|name| {
                        held.iter()
                            .find(|label| label.name == *name)
                            .cloned()
                            .unwrap_or_else(|| kubiq_proto::work::Label {
                                name: name.clone(),
                                colour: 0,
                            })
                    })
                    .collect();
                self.work(|work| {
                    work.set_field(
                        project,
                        task,
                        kubiq_proto::messages::TaskField::Labels(labels),
                    )
                });
            }
            _ => return Err("It has no place in a task.".into()),
        }
        Ok(())
    }

    /// Write the row after a move: the two sides agree on the moved fields, and every other field
    /// keeps what was held, so a change to it still shows.
    fn settle(
        &self,
        row: &TaskLink,
        binding: &Binding,
        item: &RemoteItem,
        moved: &[&str],
    ) -> Result<(), Refusal> {
        let Some(record) = self.task(row.task) else {
            return Ok(());
        };
        let (here, there) = (local_hashes(&record), hashes(binding, item));
        self.change_link(row, |row| {
            for field in moved {
                for (held, now) in [(&mut row.local, &here), (&mut row.hash, &there)] {
                    if let Some(value) = now.get(*field) {
                        held.insert(field.to_string(), value.clone());
                    }
                }
            }
            row.drift
                .retain(|held| !moved.contains(&held.field.as_str()));
            row.revision = item.revision.clone();
            row.synced_at = Utc::now();
            if row.drift.is_empty() && row.state != LinkState::Parked {
                row.state = LinkState::Linked;
            }
            row.changed = row.way == Way::LocalSteps
                && [FIELD_TITLE, FIELD_BODY]
                    .iter()
                    .any(|field| differs(&row.hash, &there, field));
        })
    }

    /// The user read the changes and keeps the plan. The item as it is now is the new start.
    pub fn keep_plan(&self, ask: TaskSrcQueryId, task: TaskId) -> Result<(), Refusal> {
        let (row, _, side) = self.linked(task)?;
        let item = side.open(&row.item)?;
        self.change_link(&row, |row| {
            row.hash = hashes(&side.binding, &item);
            row.revision = item.revision.clone();
            row.changed = false;
        })?;
        self.done(
            ask,
            vec![Note::ok("The plan stays.")],
            None,
            Some(task),
            None,
        );
        Ok(())
    }

    pub fn publish_task(
        &self,
        ask: TaskSrcQueryId,
        task: TaskId,
        provider: BindingId,
    ) -> Result<(), Refusal> {
        let _busy = self.busy(format!("task {task}"));
        let record = self
            .task(task)
            .ok_or_else(|| Refusal::Missing("This task is gone.".into()))?;
        let file = self.file();
        if file
            .link(task)
            .is_some_and(|row| row.state != LinkState::Unlinked)
        {
            return Err(Refusal::Other("This task has a work item already.".into()));
        }
        let side = self.side_of(provider)?;
        let new = NewItem {
            title: record.title.clone(),
            body: record.description.clone(),
            values: side.binding.setup.new_values.clone(),
            ..NewItem::default()
        };
        let item = self.publish(&side, &record, new)?;
        let name = item.key.clone().unwrap_or_else(|| item.id.to_string());
        // The link comes first. Without it, a second try makes a second item.
        self.put_link(link_row(&side.binding, &record, &item, Way::Copy))
            .map_err(|why| Refusal::Other(format!("{name} is made, and has no link: {why}")))?;
        self.name_task(task, &item);
        self.changed(ask, &side, &self.local(&[]), &item);
        self.done(
            ask,
            vec![Note::ok(format!("Made {name}."))],
            None,
            Some(task),
            None,
        );
        Ok(())
    }

    /// Ask for the item of a task, one time, as for the child item of a step. When nobody knows
    /// what came of the first time, only an item with the same title and text is taken.
    fn publish(
        &self,
        side: &Side,
        record: &TaskRecord,
        new: NewItem,
    ) -> Result<RemoteItem, Refusal> {
        if self.tried(record.id) {
            let query = ItemQuery {
                text: record.title.trim().to_string(),
                cycle: CycleFilter::Any,
                ..ItemQuery::default()
            };
            let file = self.file();
            let same = |one: &str, other: &str| one.split_whitespace().eq(other.split_whitespace());
            for found in side.page(&query, None)?.items {
                let linked =
                    |row: &TaskLink| row.binding == side.binding.id && row.item == found.id;
                if !same(&found.title, &record.title) || file.links.iter().any(linked) {
                    continue;
                }
                let item = side.open(&found.id)?;
                if same(&item.body, &record.description) {
                    return Ok(item);
                }
            }
            return Err(Refusal::Conflict(
                "Kubiq asked for this item before, and it does not know whether it was made. It \
                 does not ask again. Look at the project provider. When the item is there, copy it \
                 to Kubiq. When it is not there, publish a new task."
                    .into(),
            ));
        }
        // A provider that does not answer at all gets no call that needs a mark.
        side.run(None, |at| at.provider.whoami(&at.who))?;
        self.once(side, record.id, || side.make(&self.local(&[]), new, None))
    }

    /// Write the key and the address of an item on its task.
    pub fn name_task(&self, task: TaskId, item: &RemoteItem) {
        use kubiq_proto::messages::TaskField;
        let project = self.project;
        self.work(|work| {
            let mut replies = work.set_field(project, task, TaskField::Key(item.key.clone()));
            replies.extend(work.set_field(project, task, TaskField::Link(Some(item.url.clone()))));
            replies
        });
    }
}

/// The write that puts one field of a task at the provider.
fn write_of(binding: &Binding, record: &TaskRecord, field: &str) -> Option<ItemWrite> {
    Some(match field {
        FIELD_TITLE => ItemWrite::Title(record.title.clone()),
        FIELD_BODY => ItemWrite::Body(record.description.clone()),
        FIELD_LABELS => {
            ItemWrite::Labels(record.labels.iter().map(|one| one.name.clone()).collect())
        }
        FIELD_LANE => ItemWrite::State(binding.lane_of(record.status)?.to_string()),
        _ => return None,
    })
}

pub(super) fn unsaved() -> Refusal {
    Refusal::Other("The file of the project providers could not be written.".into())
}
