//! **Work on this** and the other verbs.
//!
//! A verb has a local part and a remote part. The local part comes first, and it makes only what
//! is missing, so a verb can run twice. Then each write goes on its own: one that fails does not
//! stop the next one and undoes nothing. The answer has one sentence for each part.

use std::time::{Duration, Instant};

use kubiq_proto::ids::{ProjectId, TaskId, TaskSrcQueryId};
use kubiq_proto::messages::Message;
use kubiq_proto::mission::{InitialPlan, MissionSettings, MissionWorkspace, NewMission};
use kubiq_proto::providers::{
    Action, Activity, Evidence, FinishPlan, ItemRef, ItemWrite, NewPull, Note, NotePart, Owners,
    PullRef, PullRow, PullState, Refusal, Way, WorkPlan,
};
use kubiq_proto::tasksrc::{RemoteItem, Revision};
use kubiq_proto::work::Status;
use kubiq_proto::workspace::{
    BranchDelete, BranchSpec, NewWorkspace, WorkspaceBinding, WorkspaceRefusal,
};

use super::copies::link_row;
use super::local::{self, Local, plain};
use super::pulls::Remote;
use super::{Call, Side, asks};
use crate::mcp::WorkspaceAsk;
use crate::mission::prompts;
use crate::tasksrc::rights;

/// How long **Finish** waits for the agents of the mission to stop.
const STOPPING: Duration = Duration::from_secs(10);

/// What a person says for an item: `#42`, or its id.
fn name(item: &RemoteItem) -> String {
    item.key.clone().unwrap_or_else(|| item.id.to_string())
}

/// The first draft of the plan, from the steps that the provider has. `None` without steps. The
/// planner and each worker read the plan, so the titles stand in it as data.
fn first_plan(item: &RemoteItem) -> InitialPlan {
    if item.facts.steps.is_empty() {
        return InitialPlan::None;
    }
    let steps: Vec<String> = item
        .facts
        .steps
        .iter()
        .map(|step| {
            let mark = if step.category.closed() { 'x' } else { ' ' };
            format!("- [{mark}] {}", step.title)
        })
        .collect();
    InitialPlan::Paste {
        body: format!(
            "# The steps of {}\n\n{}\n",
            name(item),
            prompts::data(&steps.join("\n"))
        ),
    }
}

impl Call {
    pub fn work_on(
        &self,
        ask: TaskSrcQueryId,
        at: &ItemRef,
        plan: WorkPlan,
    ) -> Result<(), Refusal> {
        let side = self.side_of(at.provider)?;
        let mut item = side.open(&at.item)?;
        let mut notes = Vec::new();
        let (mut workspace, mut task) = (None, None);
        if plan.way == Way::Copy {
            let (copy, made) = self.copy_of(&side, &item)?;
            task = Some(copy);
            notes.push(
                Note::ok(if made {
                    format!("Made a task from {}.", name(&item))
                } else {
                    format!("{} has a task already.", name(&item))
                })
                .about(NotePart::Mission),
            );
        } else {
            let local = self.local(&[at.provider]);
            let activity = local.activity(&side.binding, &item);
            match self.workspace_for(&side, &item, &local, &activity) {
                Ok((id, note)) => {
                    workspace = Some(id);
                    notes.push(Note::ok(note).about(NotePart::Workspace));
                }
                Err(why) => notes.push(
                    Note::failed(format!("No workspace was made: {why}"))
                        .about(NotePart::Workspace),
                ),
            }
            // A mission that is there stays, also when the item is worked on live now.
            let held = self.mission_of(&local, at);
            if let Some(mission) = held {
                task = Some(mission);
                self.bind(at, workspace, mission, &mut notes);
                notes.push(Note::ok("The mission is there already.").about(NotePart::Mission));
            } else if plan.way == Way::LocalSteps && workspace.is_none() {
                // Its agents would work in the main workspace, among the user's own changes.
                notes.push(
                    Note::failed("No mission was made, because the item has no workspace.")
                        .about(NotePart::Mission),
                );
            } else if plan.way == Way::LocalSteps {
                match self.mission_for(&side, &item, workspace, plan.skip_plan) {
                    Ok(mission) => {
                        task = Some(mission);
                        notes.push(Note::ok("Made a mission.").about(NotePart::Mission));
                    }
                    Err(why) => notes.push(
                        Note::failed(format!("No mission was made: {why}"))
                            .about(NotePart::Mission),
                    ),
                }
            }
        }
        let mut writes = Vec::new();
        if plan.assign && !item.facts.people.iter().any(|person| person.me) {
            writes.push((ItemWrite::AssignMe, "Assigned it to you.".to_string()));
        }
        if let Some(state) = plan.state.filter(|state| *state != item.lane.as_str()) {
            writes.push((ItemWrite::State(state), "Changed the state.".to_string()));
        }
        let shown = (plan.owners.as_ref(), plan.revision.as_ref());
        self.write_all(&side, &mut item, writes, shown, &mut notes);
        self.changed(ask, &side, &self.local(&[]), &item);
        self.done(ask, notes, workspace, task, None);
        Ok(())
    }

