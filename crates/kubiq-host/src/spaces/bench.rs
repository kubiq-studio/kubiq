//! Kubiq for the spaces of one window: [`Workbench`] over the stores of the host.
//!
//! It decides nothing. `kubiq_spaces::workbench` checks each call and each event before it comes
//! here, and cuts what goes back. This file turns the records of Kubiq into the records of the API.
//! An account, a path and a thread of an agent stop here.

use std::sync::Arc;

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::ProjectSnapshot;
use kubiq_proto::spaces::Look;
use kubiq_proto::work::{self, TaskRecord, WorkAgent};
use kubiq_spaces::workbench::{
    Activity, Agent, Change, Priority, Project, Status, Task, Wakes, Work, Workbench,
};
use parking_lot::Mutex;

use super::{Shared, SpacesAsk};
use crate::reply::Reply;

pub struct Bench {
    shared: Arc<Shared>,
    /// What the window shows. Only the window reads the activity out of a conversation.
    look: Mutex<Look>,
    wakes: Wakes,
}

impl Bench {
    pub fn new(shared: Arc<Shared>) -> Arc<Bench> {
        Arc::new(Bench {
            shared,
            look: Mutex::default(),
            wakes: Wakes::default(),
        })
    }

    pub fn look(&self, now: Look) {
        let mut look = self.look.lock();
        if *look != now {
            *look = now;
            drop(look);
            self.wakes.all();
        }
    }

    pub fn seen(&self) -> Look {
        self.look.lock().clone()
    }

    fn owner(&self, project: &str) -> Result<ProjectId, String> {
        let project = id(project)?;
        let place = self.shared.place(project, None);
        Ok(place.ok_or("this is no project")?.owner)
    }

    fn tasks(&self, project: ProjectId) -> Vec<TaskRecord> {
        self.shared.work.work.lock().tasks(project).1
    }
}

fn id<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| "this is no id".to_string())
}

impl Workbench for Bench {
    fn current(&self) -> Option<String> {
        self.look.lock().project.map(|id| id.to_string())
    }

    fn projects(&self) -> Result<Vec<Project>, String> {
        let all = self.shared.ask(SpacesAsk::Projects)?;
        Ok(all.iter().map(project).collect())
    }

    fn work(&self, project: &str) -> Result<Work, String> {
        let owner = self.owner(project)?;
        let agents = self.shared.work.work.lock().agents(owner).1;
        let tasks = self.tasks(owner);
        let look = self.look.lock();
        let agents = agents.iter().map(|record| {
            let mut out = agent(record);
            if let Some(seen) = look.agents.iter().find(|a| a.id == record.id) {
                out.activity = activity(seen.activity);
                out.model.clone_from(&seen.model);
                out.context_percent = seen.context_percent.min(100);
            }
            out
        });
        Ok(Work {
            agents: agents.collect(),
            tasks: tasks.iter().map(|t| task(t, &tasks)).collect(),
        })
    }

    fn change(&self, project: &str, change: &Change) -> Result<Task, String> {
        let project = self.owner(project)?;
        // The column of a mission is its phase, and only the controls of the mission move that.
        if let Change::Move { task, .. } = change
            && self.shared.missions.lock().is_mission(project, id(task)?)
        {
            return Err("The task is a mission, and a mission moves by its own controls.".into());
        }
        let wanted: Option<TaskId> = match change {
            Change::Create { .. } => None,
            Change::Move { task, .. }
            | Change::SetTitle { task, .. }
            | Change::Comment { task, .. } => Some(id(task)?),
        };
        let said = crate::mcp::mutate(&self.shared.work, |board| match change.clone() {
            Change::Create { title } => board.create(project, title, None),
            Change::Move { status, .. } => match wanted {
                Some(task) => board.move_task(project, task, status_of(status), None),
                None => Vec::<Reply>::new(),
            },
            Change::SetTitle { title, .. } => match wanted {
                Some(task) => board.update(project, task, Some(title), None, None),
                None => Vec::new(),
            },
            Change::Comment { by, text, .. } => match wanted {
                Some(task) => board.add_window_comment(project, task, Some(by), text),
                None => Vec::new(),
            },
        })?;
        self.wakes.all();
        let made = said.iter().find_map(|m| match m {
            Message::TaskCreated { task, .. } => Some(task.id),
            _ => None,
        });
        if let Change::Move { .. } = change
            && let Some(task) = wanted
        {
            // A mission may wait for this task.
            self.shared.work.schedule(project, task);
        }
        // The answer is the record as it is now, also when the change changed nothing.
        let all = self.tasks(project);
        let record = all.iter().find(|t| Some(t.id) == made.or(wanted));
        record
            .map(|t| task(t, &all))
            .ok_or_else(|| "The task is not there any more.".into())
    }

    fn wake(&self, wake: flume::Sender<()>) {
        self.wakes.add(wake);
    }
}

// ── from the records of Kubiq to the records of the API ─────────────

fn project(p: &ProjectSnapshot) -> Project {
    Project {
        id: p.record.id.to_string(),
        name: p.record.name.clone(),
        healthy: p.health.is_ok(),
        open_panes: p.open_panes as u32,
    }
}

fn task(t: &TaskRecord, all: &[TaskRecord]) -> Task {
    Task {
        id: t.id.to_string(),
        title: t.title.clone(),
        status: match t.status {
            work::Status::Backlog => Status::Backlog,
            work::Status::Ready => Status::Ready,
            work::Status::Blocked => Status::Blocked,
            work::Status::InProgress => Status::InProgress,
            work::Status::InReview => Status::InReview,
            work::Status::Done => Status::Done,
            work::Status::Abandoned => Status::Abandoned,
        },
        priority: match t.priority {
            work::Priority::Low => Priority::Low,
            work::Priority::Normal => Priority::Normal,
            work::Priority::High => Priority::High,
        },
        labels: t.labels.iter().map(|l| l.name.clone()).collect(),
        parent: t.parent.map(|id| id.to_string()),
        waits_on: t.waiting_on(all).iter().map(|id| id.to_string()).collect(),
    }
}

fn status_of(status: Status) -> work::Status {
    match status {
        Status::Backlog => work::Status::Backlog,
        Status::Ready => work::Status::Ready,
        Status::Blocked => work::Status::Blocked,
        Status::InProgress => work::Status::InProgress,
        Status::InReview => work::Status::InReview,
        Status::Done => work::Status::Done,
        Status::Abandoned => work::Status::Abandoned,
    }
}

fn activity(activity: work::Activity) -> Activity {
    match activity {
        work::Activity::Thinking => Activity::Thinking,
        work::Activity::Writing => Activity::Writing,
        work::Activity::Tools => Activity::Tools,
        work::Activity::NeedsYou => Activity::NeedsYou,
        work::Activity::Ended => Activity::Ended,
        work::Activity::Failed => Activity::Failed,
    }
}

fn agent(a: &WorkAgent) -> Agent {
    Agent {
        id: a.id.to_string(),
        name: a.name.clone(),
        title: a.title.clone(),
        activity: activity(a.activity),
        harness: a.harness.clone(),
        model: a.model.clone(),
        branch: a.branch.clone(),
        task: a.task.map(|id| id.to_string()),
        parent: a.parent.map(|id| id.to_string()),
        context_percent: a.context_pct.min(100),
    }
}
