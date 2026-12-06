//! Workspaces as the window acts on them (D250, D254): which root of a project
//! the window shows, the switch between roots, the menu, the New and Remove dialogs, and the
//! workspace family on the wire.
//!
//! **One entry per project.** The window's list holds the root it shows for each project. A switch
//! replaces that entry in place, so the project keeps its place in the list and on the rail. The
//! root it leaves stays open in `background_roots`, so its terminals and agents keep running.
//!
//! **Data replies land in the shown root.** The host answers the data families (tasks, missions,
//! KB, DB, trust) with the owner's id. [`AppState::route_project_data`] rewrites that id to the
//! root the window shows, so one reply lands in one place. A root in the background gets its data
//! asked again when it comes back on screen.

use super::*;

use kubiq_proto::workspace::{
    BranchSpec, NewWorkspace, WorkspaceBinding, WorkspaceRecord, WorkspaceRefusal, WorkspaceRow,
};

use crate::state::workspace::{
    BranchMode, NewWorkspaceForm, RemoveWorkspaceForm, WorkspaceMenu, next_branch_name,
    record_branch, task_branch,
};

impl AppState {
    // ── reading ─────────────────────────────────────────────────────

    /// The project that owns a root id: the owner for a linked workspace, the id itself otherwise.
    pub fn project_of(&self, id: ProjectId, cx: &App) -> ProjectId {
        WindowRegistry::read(cx).project_of(id)
    }

    /// Whether an id names a linked workspace.
    pub fn is_workspace(&self, id: ProjectId, cx: &App) -> bool {
        WindowRegistry::read(cx).is_workspace(id)
    }

    /// The workspaces of a project, as the host last listed them. `None` until it answers.
    pub fn workspace_rows(&self, project: ProjectId, cx: &App) -> Option<&[WorkspaceRow]> {
        self.workspaces
            .get(&self.project_of(project, cx))
            .map(Vec::as_slice)
    }

    /// The row of the root on screen, when that root is a linked workspace.
    pub fn shown_workspace_row(&self, cx: &App) -> Option<&WorkspaceRow> {
        let root = self.project(cx)?;
        if !self.is_workspace(root, cx) {
            return None;
        }
        self.workspace_rows(root, cx)?
            .iter()
            .find(|row| row.id == Some(root))
    }

    /// Whether a root's project can have linked workspaces: a local project whose folder is a git
    /// repository. A drone-served project cannot, for now.
    pub fn workspaces_available(&self, root: ProjectId, cx: &App) -> bool {
        let registry = WindowRegistry::read(cx);
        let owner = registry.project_of(root);
        let Some(snapshot) = registry.project(owner) else {
            return false;
        };
        if snapshot.record.runs_on.is_some() || self.bus.project_host(owner) != HostRef::Local {
            return false;
        }
        [root, owner]
            .iter()
            .any(|id| self.projects.get(id).is_some_and(|open| open.git.is_some()))
    }

    /// The linked workspace bound to a task or a mission, as the catalogue records it. The binding
    /// lives on the workspace, never on the task (§7).
    pub fn bound_workspace(
        &self,
        project: ProjectId,
        binding: WorkspaceBinding,
        cx: &App,
    ) -> Option<WorkspaceRecord> {
        let registry = WindowRegistry::read(cx);
        registry
            .project(registry.project_of(project))?
            .record
            .workspaces
            .iter()
            .find(|ws| ws.binding == Some(binding))
            .cloned()
    }

    /// The branch of a bound workspace, as the window prints it, with the workspace's id.
    pub fn bound_branch(
        &self,
        project: ProjectId,
        binding: WorkspaceBinding,
        cx: &App,
    ) -> Option<(ProjectId, String)> {
        let record = self.bound_workspace(project, binding, cx)?;
        let rows = self.workspace_rows(project, cx).unwrap_or_default();
        Some((record.id, record_branch(&record, rows)))
    }

    /// The host's last row for a bound workspace: what the hand-off row reads.
    pub fn bound_workspace_row(
        &self,
        project: ProjectId,
        binding: WorkspaceBinding,
        cx: &App,
    ) -> Option<WorkspaceRow> {
        let record = self.bound_workspace(project, binding, cx)?;
        self.workspace_rows(project, cx)?
            .iter()
            .find(|row| row.id == Some(record.id))
            .cloned()
    }

    /// The root this window shows for the project that owns `id`. Falls back to `id` itself when
    /// the window does not hold that project.
    pub(super) fn shown_root_of(&self, id: ProjectId, cx: &App) -> ProjectId {
        WindowRegistry::read(cx)
            .shown_root(self.window_id, id)
            .unwrap_or(id)
    }

