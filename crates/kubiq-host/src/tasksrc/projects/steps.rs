//! The steps of a mission as child items, for a project whose setting is
//! [`StepsPolicy::Upstream`].
//!
//! The coordinator says that something in a mission changed, and this module compares. A step
//! without a link gets a child item once the breakdown is approved. A child that has the title of
//! the step already is that child: it was the first draft of the step, or it was made by a call
//! whose answer was lost. A step that is done closes its child. So the work can run any number of
//! times.
//!
//! A child is asked for once. The step is marked as [`Tried`] before the call, and the mark stays
//! when nobody knows what came of it. Such a step only gets a child that is there.
//!
//! When the provider does not answer or asks to wait, the other steps wait for the next change.
//!
//! A refusal is a comment on the mission. The mission goes on.

use std::sync::atomic::Ordering;

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::TaskField;
use kubiq_proto::providers::{
    ItemRef, ItemShort, ItemWrite, ProvidersEvent, Refusal, Steps, StepsPolicy, Way,
};
use kubiq_proto::tasksrc::{LinkState, RemoteItem, Revision, TaskLink};
use kubiq_proto::work::{CommentAuthor, Status, TaskRecord};

use super::{Call, Projects, Side, Sinks, spawn};
use crate::tasksrc::outbound::local_hashes;
use crate::tasksrc::store::Tried;
use crate::tasksrc::sync::FIELD_LANE;

/// Whether the same call can work later with nothing changed by a person.
fn passes(why: &Refusal) -> bool {
    matches!(
        why,
        Refusal::Unreachable(_) | Refusal::Slow { .. } | Refusal::Conflict(_) | Refusal::Auth(_)
    )
}

/// Whether the provider takes no call now, so the next one fails too.
fn halts(why: &Refusal) -> bool {
    matches!(why, Refusal::Unreachable(_) | Refusal::Slow { .. })
}

/// Whether a refused call for a new child surely made none. After any other refusal the child can
/// be there, or be there without its parent.
fn made_none(why: &Refusal) -> bool {
    !matches!(why, Refusal::Unreachable(_) | Refusal::Other(_))
}

/// Refuse when the provider says that there are more children than it showed. It is asked for a
/// child that is not in the list: that one can be there, and it would be made again.
fn children_read(item: &RemoteItem) -> Result<(), Refusal> {
    let facts = &item.facts;
    if (facts.steps.len() as u32) < facts.steps_total {
        return Err(Refusal::Unreachable(
            "The project provider did not show all the child items of this item.".into(),
        ));
    }
    Ok(())
}

impl Projects {
    /// Something in a mission changed. This only starts a thread, and one for each mission.
    pub fn mission_changed(&self, project: ProjectId, mission: TaskId, sinks: Sinks) {
        if !self.0.dirs.data(project).tasksrc().is_file()
            || !self.0.memory.lock().steps.insert((project, mission))
        {
            return;
        }
        let call = self.call(project, sinks);
        spawn("providers-steps", move || {
            call.turn.wait();
            let at = call.file().link(mission).map(|row| ItemRef {
                provider: row.binding,
                item: row.item.clone(),
            });
            let _busy = at.map(|at| call.busy(super::item_name(&at)));
            // A change from here on is for the next time.
            call.shared.memory.lock().steps.remove(&(project, mission));
            call.steps(mission);
        });
    }
}