    /// The same as **Work on this** with local steps, and nothing is written to the provider.
    pub fn break_down(&self, ask: TaskSrcQueryId, at: &ItemRef) -> Result<(), Refusal> {
        self.work_on(
            ask,
            at,
            WorkPlan {
                way: Way::LocalSteps,
                ..WorkPlan::default()
            },
        )
    }

    /// Send each write. The user ticked them in a dialog that names them and the owners, so an
    /// action that asks was answered there, as long as the owners in `shown` have the item. A write
    /// replaces only a value of the revision in `shown`.
    fn write_all(
        &self,
        side: &Side,
        item: &mut RemoteItem,
        writes: Vec<(ItemWrite, String)>,
        shown: (Option<&Owners>, Option<&Revision>),
        notes: &mut Vec<Note>,
    ) {
        if writes.is_empty() {
            return;
        }
        let local = self.local(&[]);
        let (owners, revision) = shown;
        // The writes here change the item, and those changes are not a surprise.
        let before = item.clone();
        for (write, done) in writes {
            let (part, what) = match write.action() {
                Action::Assign => (NotePart::Assignee, "It was not assigned to you"),
                Action::State => (NotePart::State, "The state did not change"),
                _ => (NotePart::Comment, "The comment was not posted"),
            };
            let answer = side
                .same(&write, revision, &before)
                .and_then(|()| side.write(&local, item, &write, owners));
            match answer {
                Ok(after) => {
                    *item = after;
                    notes.push(Note::ok(done).about(part));
                }
                Err(why) => notes.push(Note::failed(format!("{what}: {why}")).about(part)),
            }
        }
    }

    // ── the workspace ────────────────────────────────────────────────

    /// The workspace of an item, with a sentence about what was done to get it.
    fn workspace_for(
        &self,
        side: &Side,
        item: &RemoteItem,
        local: &Local,
        activity: &Activity,
    ) -> Result<(ProjectId, String), String> {
        let at = side.at(&item.id);
        if let Some(id) = activity.workspace {
            if let Some(record) = local.workspace(id)
                && record.item.as_ref() != Some(&at)
            {
                self.bind_item(&at, id, None)?;
            }
            return Ok((id, "The workspace is there already.".into()));
        }
        let key = item.key.as_deref().unwrap_or(item.id.as_str());
        let setup = &side.binding.setup;
        let branch = match &activity.branch {
            Some(branch) => branch.clone(),
            None => setup.branch(key, &item.title),
        };
        let known = local.branches.contains(&branch);
        if !known {
            if let Some(evidence) = activity.evidence {
                // Somebody made this branch. A new one with its name would hide it.
                let shared = local
                    .shared_branch(&side.binding, item)
                    .filter(|(name, _, _)| {
                        *name == branch && matches!(evidence, Evidence::Linked | Evidence::Source)
                    })
                    .map(|(_, repo, _)| repo);
                let full = self.fetched(local, &branch, shared.as_deref())?;
                local::make_branch(&local.main, &branch, &full)?;
            } else if let Some(full) = local::remote_branch(&local.main, &branch) {
                local::make_branch(&local.main, &branch, &full)?;
            } else {
                let record = self.ask_workspaces(|answer| WorkspaceAsk::Create {
                    project: self.project,
                    spec: NewWorkspace {
                        branch: BranchSpec::New {
                            name: branch.clone(),
                            base: None,
                        },
                        binding: None,
                        item: Some(at),
                    },
                    answer,
                })?;
                return Ok((
                    record.id,
                    format!("Made the branch {branch} and a workspace."),
                ));
            }
        }
        let (id, made) = self.workspace_on(&branch, Some(at))?;
        Ok((
            id,
            if made {
                format!("Made a workspace on {branch}.")
            } else {
                format!("{branch} is open in a workspace already.")
            },
        ))
    }