    /// The root this window shows for a project other than the project's own id, if any.
    fn shown_linked_root(&self, project: ProjectId, cx: &App) -> Option<ProjectId> {
        WindowRegistry::read(cx)
            .shown_root(self.window_id, project)
            .filter(|root| *root != project)
    }

    // ── the wire ────────────────────────────────────────────────────

    /// Rewrite a data-family reply's owner id to the root this window shows for that project, so
    /// the answer lands where the user looks (D250). One delivery, not a fan-out.
    pub(super) fn route_project_data(&self, message: &mut Message, cx: &App) {
        if let Some(id) = message.project_data_id_mut()
            && let Some(root) = self.shown_linked_root(*id, cx)
        {
            *id = root;
        }
    }

    /// A project's linked workspaces resolve to the host that serves the project.
    pub(super) fn note_workspace_hosts(
        &self,
        record: &kubiq_proto::projects::ProjectRecord,
        host: HostRef,
    ) {
        for ws in &record.workspaces {
            self.bus.note_project(ws.id, host);
        }
    }

    /// Ask the host for a project's workspaces.
    pub fn ask_workspaces(&self, project: ProjectId, cx: &App) {
        self.bus.send(Message::ListWorkspaces {
            project_id: self.project_of(project, cx),
        });
    }

    /// The workspace family. Answers with the message when it belongs to another family.
    pub(super) fn receive_workspace(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::Workspaces { project_id, rows } => {
                self.workspaces.insert(project_id, rows);
                cx.notify();
            }
            Message::WorkspaceCreated {
                project_id,
                workspace,
            } => {
                self.task_workspace = None;
                if self
                    .workbench
                    .new_workspace
                    .as_ref()
                    .is_some_and(|form| form.project == project_id)
                {
                    self.workbench.new_workspace = None;
                }
                // Sent to the asker only, so this window is the one that opens it. The catalogue
                // snapshot that carries the record may not have arrived yet.
                if WindowRegistry::read(cx).project(workspace).is_some() {
                    self.switch_workspace(workspace, cx);
                } else {
                    self.pending_workspace = Some(workspace);
                }
                cx.notify();
            }
            Message::WorkspaceRemoved {
                project_id,
                workspace,
            } => {
                if self
                    .workbench
                    .remove_workspace
                    .as_ref()
                    .is_some_and(|form| form.workspace == workspace)
                {
                    self.workbench.remove_workspace = None;
                }
                if self.shown_linked_root(project_id, cx) == Some(workspace) {
                    self.switch_workspace(project_id, cx);
                }
                self.background_roots.remove(&workspace);
                self.sync_projects(cx);
            }
            Message::WorkspaceError {
                project_id,
                agent_id: None,
                error,
            } => {
                if let Some(form) = self
                    .workbench
                    .new_workspace
                    .as_mut()
                    .filter(|form| form.project == project_id)
                {
                    form.error = Some(error);
                    form.busy = false;
                } else if let Some(form) = self
                    .workbench
                    .remove_workspace
                    .as_mut()
                    .filter(|form| form.project == project_id)
                {
                    form.error = Some(error);
                    form.busy = false;
                } else if let Some((_, _, refusal)) = self
                    .task_workspace
                    .as_mut()
                    .filter(|(_, owner, refusal)| *owner == project_id && refusal.is_none())
                {
                    // The rule: a refusal is for the task create only when it names the project
                    // the create went to and the create is still pending. A refusal that arrives
                    // after the first one, or for another project, is logged and dropped. A
                    // failed `ListWorkspaces` answers with the same message, and the wire cannot
                    // tell it from a create refusal. While a create is pending we take that risk,
                    // because a refusal then ends the "Creating workspace" line.
                    *refusal = Some(error);
                } else {
                    tracing::warn!("workspace refused for {project_id:?}: {error}");
                }
                cx.notify();
            }
            other => return Some(other),
        }
        None
    }

    /// Show a workspace the host created for this window once the catalogue knows it.
    pub(super) fn settle_pending_workspace(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.pending_workspace
            && WindowRegistry::read(cx).project(root).is_some()
        {
            self.pending_workspace = None;
            self.switch_workspace(root, cx);
        }
    }

    /// Which roots stay open in the background after a reconcile: those whose project the window
    /// still holds. Called by `sync_projects` before it drops anything.
    pub(super) fn settle_background_roots(&mut self, held: &[ProjectId], cx: &App) {
        let registry = WindowRegistry::read(cx);
        let owners: HashSet<ProjectId> = held.iter().map(|id| registry.project_of(*id)).collect();
        self.background_roots.retain(|root| {
            !held.contains(root)
                && registry.project(*root).is_some()
                && owners.contains(&registry.project_of(*root))
        });
    }

    /// Whether a root stays open although the window does not show it.
    pub(super) fn kept_in_background(&self, root: ProjectId) -> bool {
        self.background_roots.contains(&root)
    }

    // ── switching ───────────────────────────────────────────────────

    /// Point the window at another root of a project it holds: the main workspace (the project's
    /// own id) or a linked one. The root it leaves keeps running in the background, and the rail
    /// mode stays where it is.
    pub fn switch_workspace(&mut self, root: ProjectId, cx: &mut Context<Self>) {
        self.close_menu(cx);
        let existed = self.projects.contains_key(&root);
        let mode = self.workbench.rail_mode;
        let Some(before) = cx
            .global_mut::<WindowRegistry>()
            .show_in(self.window_id, root)
        else {
            return;
        };
        if before != root {
            self.background_roots.insert(before);
        }
        self.background_roots.remove(&root);
        self.sync_projects(cx);
        // A root that waited in the background missed every data reply in between: those went to
        // the root on screen.
        if existed && before != root {
            self.refresh_project_data(root);
        }
        if self.workbench.rail_mode != mode {
            self.set_rail_mode(mode, cx);
        }
        cx.notify();
    }

    /// Ask again for the data lists the open path asks for, for one root.
    fn refresh_project_data(&mut self, root: ProjectId) {
        self.bus.send(Message::ListWork { project_id: root });
        self.bus.send(Message::ListBoards { project_id: root });
        self.bus.send(Message::ListMissions { project_id: root });
        let (kb, db) = self
            .projects
            .get(&root)
            .map_or((false, false), |open| (open.kb.loaded, open.db.loaded));
        if kb {
            self.ask_kb_sources(root);
        }
        if db {
            self.ask_db_connections(root);
        }
    }

    /// The hand-off row's **Open in main**: the main workspace's Git screen.
    pub fn open_main_workspace_git(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project(cx) else {
            return;
        };
        let owner = self.project_of(root, cx);
        self.switch_workspace(owner, cx);
        self.set_rail_mode(RailMode::GIT, cx);
    }

    /// The hand-off row's **Copy branch name**.
    pub fn copy_branch_name(&mut self, branch: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(branch));
    }

    /// The hand-off row's **Push**: show the workspace's Git screen and push its branch there, so
    /// the progress and any refusal land where the push is.
    pub fn push_workspace(&mut self, root: ProjectId, cx: &mut Context<Self>) {
        if self.project(cx) != Some(root) {
            self.switch_workspace(root, cx);
            self.set_rail_mode(RailMode::GIT, cx);
        }
        if self.project(cx) == Some(root) {
            self.push_git(cx);
        }
    }

    /// The page that opens a pull request from a workspace's branch into its base, from the
    /// project's default remote. `None` for a detached head, the main workspace, or a remote with
    /// no page. A base that names a remote-tracking branch loses its remote prefix.
    pub fn workspace_pr_url(&self, row: &WorkspaceRow, cx: &App) -> Option<String> {
        if row.main {
            return None;
        }
        let branch = row.branch.as_deref()?;
        let owner = row.id.map(|id| self.project_of(id, cx))?;
        // Every worktree of one repository shares its remotes, so any open root of the project
        // answers.
        let remote = [row.id, Some(owner)]
            .into_iter()
            .flatten()
            .chain(
                self.projects
                    .keys()
                    .copied()
                    .filter(|id| self.project_of(*id, cx) == owner),
            )
            .find_map(|id| {
                let git = self.projects.get(&id)?.git.as_ref()?;
                git.remotes.iter().find(|remote| remote.is_default).cloned()
            })?;
        let base = row.base.as_deref().map(|base| {
            base.strip_prefix(&format!("{}/", remote.name))
                .unwrap_or(base)
        });
        kubiq_proto::git::pr_url(&remote.url, branch, base)
    }

    // ── tasks and missions (D252) ─────────────────────────────────────

    /// A task's **Create workspace**: a new branch from the main workspace's, bound to the task.
    /// The window switches to it on `WorkspaceCreated`, as for the New workspace dialog. A host
    /// that holds a workspace bound to the task answers with that one.
    pub fn create_task_workspace(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        let Some(root) = self.project(cx) else {
            return;
        };
        let Some(task) = self.work(cx).and_then(|work| work.task(task_id)) else {
            return;
        };
        let name = task_branch(task.key.as_deref(), task_id, &task.title);
        let owner = self.project_of(root, cx);
        self.task_workspace = Some((task_id, owner, None));
        self.bus.send(Message::CreateWorkspace {
            project_id: owner,
            spec: NewWorkspace {
                branch: BranchSpec::New { name, base: None },
                binding: Some(WorkspaceBinding::Task(task_id)),
            },
        });
        cx.notify();
    }

    /// Ask the host for a fresh workspace list when something is bound to `binding`, so the
    /// hand-off row reads where the branch stands now.
    pub fn refresh_bound_workspace(&self, binding: WorkspaceBinding, cx: &App) {
        if let Some(root) = self.project(cx)
            && self.bound_workspace(root, binding, cx).is_some()
        {
            self.ask_workspaces(root, cx);
        }
    }

    /// **Open workspace** on a task or a mission: switch the window to the workspace bound to it.
    pub fn open_bound_workspace(&mut self, binding: WorkspaceBinding, cx: &mut Context<Self>) {
        let Some(root) = self.project(cx) else {
            return;
        };
        if let Some(record) = self.bound_workspace(root, binding, cx) {
            self.switch_workspace(record.id, cx);
        }
    }

    // ── the menu ────────────────────────────────────────────────────

    /// Open the workspace menu for a project at a point, and ask the host for a fresh list.
    pub fn open_workspace_menu(
        &mut self,
        project: ProjectId,
        at: (f32, f32),
        up: bool,
        cx: &mut Context<Self>,
    ) {
        let project = self.project_of(project, cx);
        self.open_menu(MenuId::Workspace, cx);
        self.workbench.workspace_menu = Some(WorkspaceMenu { project, at, up });
        self.ask_workspaces(project, cx);
        cx.notify();
    }

    /// Record a worktree git lists and Kubiq has not opened, then open it. `path` is the host's
    /// own label for the folder, from the row, handed back unchanged.
    pub fn adopt_workspace(&mut self, project: ProjectId, path: String, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.bus.send(Message::AdoptWorkspace {
            project_id: self.project_of(project, cx),
            path,
        });
    }

    /// Drop a workspace's record. The folder and the branch stay.
    pub fn forget_workspace(
        &mut self,
        project: ProjectId,
        workspace: ProjectId,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        self.bus.send(Message::ForgetWorkspace {
            project_id: self.project_of(project, cx),
            workspace,
        });
    }

    /// Prune every worktree git reports prunable.
    pub fn prune_workspaces(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.bus.send(Message::PruneWorkspaces {
            project_id: self.project_of(project, cx),
        });
    }

    // ── the New workspace dialog ────────────────────────────────────

    /// The main workspace's branch: the default base of a new branch.
    fn main_branch(&self, project: ProjectId, cx: &App) -> Option<String> {
        let owner = self.project_of(project, cx);
        self.workspace_rows(owner, cx)
            .and_then(|rows| rows.iter().find(|row| row.main))
            .and_then(|row| row.branch.clone())
            .or_else(|| {
                self.projects
                    .get(&owner)
                    .and_then(|open| open.git.as_ref())
                    .and_then(|git| match &git.head {
                        kubiq_proto::git::GitHead::Branch(name)
                        | kubiq_proto::git::GitHead::Unborn(name) => Some(name.clone()),
                        kubiq_proto::git::GitHead::Detached { .. } => None,
                    })
            })
    }

    /// The local branches the window already knows, from the Git state of the root on screen.
    pub fn local_branches(&self, cx: &App) -> Vec<String> {
        self.git_view(cx)
            .map(|git| {
                git.refs
                    .iter()
                    .filter(|row| row.section == crate::state::git::RefSection::Local)
                    .map(|row| row.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Raise the New workspace dialog for a project.
    pub fn open_new_workspace(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        let owner = self.project_of(project, cx);
        let base = self.main_branch(owner, cx).unwrap_or_default();
        self.workspace_name_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.workspace_base_input
            .update(cx, |input, cx| input.set_value(base, window, cx));
        self.workbench.new_workspace = Some(NewWorkspaceForm::new(owner));
        self.workspace_name_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    pub fn close_new_workspace(&mut self, cx: &mut Context<Self>) {
        self.workbench.new_workspace = None;
        cx.notify();
    }

    pub fn set_new_workspace_mode(&mut self, mode: BranchMode, cx: &mut Context<Self>) {
        if let Some(form) = self.workbench.new_workspace.as_mut() {
            form.mode = mode;
            form.error = None;
        }
        cx.notify();
    }

    pub fn pick_new_workspace_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Some(form) = self.workbench.new_workspace.as_mut() {
            form.existing = Some(branch);
            form.error = None;
        }
        cx.notify();
    }

    /// The spec the dialog would send now, or `None` while it is not ready.
    pub fn new_workspace_spec(&self, cx: &App) -> Option<BranchSpec> {
        let form = self.workbench.new_workspace.as_ref()?;
        let name = self.workspace_name_input.read(cx).value().to_string();
        let base = self.workspace_base_input.read(cx).value().to_string();
        form.spec(&name, &base)
    }

    /// Send `CreateWorkspace` for what the dialog holds.
    pub fn create_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = self.new_workspace_spec(cx) else {
            return;
        };
        let Some(form) = self.workbench.new_workspace.as_mut() else {
            return;
        };
        if form.busy {
            return;
        }
        form.busy = true;
        form.error = None;
        let project = form.project;
        self.bus.send(Message::CreateWorkspace {
            project_id: project,
            spec: NewWorkspace {
                branch: spec,
                binding: None,
            },
        });
        cx.notify();
    }

    /// D251's first way forward: a new branch from the tip of the branch held elsewhere.
    pub fn new_workspace_from_tip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(WorkspaceRefusal::CheckedOutIn { branch, .. }) = self
            .workbench
            .new_workspace
            .as_ref()
            .and_then(|form| form.error.clone())
        else {
            return;
        };
        let known = self.local_branches(cx);
        let name = next_branch_name(&branch, |n| known.iter().any(|k| k == n));
        self.workspace_name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.workspace_base_input
            .update(cx, |input, cx| input.set_value(branch, window, cx));
        self.set_new_workspace_mode(BranchMode::New, cx);
        self.workspace_name_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }

    /// D251's second way forward: a detached head at the tip of the branch held elsewhere.
    pub fn new_workspace_detached_at_tip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(WorkspaceRefusal::CheckedOutIn { branch, .. }) = self
            .workbench
            .new_workspace
            .as_ref()
            .and_then(|form| form.error.clone())
        else {
            return;
        };
        self.workspace_name_input
            .update(cx, |input, cx| input.set_value(branch, window, cx));
        self.set_new_workspace_mode(BranchMode::Detached, cx);
    }

    /// D251's third way forward: the workspace that holds the branch.
    pub fn new_workspace_switch_to_holder(&mut self, cx: &mut Context<Self>) {
        let Some(WorkspaceRefusal::CheckedOutIn { id: Some(id), .. }) = self
            .workbench
            .new_workspace
            .as_ref()
            .and_then(|form| form.error.clone())
        else {
            return;
        };
        self.workbench.new_workspace = None;
        self.switch_workspace(id, cx);
    }

    // ── the Remove dialog ───────────────────────────────────────────

    pub fn open_remove_workspace(
        &mut self,
        project: ProjectId,
        workspace: ProjectId,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        let owner = self.project_of(project, cx);
        let form = self
            .workspace_rows(owner, cx)
            .and_then(|rows| rows.iter().find(|row| row.id == Some(workspace)))
            .and_then(|row| RemoveWorkspaceForm::new(owner, row));
        self.workbench.remove_workspace = form;
        cx.notify();
    }

    pub fn close_remove_workspace(&mut self, cx: &mut Context<Self>) {
        self.workbench.remove_workspace = None;
        cx.notify();
    }

    pub fn toggle_remove_delete_branch(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.workbench.remove_workspace.as_mut() {
            form.delete_branch = !form.delete_branch;
            if !form.delete_branch {
                form.force = false;
            }
        }
        cx.notify();
    }

    pub fn toggle_remove_force(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.workbench.remove_workspace.as_mut()
            && form.delete_branch
        {
            form.force = !form.force;
        }
        cx.notify();
    }

    /// Send `RemoveWorkspace`. `discard_changes` is the answer to an `Uncommitted` refusal.
    pub fn remove_workspace(&mut self, discard_changes: bool, cx: &mut Context<Self>) {
        let Some(form) = self.workbench.remove_workspace.as_mut() else {
            return;
        };
        if form.busy {
            return;
        }
        form.busy = true;
        form.error = None;
        let message = Message::RemoveWorkspace {
            project_id: form.project,
            workspace: form.workspace,
            branch: form.branch_delete(),
            discard_changes,
        };
        self.bus.send(message);
        cx.notify();
    }
}