impl Call {
    /// Make the missing children of a mission, and close the ones whose step is done. The caller
    /// holds the item.
    pub fn steps(&self, mission: TaskId) {
        let file = self.file();
        if file.work.steps != StepsPolicy::Upstream {
            return;
        }
        let Some(row) = file.link(mission).filter(|row| row.way == Way::LocalSteps) else {
            return;
        };
        let (_, mut tasks) = self.shared.work.lock().tasks(self.project);
        // The oldest first. The list itself changes when a step moves, and a pass that stops at the
        // first step must stop at the same one each time.
        tasks.sort_by_key(|task| task.id);
        // Before that the steps are a draft, and the planner still changes them.
        let approved = tasks.iter().any(|task| {
            task.id == mission
                && matches!(
                    task.status,
                    Status::InProgress | Status::Blocked | Status::InReview | Status::Done
                )
        });
        if !approved {
            return;
        }
        let refused = self.shared.memory.lock().steps_refused.clone();
        let steps = || {
            tasks
                .iter()
                .filter(|task| task.parent == Some(mission) && !refused.contains(&task.id))
                // A review is work on another step, and only Kubiq has it.
                .filter(|task| task.review_of.is_none())
        };
        let new: Vec<&TaskRecord> = steps()
            .filter(|task| task.status != Status::Abandoned && file.link(task.id).is_none())
            .collect();
        let over: Vec<TaskId> = steps()
            .filter(|task| matches!(task.status, Status::Done | Status::Abandoned))
            .filter(|task| match file.link(task.id) {
                Some(row) => {
                    row.way == Way::Live
                        && row.local.get(FIELD_LANE) != local_hashes(task).get(FIELD_LANE)
                }
                None => task.status == Status::Done,
            })
            .map(|task| task.id)
            .collect();
        if new.is_empty() && over.is_empty() {
            return;
        }
        let opened = self.side_of(row.binding).and_then(|side| {
            if side.provider.traits().steps != Steps::Items {
                return Err(Refusal::Other(
                    "This project provider has no items below an item. The steps stay in Kubiq."
                        .into(),
                ));
            }
            let item = side.open(&row.item)?;
            Ok((side, item))
        });
        let (side, mut item) = match opened {
            Ok(opened) => opened,
            Err(why) => return self.say(mission, &why.to_string()),
        };
        let mut halted = false;
        for task in new {
            if let Err(why) = self.child(&side, &mut item, task) {
                let what = format!("The step \"{}\" has no child item: {why}", task.title);
                self.refused_step(mission, task.id, &why, &what);
                halted = halts(&why);
                if halted {
                    break;
                }
            }
        }
        for id in over {
            if halted {
                break;
            }
            if let Err(why) = self.close_child(&side, &mut item, mission, id) {
                let title = self.task(id).map(|task| task.title).unwrap_or_default();
                let what = format!("The child item of \"{title}\" stays open: {why}");
                self.refused_step(mission, id, &why, &what);
                halted = halts(&why);
            }
        }
        self.tell_all(ProvidersEvent::ItemChanged {
            item: Box::new(side.view(&self.local(&[]), &item)),
        });
    }

    /// Give a step its child item: the one that is there with its title, or a new one.
    fn child(&self, side: &Side, item: &mut RemoteItem, task: &TaskRecord) -> Result<(), Refusal> {
        if self.free_child(side, item, task).is_none() {
            children_read(item)?;
            self.make_child(side, item, task)?;
        }
        let child = self.free_child(side, item, task).ok_or_else(|| {
            Refusal::Unreachable("It is made, and it was not read again.".to_string())
        })?;
        // The column is left out, so a step that is done already still closes its child.
        let mut local = local_hashes(task);
        local.remove(FIELD_LANE);
        self.put_link(TaskLink {
            binding: side.binding.id,
            task: task.id,
            item: child.id.clone(),
            container: side.binding.container.clone(),
            revision: Revision::new(""),
            hash: Default::default(),
            local,
            drift: Vec::new(),
            synced_at: chrono::Utc::now(),
            state: LinkState::Linked,
            way: Way::Live,
            changed: false,
        })?;
        self.work(|work| {
            let (project, link) = (self.project, Some(child.url.clone()));
            let mut replies = work.set_field(project, task.id, TaskField::Key(child.key.clone()));
            replies.extend(work.set_field(project, task.id, TaskField::Link(link)));
            replies
        });
        Ok(())
    }

    /// Ask for a new child item, one time.
    fn make_child(
        &self,
        side: &Side,
        item: &mut RemoteItem,
        task: &TaskRecord,
    ) -> Result<(), Refusal> {
        if self.tried(task.id) {
            return Err(Refusal::Conflict(
                "Kubiq asked for it before, and it does not know whether it was made. It does not \
                 ask again. Add a child item with this title at the project provider, and Kubiq \
                 links it."
                    .into(),
            ));
        }
        let write = ItemWrite::CreateStep {
            title: task.title.trim().to_string(),
        };
        // Not confirmed: nobody is there to answer.
        *item = self.once(side, task.id, || {
            side.write(&self.local(&[]), item, &write, None)
        })?;
        Ok(())
    }