    /// Fetch a branch from the remote that has it: the one of `repo`, or the first one of the
    /// project. The answer is the full name of what was fetched.
    fn fetched(&self, local: &Local, branch: &str, repo: Option<&str>) -> Result<String, String> {
        let (remote, lent) = match repo {
            Some(repo) => {
                let (side, remote) = self.forge_here(repo).map_err(|why| why.to_string())?;
                let lent = self.lend(&side, &remote.url);
                (remote.name, lent)
            }
            None => self
                .any_remote()
                .ok_or_else(|| format!("There is no branch {branch}."))?,
        };
        let full = format!("refs/remotes/{remote}/{branch}");
        let from = format!("refs/heads/{branch}");
        match local::fetch(&local.main, &remote, &from, &full, &lent) {
            Ok(()) if local::tip(&local.main, &full).is_some() => Ok(full),
            // Without a repository the branch can be at any remote that was fetched before.
            _ if repo.is_none() => local::remote_branch(&local.main, branch)
                .ok_or_else(|| format!("There is no branch {branch} here or at {remote}.")),
            Ok(()) => Err(format!("There is no branch {branch} at {remote}.")),
            Err(why) => Err(format!("{branch} was not fetched from {remote}: {why}")),
        }
    }

    fn bind_item(
        &self,
        at: &ItemRef,
        workspace: ProjectId,
        binding: Option<WorkspaceBinding>,
    ) -> Result<(), String> {
        self.ask(|answer| asks::Ask::Bind {
            project: self.project,
            workspace,
            binding,
            item: at.clone(),
            answer,
        })?
    }

    /// Give a mission the workspace of its item, when it lost the one it had.
    fn bind(
        &self,
        at: &ItemRef,
        workspace: Option<ProjectId>,
        mission: TaskId,
        notes: &mut Vec<Note>,
    ) {
        let Some(workspace) = workspace.filter(|id| *id != self.project) else {
            return;
        };
        let binding = Some(WorkspaceBinding::Mission(mission));
        if let Err(why) = self.bind_item(at, workspace, binding) {
            notes.push(
                Note::failed(format!("The mission did not get the workspace: {why}"))
                    .about(NotePart::Mission),
            );
        }
    }

    // ── the mission ──────────────────────────────────────────────────

    /// The mission that stands for an item and is not finished.
    fn mission_of(&self, local: &Local, at: &ItemRef) -> Option<TaskId> {
        let row = local
            .file
            .link_of(at)
            .filter(|row| row.way == Way::LocalSteps)?;
        self.task(row.task)
            .filter(|task| !matches!(task.status, Status::Done | Status::Abandoned))
            .map(|task| task.id)
    }

    fn mission_for(
        &self,
        side: &Side,
        item: &RemoteItem,
        workspace: Option<ProjectId>,
        skip_plan: bool,
    ) -> Result<TaskId, String> {
        // The main workspace belongs to everybody, so a mission there is not bound to it.
        let workspace = workspace.filter(|id| *id != self.project);
        let mission = Box::new(NewMission {
            title: item.title.clone(),
            description: item.body.clone(),
            attachments: Vec::new(),
            include: Vec::new(),
            initial_plan: if skip_plan {
                InitialPlan::None
            } else {
                first_plan(item)
            },
            settings: MissionSettings {
                workspace: if workspace.is_some() {
                    MissionWorkspace::PerMission
                } else {
                    MissionWorkspace::Main
                },
                from_item: true,
                ..MissionSettings::default()
            },
        });
        let id = self.ask(|answer| asks::Ask::Mission {
            client: self.sinks.client,
            project: self.project,
            mission,
            plan: !skip_plan,
            workspace,
            answer,
        })??;
        self.name_task(id, item);
        let record = self.task(id).ok_or("the mission is gone")?;
        self.put_link(link_row(&side.binding, &record, item, Way::LocalSteps))
            .map_err(|why| why.to_string())?;
        Ok(id)
    }

    // ── the other verbs ──────────────────────────────────────────────

