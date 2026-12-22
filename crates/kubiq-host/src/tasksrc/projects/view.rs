//! An item as the interface draws it, a write to it, and the state of this project around it.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Instant;

use kubiq_proto::ids::{BindingId, TaskSrcQueryId};
use kubiq_proto::providers::{
    Action, Category, Depth, Description, ItemLink, ItemQuery, ItemRef, ItemShort, ItemView,
    ItemWrite, NewItem, Person, ProvidersEvent, PullState, Refusal, Right, Role, StateOption,
    StateView, States, Traits, Way,
};
use kubiq_proto::tasksrc::{RemoteComment, RemoteItem, RemoteItemId};

use super::local::{self, Local, Open};
use super::memory::{OpenPulls, PULLS_FOR};
use super::{Call, Side, asks};
use crate::git::worktree::head_branch;
use crate::mcp::WorkspaceAsk;
use crate::tasksrc::rights::{self, mark_me};
use crate::tasksrc::{Halfway, Unread, fill_standard};

/// The query that a provider is asked.
///
/// At an open-or-closed tracker every open item is *Proposed*, and the host derives *Active* and
/// *Review* from the work on it. So a question for one of the three asks for all three, and the
/// rows are filtered after.
pub fn widened(traits: &Traits, labelled: bool, query: &ItemQuery) -> ItemQuery {
    let mut query = query.clone();
    if traits.states == States::OpenClosed
        && !labelled
        && query.categories.iter().any(|one| !one.closed())
    {
        for category in Category::ALL {
            if !category.closed() && !query.categories.contains(&category) {
                query.categories.push(category);
            }
        }
    }
    query
}