    /// Make a call for a new item of a task, with a mark in the file before it. The mark goes when
    /// nothing was sent, when the call surely made nothing, and when the task gets its link.
    pub fn once(
        &self,
        side: &Side,
        task: TaskId,
        call: impl FnOnce() -> Result<RemoteItem, Refusal>,
    ) -> Result<RemoteItem, Refusal> {
        let mark = Tried {
            binding: side.binding.id,
            task,
        };
        self.edit(|file| file.tried.push(mark.clone()))
            .ok_or_else(super::copies::unsaved)?;
        side.sent.store(false, Ordering::Relaxed);
        call().inspect_err(|why| {
            if made_none(why) || !side.sent.load(Ordering::Relaxed) {
                self.edit(|file| file.tried.retain(|held| *held != mark));
            }
        })
    }

    pub fn tried(&self, task: TaskId) -> bool {
        self.file().tried.iter().any(|held| held.task == task)
    }

    /// A child item with the title of a step that no task stands for. One that is closed is old
    /// work, unless the step is done too.
    fn free_child(&self, side: &Side, item: &RemoteItem, task: &TaskRecord) -> Option<ItemShort> {
        let file = self.file();
        item.facts
            .steps
            .iter()
            .find(|step| {
                step.check.is_none()
                    && step.title.trim().eq_ignore_ascii_case(task.title.trim())
                    && (task.status == Status::Done || !step.category.closed())
                    && !file
                        .links
                        .iter()
                        .any(|row| row.binding == side.binding.id && row.item == step.id)
            })
            .cloned()
    }

    /// Close the child of a step that is done. The child of an abandoned step stays: only a person
    /// knows whether somebody else still wants it, so the mission says that it is open.
    fn close_child(
        &self,
        side: &Side,
        item: &mut RemoteItem,
        mission: TaskId,
        task: TaskId,
    ) -> Result<(), Refusal> {
        // No link is a child that was not made now. That was said already.
        let (Some(row), Some(record)) = (self.file().link(task).cloned(), self.task(task)) else {
            return Ok(());
        };
        let step = item.facts.steps.iter().find(|step| step.id == row.item);
        if step.is_none() {
            children_read(item)?;
        }
        if let Some(step) = step.filter(|step| !step.category.closed()).cloned() {
            if record.status == Status::Abandoned {
                let (key, title) = (named(&step), &record.title);
                self.say(
                    mission,
                    &format!(
                        "The step \"{title}\" is abandoned, and its child item {key} is open."
                    ),
                );
            } else {
                let write = ItemWrite::Step { step, done: true };
                *item = side.write(&self.local(&[]), item, &write, None)?;
            }
        }
        self.change_link(&row, |row| {
            row.local = local_hashes(&record);
            row.synced_at = chrono::Utc::now();
        })
    }

    /// The child items of a mission that are still open, by their numbers. One that the provider
    /// did not show counts, unless its step was closed before.
    pub fn open_children(&self, mission: TaskId, item: &RemoteItem) -> Vec<String> {
        let file = self.file();
        let (_, tasks) = self.shared.work.lock().tasks(self.project);
        let hidden = children_read(item).is_err();
        file.links
            .iter()
            .filter(|row| row.way == Way::Live)
            .filter_map(|row| {
                let task = tasks
                    .iter()
                    .find(|task| task.id == row.task && task.parent == Some(mission))?;
                match item.facts.steps.iter().find(|step| step.id == row.item) {
                    Some(step) => (!step.category.closed()).then(|| named(step)),
                    None => {
                        let closed = task.status == Status::Done
                            && row.local.get(FIELD_LANE) == local_hashes(task).get(FIELD_LANE);
                        (hidden && !closed).then(|| row.item.to_string())
                    }
                }
            })
            .collect()
    }

    fn refused_step(&self, mission: TaskId, step: TaskId, why: &Refusal, what: &str) {
        // A step that is marked makes nothing, so it can look for its child again.
        if !passes(why) && !self.tried(step) {
            self.shared.memory.lock().steps_refused.insert(step);
        }
        self.say(mission, what);
    }

    /// Write a line on a mission, once.
    fn say(&self, mission: TaskId, text: &str) {
        let text = format!("Project provider: {text}");
        let said = self
            .task(mission)
            .is_none_or(|task| task.comments.iter().any(|one| one.text == text));
        if !said {
            self.work(|work| work.add_comment(self.project, mission, CommentAuthor::Agent, text));
        }
    }
}

/// What a person calls a child item.
fn named(step: &ItemShort) -> String {
    step.key.clone().unwrap_or_else(|| step.id.to_string())
}