    /// Merge the base branch into the workspace of an item.
    pub fn update(&self, ask: TaskSrcQueryId, at: &ItemRef) -> Result<(), Refusal> {
        let side = self.side_of(at.provider)?;
        let item = side.seen(&at.item)?;
        let local = self.local(&[at.provider]);
        let activity = local.activity(&side.binding, &item);
        let record = activity
            .workspace
            .and_then(|id| local.workspace(id))
            .ok_or_else(|| Refusal::Missing("The item has no workspace of its own.".into()))?;
        let base = activity
            .pull
            .as_ref()
            .map(|pull| plain(&pull.target).to_string())
            .or_else(|| record.base.clone())
            .or_else(|| local.main_branch.clone())
            .ok_or_else(|| Refusal::Missing("The base branch is not known.".into()))?;
        let mut notes = Vec::new();
        let mut rev = base.clone();
        if let Some((remote, lent)) = self.any_remote() {
            let (from, to) = (
                format!("refs/heads/{base}"),
                format!("refs/remotes/{remote}/{base}"),
            );
            if let Err(why) = local::fetch(&local.main, &remote, &from, &to, &lent) {
                notes.push(Note::failed(format!("{base} was not fetched: {why}")));
            }
            // The base of this remote and of no other. In a checkout of a fork, `origin` has an
            // older one.
            if local::tip(&local.main, &to).is_some() {
                rev = to;
            }
        }
        let path = std::path::Path::new(&record.path);
        let (before, target) = (local::tip(path, "HEAD"), local::tip(path, &rev));
        if target.is_none() {
            notes.push(Note::failed(format!("There is no branch {base}.")));
        } else if local::contains(path, &rev) {
            notes.push(Note::ok(format!("{base} is in the branch already.")));
        } else {
            let op = kubiq_proto::git::GitWriteOp::Merge { rev };
            match crate::git::write::apply_at(path, &[], &op) {
                Ok(()) if local::tip(path, "HEAD") != before => {
                    notes.push(Note::ok(format!("Merged {base}.")));
                }
                Ok(()) => notes.push(Note::ok(format!("{base} is in the branch already."))),
                Err(why) => notes.push(Note::failed(format!("{base} was not merged: {why}"))),
            }
        }
        self.done(ask, notes, activity.workspace, activity.task, None);
        Ok(())
    }

    /// `origin`, or the first remote, with the token of the provider that it belongs to.
    fn any_remote(&self) -> Option<(String, crate::repos::lend::Lent)> {
        for binding in self.file().bindings.iter().filter(|held| held.forges()) {
            if let Ok(side) = self.side(binding)
                && let Some(remote) = self.remote_of(&side, "")
            {
                let lent = self.lend(&side, &remote.url);
                return Some((remote.name, lent));
            }
        }
        let mut remotes = self.remotes();
        remotes.sort_by_key(|(name, _)| name != "origin");
        let (name, _) = remotes.into_iter().next()?;
        Some((name, crate::repos::lend::Lent::Own))
    }

    pub fn finish(
        &self,
        ask: TaskSrcQueryId,
        at: &ItemRef,
        plan: FinishPlan,
    ) -> Result<(), Refusal> {
        let side = self.side_of(at.provider)?;
        let mut item = side.open(&at.item)?;
        let local = self.local(&[at.provider]);
        let activity = local.activity(&side.binding, &item);
        let mut notes = Vec::new();
        if plan.archive && activity.task.is_none() {
            notes.push(Note::ok("There is no mission.").about(NotePart::Mission));
        }
        if plan.archive
            && let Some(task) = activity.task
        {
            self.close_task(task, activity.way, &mut notes);
            // The steps close their children before they leave the board. The writes after this
            // are for the item as it is then.
            if activity.way == Some(Way::LocalSteps) {
                self.steps(task);
                if let Ok(now) = side.open(&at.item) {
                    item = now;
                }
                // The archive takes the links away, and with them who the children are.
                let open = self.open_children(task, &item);
                if !open.is_empty() {
                    notes.push(
                        Note::failed(format!("These child items stay open: {}.", open.join(", ")))
                            .about(NotePart::Steps),
                    );
                }
                self.archive_steps(task, &mut notes);
            }
        }
        if plan.remove_workspace {
            self.remove_workspace(&local, &activity, &mut notes);
        }
        if plan.delete_branch {
            self.remove_branch(&local, activity.branch.as_deref(), &mut notes);
        }
        let mut writes = Vec::new();
        if let Some(text) = plan.comment.filter(|text| !text.trim().is_empty()) {
            writes.push((ItemWrite::Comment(text), "Posted the comment.".to_string()));
        }
        match plan.state {
            Some(state) if state == item.lane.as_str() => {
                notes.push(Note::ok("The state is set already.").about(NotePart::State));
            }
            Some(state) => {
                writes.push((ItemWrite::State(state), "Changed the state.".to_string()));
            }
            None => {}
        }
        let shown = (plan.owners.as_ref(), plan.revision.as_ref());
        self.write_all(&side, &mut item, writes, shown, &mut notes);
        self.changed(ask, &side, &self.local(&[]), &item);
        self.done(ask, notes, None, activity.task, None);
        Ok(())
    }