impl Side<'_> {
    pub fn at(&self, id: &RemoteItemId) -> ItemRef {
        ItemRef {
            provider: self.binding.id,
            item: id.clone(),
        }
    }

    /// One item with everything, read now.
    pub fn open(&self, id: &RemoteItemId) -> Result<RemoteItem, Refusal> {
        let me = self.me()?;
        let mut item = self.run(None, |at| at.provider.open(&at.who, &at.binding, id))?;
        mark_me(&mut item, &me);
        self.saw(&item);
        Ok(item)
    }

    /// One item for a verb that writes to it, read now, and whether the answer that the user gave
    /// in the dialog still holds. It does not when the item belongs to somebody else since the
    /// user saw it.
    pub fn open_to_write(&self, id: &RemoteItemId) -> Result<(RemoteItem, bool), Refusal> {
        let before = self
            .call
            .shared
            .memory
            .lock()
            .seen
            .get(&self.at(id))
            .map(rights::others);
        let item = self.open(id)?;
        let confirmed = before.is_some_and(|before| before == rights::others(&item));
        Ok((item, confirmed))
    }

    /// The item as the user saw it last. What a write expects.
    pub fn seen(&self, id: &RemoteItemId) -> Result<RemoteItem, Refusal> {
        let held = self
            .call
            .shared
            .memory
            .lock()
            .seen
            .get(&self.at(id))
            .cloned();
        match held {
            Some(item) => Ok(item),
            None => self.open(id),
        }
    }

    /// Remember an item that was read, and mark its mission when the item is not the one that the
    /// plan was made for.
    pub fn saw(&self, item: &RemoteItem) {
        self.call.shared.memory.lock().see(self.at(&item.id), item);
        self.call.note_change(&self.binding, item);
    }

    /// The description, or `None` when the provider did not answer. It is asked once for each
    /// question, so a list with a hundred rows does not ask a hundred times.
    fn described(&self) -> Option<&Description> {
        self.description
            .get_or_init(|| self.describe().ok())
            .as_ref()
    }

    pub fn rights(&self, local: &Local, item: &RemoteItem) -> kubiq_proto::providers::Rights {
        rights::of_item(
            &self.binding,
            &self.provider.traits(),
            self.described(),
            &self.denied(),
            &local.open_pull,
            item,
        )
    }

    /// An item of a list.
    pub fn view(&self, local: &Local, item: &RemoteItem) -> ItemView {
        let mut item = item.clone();
        let description = self.described();
        fill_standard(
            &mut item,
            &self.binding,
            description.map_or(&[], |held| held.fields.as_slice()),
        );
        let setup = &self.binding.setup;
        let kind = item.kind_hint.clone().unwrap_or_default();
        let suggested = description
            .and_then(|held| held.types.iter().find(|one| one.name == kind))
            .map_or(Role::Task, |one| one.role);
        let activity = local.activity(&self.binding, &item);
        let mut state = StateView {
            id: item.lane.to_string(),
            name: if item.facts.state.is_empty() {
                item.lane.to_string()
            } else {
                item.facts.state.clone()
            },
            category: setup.category(item.lane.as_str(), item.facts.category),
            derived: None,
        };
        if self.provider.traits().states == States::OpenClosed
            && setup.state_labels.is_empty()
            && state.category == Category::Proposed
        {
            let pull = activity
                .pull
                .as_ref()
                .filter(|pull| pull.state == PullState::Open);
            if let Some(pull) = pull {
                state.category = Category::Review;
                state.derived = Some(format!("The pull request {} is open.", pull.key));
            } else if activity.workspace.is_some() {
                state.category = Category::Active;
                state.derived = Some("It has a workspace here.".into());
            }
        }
        let states = description
            .map(|held| {
                held.states
                    .iter()
                    .filter(|one| {
                        one.id == state.id || !setup.states.get(&one.id).is_some_and(|s| s.hidden)
                    })
                    .map(|one| StateOption {
                        id: one.id.clone(),
                        name: one.name.clone(),
                        category: setup.category(&one.id, one.category),
                        reachable: true,
                    })
                    .collect()
            })
            .unwrap_or_default();
        ItemView {
            provider: self.binding.id,
            role: setup.role(&kind, suggested),
            rights: self.rights(local, &item),
            state,
            states,
            activity,
            item,
        }
    }

    /// An item that was opened: also the states it can go to now.
    pub fn full_view(&self, local: &Local, item: &RemoteItem) -> ItemView {
        let mut view = self.view(local, item);
        if view.activity.way == Some(Way::LocalSteps)
            && let Some(mission) = view.activity.task
        {
            view.activity.summary = self.call.summary(mission, view.activity.pull.as_ref());
        }
        if self.provider.traits().states == States::Workflow
            && item.facts.depth == Depth::Full
            && let Ok(Some(ids)) =
                self.run(None, |at| at.provider.reachable(&at.who, &at.binding, item))
        {
            for option in &mut view.states {
                option.reachable = option.id == view.state.id || ids.contains(&option.id);
            }
        }
        view
    }

    /// Make one change, after its right was checked. `seen` is the item that the user looked at.
    pub fn write(
        &self,
        local: &Local,
        seen: &RemoteItem,
        write: &ItemWrite,
        confirmed: bool,
    ) -> Result<RemoteItem, Refusal> {
        let action = write.action();
        let rights = self.rights(local, seen);
        rights::enforce(rights.of(action), confirmed)?;
        if let ItemWrite::Field { key, .. } = write
            && self
                .described()
                .and_then(|held| held.fields.iter().find(|field| field.key == *key))
                .is_some_and(|field| !field.writable)
        {
            return Err(Refusal::Denied("This field cannot be changed here.".into()));
        }
        if let ItemWrite::Step { step, .. } = write
            && step.check.is_none()
        {
            self.step_right(local, step, confirmed)?;
        }
        // A step is an item of its own, or a tick. A refusal about it says nothing about others.
        let learns = (action != Action::Step).then_some(action);
        let me = self.me()?;
        let halfway = Cell::new(false);
        let answer = self.run(learns, |at| {
            match at
                .provider
                .write(&at.who, &at.binding, &seen.id, write, &seen.revision)
            {
                Err(error) if error.is::<Unread>() => {
                    tracing::warn!("{error}");
                    Ok(None)
                }
                answer => {
                    halfway.set(answer.as_ref().is_err_and(|error| error.is::<Halfway>()));
                    answer.map(Some)
                }
            }
        });
        if halfway.get()
            && let Ok(now) = self.open(&seen.id)
        {
            self.call.tell_all(ProvidersEvent::ItemChanged {
                item: Box::new(self.view(local, &now)),
            });
        }
        let read = answer?;
        // The change is made. Without a read after it, the answer is the last known item with the
        // change in it. Its revision is the old one, so a next write asks for a fresh read.
        let mut after = read.unwrap_or_else(|| self.applied(seen, write, &me));
        mark_me(&mut after, &me);
        self.saw(&after);
        Ok(after)
    }

    /// The right to change a step that is an item: the step can belong to another person than its
    /// parent.
    fn step_right(&self, local: &Local, step: &ItemShort, confirmed: bool) -> Result<(), Refusal> {
        let me = self.me()?;
        let ids = std::slice::from_ref(&step.id);
        let mut item = self
            .run(None, |at| at.provider.fetch(&at.who, &at.binding, ids))?
            .into_iter()
            .find(|held| held.id == step.id)
            .ok_or_else(|| Refusal::Missing("The step is not there any more.".into()))?;
        mark_me(&mut item, &me);
        rights::enforce(self.rights(local, &item).of(Action::State), confirmed)
    }

    /// An item with a change in it that the provider made and did not show.
    fn applied(&self, seen: &RemoteItem, write: &ItemWrite, me: &Person) -> RemoteItem {
        let mut item = seen.clone();
        let facts = &mut item.facts;
        let described = self.described();
        match write {
            ItemWrite::State(id) => {
                item.lane = kubiq_proto::tasksrc::RemoteLaneId::new(id.clone());
                if let Some(state) =
                    described.and_then(|held| held.states.iter().find(|one| one.id == *id))
                {
                    facts.state = state.name.clone();
                    facts.category = state.category;
                }
            }
            ItemWrite::Assign(ids) => {
                let known = |id: &String| {
                    let held = facts.people.iter();
                    held.chain(described.into_iter().flat_map(|held| &held.people))
                        .find(|one| one.id == *id)
                        .cloned()
                        .unwrap_or_else(|| Person {
                            id: id.clone(),
                            name: id.clone(),
                            me: false,
                        })
                };
                facts.people = ids.iter().map(known).collect();
            }
            ItemWrite::AssignMe => {
                if !facts.people.iter().any(|one| one.id == me.id) {
                    facts.people.push(me.clone());
                }
            }
            ItemWrite::Title(title) => item.title = title.clone(),
            ItemWrite::Body(body) => item.body = body.clone(),
            ItemWrite::Labels(labels) => item.labels = labels.clone(),
            ItemWrite::Field { key, value } => {
                facts.fields.insert(key.clone(), value.clone());
            }
            ItemWrite::Comment(text) => item.comments.push(RemoteComment {
                id: RemoteItemId::new(""),
                author: me.name.clone(),
                text: text.clone(),
                created_at: chrono::Utc::now(),
            }),
            ItemWrite::Step { step, done } => {
                for held in facts
                    .steps
                    .iter_mut()
                    .filter(|held| held.id == step.id && held.check == step.check)
                {
                    held.category = if *done {
                        Category::Done
                    } else {
                        Category::Proposed
                    };
                }
            }
            // The provider gave it an id that nobody read.
            ItemWrite::CreateStep { .. } => facts.steps_total += 1,
            ItemWrite::LinkPull { repo, number } => facts.links.push(ItemLink::Pull {
                repo: repo.clone(),
                number: *number,
            }),
        }
        item.assignees = item
            .facts
            .people
            .iter()
            .map(|one| one.name.clone())
            .collect();
        item
    }

    /// Make an item. `confirmed` is for a step below an item of another person.
    pub fn make(
        &self,
        local: &Local,
        new: NewItem,
        confirmed: bool,
    ) -> Result<RemoteItem, Refusal> {
        if new.title.trim().is_empty() {
            return Err(Refusal::Other("A new item needs a title.".into()));
        }
        let action = if new.parent.is_some() {
            Action::CreateStep
        } else {
            Action::Create
        };
        if !self.provider.traits().actions.contains(&action) {
            return Err(Refusal::Absent);
        }
        if let Some(why) = self.denied().get(&action) {
            return Err(Refusal::Denied(why.clone()));
        }
        if let Some(parent) = &new.parent {
            let parent = self.open(parent)?;
            rights::enforce(self.rights(local, &parent).of(action), confirmed)?;
        }
        let me = self.me()?;
        let mut made = self.run(Some(action), |at| {
            at.provider.make(&at.who, &at.binding, &new)
        })?;
        mark_me(&mut made, &me);
        self.saw(&made);
        Ok(made)
    }

    /// The open pull requests, read now.
    pub fn read_pulls(&self) -> Result<OpenPulls, Refusal> {
        let rows = self.forge(None, |at, forge| forge.pulls(&at.who, &at.binding))?;
        let pulls = OpenPulls {
            rows,
            here: self.here(),
            read_at: Instant::now(),
        };
        self.call
            .shared
            .memory
            .lock()
            .pulls
            .insert(self.binding.id, pulls.clone());
        Ok(pulls)
    }

    /// The repositories of this provider that the project is a checkout of.
    pub fn here(&self) -> Vec<String> {
        let Some(forge) = self.provider.forge() else {
            return Vec::new();
        };
        self.call
            .remotes()
            .iter()
            .filter_map(|(_, url)| forge.repo_of(&self.who, &self.binding, url))
            .collect()
    }
}

