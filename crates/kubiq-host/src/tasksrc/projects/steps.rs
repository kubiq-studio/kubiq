//! The steps of a mission as child items, for a project whose setting is
//! [`StepsPolicy::Upstream`].
//!
//! The coordinator says that something in a mission changed, and this module compares. A step
//! without a link gets a child item once the breakdown is approved. A child that has the title of
//! the step already is that child: it was the first draft of the step, or it was made by a call
//! whose answer was lost. A step that is done closes its child. So the work can run any number of
//! times.
//!
//! A refusal is a comment on the mission. The mission goes on.

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::TaskField;
use kubiq_proto::providers::{
    ItemRef, ItemShort, ItemWrite, ProvidersEvent, Refusal, Steps, StepsPolicy, Way,
};
use kubiq_proto::tasksrc::{LinkState, RemoteItem, Revision, TaskLink};
use kubiq_proto::work::{CommentAuthor, Status, TaskRecord};

use super::{Call, Projects, Side, Sinks, spawn};
use crate::tasksrc::outbound::local_hashes;
use crate::tasksrc::sync::FIELD_LANE;

/// Whether the same call can work later with nothing changed by a person.
fn passes(why: &Refusal) -> bool {
    matches!(
        why,
        Refusal::Unreachable(_) | Refusal::Slow { .. } | Refusal::Conflict(_) | Refusal::Auth(_)
    )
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
        let (_, tasks) = self.shared.work.lock().tasks(self.project);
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
            .filter(|task| task.status == Status::Done)
            .filter(|task| {
                file.link(task.id).is_none_or(|row| {
                    row.way == Way::Live
                        && row.local.get(FIELD_LANE) != local_hashes(task).get(FIELD_LANE)
                })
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
        for task in new {
            if let Err(why) = self.child(&side, &mut item, task) {
                let what = format!("The step \"{}\" has no child item: {why}", task.title);
                self.refused_step(mission, task.id, &why, &what);
            }
        }
        for id in over {
            if let Err(why) = self.close_child(&side, &mut item, id) {
                let title = self.task(id).map(|task| task.title).unwrap_or_default();
                let what = format!("The child item of \"{title}\" stays open: {why}");
                self.refused_step(mission, id, &why, &what);
            }
        }
        self.tell_all(ProvidersEvent::ItemChanged {
            item: Box::new(side.view(&self.local(&[]), &item)),
        });
    }

    /// Give a step its child item: the one that is there with its title, or a new one.
    fn child(&self, side: &Side, item: &mut RemoteItem, task: &TaskRecord) -> Result<(), Refusal> {
        let title = task.title.trim();
        if self.free_child(side, item, title).is_none() {
            let write = ItemWrite::CreateStep {
                title: title.to_string(),
            };
            // Not confirmed: nobody is there to answer.
            *item = side.write(&self.local(&[]), item, &write, false)?;
        }
        let child = self.free_child(side, item, title).ok_or_else(|| {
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

    /// A child item with this title that no task stands for.
    fn free_child(&self, side: &Side, item: &RemoteItem, title: &str) -> Option<ItemShort> {
        let file = self.file();
        item.facts
            .steps
            .iter()
            .find(|step| {
                step.check.is_none()
                    && step.title.trim().eq_ignore_ascii_case(title)
                    && !file
                        .links
                        .iter()
                        .any(|row| row.binding == side.binding.id && row.item == step.id)
            })
            .cloned()
    }

    fn close_child(&self, side: &Side, item: &mut RemoteItem, task: TaskId) -> Result<(), Refusal> {
        // No link is a child that was not made now. That was said already.
        let (Some(mut row), Some(record)) = (self.file().link(task).cloned(), self.task(task))
        else {
            return Ok(());
        };
        let step = item.facts.steps.iter().find(|step| step.id == row.item);
        if let Some(step) = step.filter(|step| !step.category.closed()).cloned() {
            let write = ItemWrite::Step { step, done: true };
            *item = side.write(&self.local(&[]), item, &write, false)?;
        }
        row.local = local_hashes(&record);
        row.synced_at = chrono::Utc::now();
        self.put_link(row)
    }

    fn refused_step(&self, mission: TaskId, step: TaskId, why: &Refusal, what: &str) {
        if !passes(why) {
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