    /// Move the steps of a finished mission to the archive. A step that is a copy of an item of its
    /// own stays. The mission stays on the board too, because its plan and its documents are found
    /// through it.
    fn archive_steps(&self, mission: TaskId, notes: &mut Vec<Note>) {
        if !self
            .task(mission)
            .is_some_and(|task| matches!(task.status, Status::Done | Status::Abandoned))
        {
            return;
        }
        let copies: Vec<TaskId> = self
            .file()
            .links
            .iter()
            .filter(|row| row.way == Way::Copy)
            .map(|row| row.task)
            .collect();
        let gone: Vec<TaskId> = self
            .work(|work| work.archive_steps(self.project, mission, &copies))
            .iter()
            .filter_map(|message| match message {
                Message::TaskDeleted { task_id, .. } => Some(*task_id),
                _ => None,
            })
            .collect();
        if !gone.is_empty() {
            self.edit(|file| {
                file.links.retain(|row| !gone.contains(&row.task));
                file.tried.retain(|held| !gone.contains(&held.task));
            });
            notes.push(Note::ok(format!("Archived {} steps.", gone.len())).about(NotePart::Steps));
        }
    }

    /// What a mission did, for the comment that **Finish** offers. `None` when no step is done.
    pub fn summary(&self, mission: TaskId, pull: Option<&PullRow>) -> Option<String> {
        let (_, tasks) = self.shared.work.lock().tasks(self.project);
        let done: Vec<String> = tasks
            .iter()
            .filter(|task| task.parent == Some(mission) && task.status == Status::Done)
            .map(|task| format!("- {}", task.title.trim()))
            .collect();
        if done.is_empty() {
            return None;
        }
        let mut text = format!("Done:\n\n{}", done.join("\n"));
        if let Some(pull) = pull {
            text.push_str(&format!("\n\nPull request: {}", pull.url));
        }
        Some(text)
    }

    /// Stop the agents of a mission and mark it done. A copy is a task, so it moves to done.
    fn close_task(&self, task: TaskId, way: Option<Way>, notes: &mut Vec<Note>) {
        let closed = self
            .task(task)
            .is_none_or(|held| matches!(held.status, Status::Done | Status::Abandoned));
        if closed {
            notes.push(Note::ok("The task is done already.").about(NotePart::Mission));
            return;
        }
        if way != Some(Way::LocalSteps) {
            self.work(|work| work.move_task(self.project, task, Status::Done, None));
            notes.push(Note::ok("Marked the task done.").about(NotePart::Mission));
            return;
        }
        let answer = self
            .ask(|answer| asks::Ask::Complete {
                client: self.sinks.client,
                project: self.project,
                mission: task,
                answer,
            })
            .and_then(|answer| answer);
        notes.push(
            match answer {
                Ok(()) => Note::ok("Marked the mission done."),
                Err(why) => Note::failed(format!("The mission is not done: {why}")),
            }
            .about(NotePart::Mission),
        );
    }

    /// Remove the workspace. Changes that nobody committed are never thrown away.
    fn remove_workspace(&self, local: &Local, activity: &Activity, notes: &mut Vec<Note>) {
        let Some(record) = activity.workspace.and_then(|id| local.workspace(id)) else {
            notes.push(Note::ok("There is no workspace.").about(NotePart::Workspace));
            return;
        };
        let until = Instant::now() + STOPPING;
        loop {
            let answer = self.ask(|answer| asks::Ask::Remove {
                project: self.project,
                workspace: record.id,
                branch: BranchDelete::Keep,
                answer,
            });
            match answer {
                Ok(Ok(())) => {
                    notes.push(Note::ok("Removed the workspace.").about(NotePart::Workspace));
                    return;
                }
                // The agents of the mission were told to stop a moment ago.
                Ok(Err(WorkspaceRefusal::Live(_))) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Ok(Err(why)) => {
                    notes.push(
                        Note::failed(format!("The workspace stays: {why}"))
                            .about(NotePart::Workspace),
                    );
                    return;
                }
                Err(why) => {
                    notes.push(
                        Note::failed(format!("The workspace stays: {why}"))
                            .about(NotePart::Workspace),
                    );
                    return;
                }
            }
        }
    }