impl Call {
    /// Ask the coordinator, and wait for the answer.
    pub fn ask<T>(&self, ask: impl FnOnce(flume::Sender<T>) -> asks::Ask) -> Result<T, String> {
        let (answer, got) = flume::bounded(1);
        let _ = self.shared.asks.send(ask(answer));
        self.wait(got)
    }

    pub fn ask_workspaces<T>(
        &self,
        ask: impl FnOnce(flume::Sender<Result<T, String>>) -> WorkspaceAsk,
    ) -> Result<T, String> {
        let (answer, got) = flume::bounded(1);
        let _ = self.shared.workspaces.send(ask(answer));
        self.wait(got)?
    }

    fn wait<T>(&self, got: flume::Receiver<T>) -> Result<T, String> {
        // Any message wakes the run loop, which drains the questions after every event.
        self.shared
            .wake
            .say(kubiq_proto::messages::Message::Ping { nonce: 0 });
        got.recv_timeout(asks::WAIT)
            .map_err(|_| "The host did not answer in time.".to_string())
    }

    /// The project's own folder and its workspaces. `None` is a project with no folder here.
    pub fn worktrees(&self) -> Option<crate::git::worktree::Context> {
        self.ask_workspaces(|answer| WorkspaceAsk::List {
            project: self.project,
            answer,
        })
        .ok()
    }