    fn remove_branch(&self, local: &Local, branch: Option<&str>, notes: &mut Vec<Note>) {
        let held = branch.filter(|name| local.branches.iter().any(|one| one == name));
        let Some(branch) = held else {
            notes.push(Note::ok("There is no branch.").about(NotePart::Branch));
            return;
        };
        let merged = self.merged(local, branch);
        notes.push(
            match local::delete_branch(&local.main, branch, merged) {
                Ok(()) => Note::ok(format!("Deleted the branch {branch}.")),
                Err(why) => Note::failed(format!("The branch {branch} stays: {why}")),
            }
            .about(NotePart::Branch),
        );
    }

    /// Whether a provider merged exactly the commits that the local branch has. A squash leaves no
    /// trace in git, so only the provider knows.
    fn merged(&self, local: &Local, branch: &str) -> bool {
        let Some(tip) = local::tip(&local.main, &format!("refs/heads/{branch}")) else {
            return false;
        };
        local
            .file
            .bindings
            .iter()
            .filter(|held| held.forges())
            .any(|binding| {
                let Ok(side) = self.side(binding) else {
                    return false;
                };
                let Some(remote) = self.remote_of(&side, "") else {
                    return false;
                };
                side.pulls_of(&remote.repo, branch)
                    .unwrap_or_default()
                    .iter()
                    .filter(|row| row.state == PullState::Merged)
                    .any(|row| {
                        side.read_pull(&pull_ref(&side, row))
                            .is_ok_and(|detail| detail.head == tip)
                    })
            })
    }

    pub fn link_branch(
        &self,
        ask: TaskSrcQueryId,
        at: &ItemRef,
        branch: Option<String>,
    ) -> Result<(), Refusal> {
        let branch = branch.map(|name| plain(name.trim()).to_string());
        if let Some(name) = &branch {
            let local = self.local(&[]);
            if !local.branches.contains(name) && !local.remote_branches.contains(name) {
                return Err(Refusal::Missing(format!("There is no branch {name}.")));
            }
        }
        let side = self.side_of(at.provider)?;
        let item = side.seen(&at.item)?;
        let note = match &branch {
            Some(name) => format!("Linked {name}."),
            None => "Dropped the link.".to_string(),
        };
        self.edit(|file| file.put_branch(at, branch))
            .ok_or_else(|| Refusal::Other("The link could not be written.".into()))?;
        self.changed(ask, &side, &self.local(&[]), &item);
        self.done(ask, vec![Note::ok(note)], None, None, None);
        Ok(())
    }

    // ── a new pull request ───────────────────────────────────────────

    /// The provider and the remote that a branch of this project is pushed to.
    fn forge_here(&self, repo: &str) -> Result<(Side<'_>, Remote), Refusal> {
        let mut refused = None;
        for binding in self.file().bindings.iter().filter(|held| held.forges()) {
            match self.side(binding) {
                Ok(side) => {
                    if let Some(remote) = self.remote_of(&side, repo) {
                        return Ok((side, remote));
                    }
                }
                Err(why) => refused = Some(why),
            }
        }
        Err(refused.unwrap_or_else(|| {
            Refusal::Other(
                "This project is not a checkout of a repository that opens pull requests.".into(),
            )
        }))
    }

    /// Refuse a target that the remote does not have. A refusal after the push is too late.
    fn at_remote(
        &self,
        local: &Local,
        forge: &Side,
        remote: &Remote,
        target: &str,
    ) -> Result<(), Refusal> {
        let name = &remote.name;
        let full = format!("refs/remotes/{name}/{target}");
        if local::tip(&local.main, &full).is_some() {
            return Ok(());
        }
        let lent = self.lend(forge, &remote.url);
        let from = format!("refs/heads/{target}");
        let fetched = local::fetch(&local.main, name, &from, &full, &lent);
        if fetched.is_ok() && local::tip(&local.main, &full).is_some() {
            return Ok(());
        }
        let why = fetched
            .err()
            .map(|why| format!(" {why}"))
            .unwrap_or_default();
        Err(Refusal::Missing(format!(
            "There is no target branch {target} at {name}.{why}"
        )))
    }