    pub fn main(&self) -> PathBuf {
        self.main
            .get_or_init(|| self.worktrees().map(|held| held.main).unwrap_or_default())
            .clone()
    }

    pub fn remotes(&self) -> Vec<(String, String)> {
        local::remotes(&self.main())
    }

    /// What this machine knows about the work of this project. The pull requests of the `fresh`
    /// providers are read when they are old. The others are taken as they are held.
    pub fn local(&self, fresh: &[BindingId]) -> Local {
        let context = self.worktrees();
        let main = context
            .as_ref()
            .map(|held| held.main.clone())
            .unwrap_or_default();
        let workspaces = context
            .map(|held| held.records)
            .unwrap_or_default()
            .into_iter()
            .filter(|record| std::path::Path::new(&record.path).is_dir())
            .map(|mut record| {
                record.branch = head_branch(std::path::Path::new(&record.path));
                record
            })
            .collect();
        let (branches, remote_branches) = local::branches(&main);
        let file = self.file();
        let mut pulls = Vec::new();
        let mut repos = std::collections::HashSet::new();
        let mut open_pull = Right::Absent;
        for binding in file.bindings.iter().filter(|held| held.forges()) {
            let Ok(side) = self.side(binding) else {
                continue;
            };
            let traits = side.provider.traits();
            let here = side.here();
            let none = here.is_empty();
            repos.extend(here);
            if traits.actions.contains(&Action::OpenPull) && open_pull != Right::Allowed {
                open_pull = if none {
                    Right::Denied(
                        "This project is not a checkout of a repository that opens pull requests."
                            .into(),
                    )
                } else {
                    match side.denied().remove(&Action::OpenPull) {
                        Some(why) => Right::Denied(why),
                        None => Right::Allowed,
                    }
                };
            }
            let held = self.shared.memory.lock().pulls.get(&binding.id).cloned();
            let old = held
                .as_ref()
                .is_none_or(|held| held.read_at.elapsed() > PULLS_FOR);
            let open = if fresh.contains(&binding.id) && old {
                side.read_pulls().ok().or(held)
            } else {
                held
            };
            for row in open.iter().flat_map(|open| &open.rows) {
                pulls.push(Open {
                    provider: binding.id,
                    here: open
                        .as_ref()
                        .is_some_and(|open| open.here.contains(&row.repo)),
                    row: row.clone(),
                });
            }
        }
        Local {
            project: self.project,
            main_branch: head_branch(&main),
            main,
            workspaces,
            branches,
            remote_branches,
            file,
            tasks: super::ids(&self.shared.work, self.project),
            pulls,
            repos,
            open_pull,
        }
    }

    /// Say an item after a change: to the window that asked, and to every window that shows it.
    pub fn changed(&self, ask: TaskSrcQueryId, side: &Side, local: &Local, item: &RemoteItem) {
        let view = Box::new(side.full_view(local, item));
        self.tell(ProvidersEvent::Item {
            ask,
            item: view.clone(),
        });
        self.tell_all(ProvidersEvent::ItemChanged { item: view });
    }

    /// The pull requests can be at another provider than the items. A list does not wait for
    /// them: they are read after it, and the rows that they change are sent again.
    pub fn join_pulls(&self, views: &[ItemView]) {
        let forges: Vec<BindingId> = self
            .file()
            .bindings
            .iter()
            .filter(|held| held.forges())
            .map(|held| held.id)
            .collect();
        if views.is_empty() || forges.is_empty() {
            return;
        }
        let local = self.local(&forges);
        let mut side: Option<Side> = None;
        for view in views {
            if side.as_ref().map(|held| held.binding.id) != Some(view.provider) {
                side = self.side_of(view.provider).ok();
            }
            let Some(side) = &side else { continue };
            let now = side.view(&local, &view.item);
            if now != *view {
                self.tell(ProvidersEvent::ItemChanged {
                    item: Box::new(now),
                });
            }
        }
    }
}