    /// Push the branch of an item and open its pull request. An open one is used again. The answer
    /// is its row.
    pub fn open_pull(
        &self,
        ask: TaskSrcQueryId,
        at: &ItemRef,
        mut new: NewPull,
        state: Option<String>,
        shown: (Option<Owners>, Option<Revision>),
    ) -> Result<PullRow, Refusal> {
        let side = self.side_of(at.provider)?;
        let mut item = side.open(&at.item)?;
        let local = self.local(&[at.provider]);
        rights::enforce(&local.open_pull, true)?;
        let activity = local.activity(&side.binding, &item);
        let branch = match plain(new.source.trim()) {
            "" => activity.branch.clone(),
            source => Some(source.to_string()),
        }
        .ok_or_else(|| Refusal::Missing("The item has no branch.".into()))?;
        let (forge, remote) = self.forge_here(new.repo.trim())?;
        new.target = local::without_remote(&local.main, new.target.trim());
        if branch == new.target {
            return Err(Refusal::Other(format!(
                "{branch} is the target branch. Make a branch for the work first."
            )));
        }
        if !new.target.is_empty() {
            self.at_remote(&local, &forge, &remote, &new.target)?;
        }
        let mut notes = Vec::new();
        if local.branches.contains(&branch) {
            let lent = self.lend(&forge, &remote.url);
            local::push(&local.main, &remote.name, &branch, &lent)
                .map_err(|why| Refusal::Other(format!("{branch} was not pushed: {why}")))?;
            notes.push(Note::ok(format!("Pushed {branch}.")).about(NotePart::Branch));
        } else if !local.remote_branches.contains(&branch) {
            return Err(Refusal::Missing(format!("There is no branch {branch}.")));
        }
        let open = forge
            .pulls_of(&remote.repo, &branch)?
            .into_iter()
            .find(|row| row.state == PullState::Open);
        let row = match open {
            Some(row) => {
                notes.push(
                    Note::ok(format!("{} is open already.", row.key)).about(NotePart::PullRequest),
                );
                row
            }
            None => {
                new.repo = remote.repo.clone();
                new.source = branch;
                // Only the provider that has the item can link it. At another one the address in
                // the text is the link. A provider that is only looked at gets no link either.
                let own = !side.binding.setup.view_only
                    && forge.binding.connection == side.binding.connection
                    && forge.binding.provider == side.binding.provider;
                new.item = own.then(|| item.id.clone());
                if !own && !item.url.is_empty() && !new.body.contains(&item.url) {
                    new.body = format!("{}\n\n{}", new.body.trim_end(), item.url)
                        .trim_start()
                        .to_string();
                }
                let row = forge.forge(Some(Action::OpenPull), |held, api| {
                    api.open(&held.who, &held.binding, &new)
                })?;
                notes.push(Note::ok(format!("Opened {}.", row.key)).about(NotePart::PullRequest));
                row
            }
        };
        let pull = pull_ref(&forge, &row);
        // The list of a moment ago does not have it.
        if let Some(held) = self.shared.memory.lock().pulls.get_mut(&forge.binding.id) {
            held.rows
                .retain(|one| (&one.repo, one.number) != (&row.repo, row.number));
            held.rows.insert(0, row.clone());
        }
        let writes = state
            .filter(|state| *state != item.lane.as_str())
            .map(|state| (ItemWrite::State(state), "Changed the state.".to_string()))
            .into_iter()
            .collect();
        let shown = (shown.0.as_ref(), shown.1.as_ref());
        self.write_all(&side, &mut item, writes, shown, &mut notes);
        self.changed(ask, &side, &self.local(&[forge.binding.id]), &item);
        self.done(ask, notes, activity.workspace, activity.task, Some(pull));
        Ok(row)
    }
}

fn pull_ref(side: &Side, row: &PullRow) -> PullRef {
    PullRef {
        provider: side.binding.id,
        repo: row.repo.clone(),
        number: row.number,
    }
}

impl Side<'_> {
    fn pulls_of(&self, repo: &str, branch: &str) -> Result<Vec<PullRow>, Refusal> {
        self.forge(None, |at, forge| {
            forge.pulls_of(&at.who, &at.binding, repo, branch)
        })
    }
}
