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

use crate::state::item::ItemKey;
use crate::state::workspace::{
    BranchMode, NewWorkspaceForm, RemoveWorkspaceForm, WorkspaceMenu, next_branch_name,
    record_branch, task_branch,
};

/// A workspace row of a tab's right-click menu (§11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabWorkspaceRow {
    /// Re-point the tab to the same path in the workspace on screen.
    Follow,
    /// Open the same path as a tab that reads from this workspace root.
    OpenIn(ProjectId),
    /// Open a diff of the tab's file against the same path in this workspace root.
    Compare(ProjectId),
}

/// A row of the right-click menu on a row of another workspace's explorer section (§11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceRowAction {
    /// Open the file as a tab that reads from that workspace.
    Open,
    /// Open a diff of the file against the same path in the workspace on screen.
    CompareWithShown,
}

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

    /// The root a workspace name names in a project (§11): a root id of the project (the main
    /// workspace's is the project's own), or the branch checked out in one of its workspaces.
    /// `None` when no workspace of the project answers to it.
    pub fn resolve_workspace(&self, project: ProjectId, name: &str, cx: &App) -> Option<ProjectId> {
        let registry = WindowRegistry::read(cx);
        let owner = registry.project_of(project);
        if let Ok(id) = name.parse::<ProjectId>()
            && registry.project_of(id) == owner
            && registry.project(id).is_some()
        {
            return Some(id);
        }
        let rows = self.workspace_rows(owner, cx).unwrap_or_default();
        if let Some(id) = rows
            .iter()
            .find(|row| row.branch.as_deref() == Some(name))
            .and_then(|row| row.id)
        {
            return Some(id);
        }
        // Before the host has listed the workspaces: the branch git last named for an open root,
        // then the catalogue's records.
        let open = self.projects.iter().find(|(id, open)| {
            registry.project_of(**id) == owner
                && open
                    .git
                    .as_ref()
                    .is_some_and(|git| crate::state::git::head_label(&git.head) == name)
        });
        if let Some((id, _)) = open {
            return Some(*id);
        }
        registry
            .project(owner)?
            .record
            .workspaces
            .iter()
            .find(|ws| ws.name == name || record_branch(ws, rows) == name)
            .map(|ws| ws.id)
    }

    /// What the window calls one root of a project: the branch checked out there, as git last
    /// said, else the host's row, else the record's name. The main workspace falls back to `main`.
    pub fn root_label(&self, root: ProjectId, cx: &App) -> String {
        if let Some(git) = self.projects.get(&root).and_then(|open| open.git.as_ref()) {
            return crate::state::git::head_label(&git.head);
        }
        let rows = self.workspace_rows(root, cx).unwrap_or_default();
        if let Some(row) = rows.iter().find(|row| row.id == Some(root)) {
            return crate::state::workspace::branch_label(row);
        }
        let registry = WindowRegistry::read(cx);
        registry
            .project(registry.project_of(root))
            .and_then(|snapshot| {
                snapshot
                    .record
                    .workspaces
                    .iter()
                    .find(|ws| ws.id == root)
                    .map(|ws| record_branch(ws, rows))
            })
            .unwrap_or_else(|| "main".to_string())
    }

    /// The roots of a project this window has open: the one on screen and those kept in the
    /// background, the main workspace first.
    pub fn open_roots(&self, project: ProjectId, cx: &App) -> Vec<ProjectId> {
        let owner = self.project_of(project, cx);
        let mut roots: Vec<ProjectId> = self
            .projects
            .keys()
            .copied()
            .filter(|id| self.project_of(*id, cx) == owner)
            .collect();
        roots.sort_by_key(|id| (*id != owner, *id));
        roots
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

    /// The explorer header's refresh: ask again for the project's workspaces, and for the git
    /// state of the root on screen (the overview, the working tree, the refs and the history), and the
    /// overview and working tree of every other open root of the project.
    /// Both read the repository on disk, so a change made outside Kubiq shows up. Local only.
    pub fn refresh_workspaces(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.ask_workspaces(project, cx);
        self.refresh_git(cx);
        // A root kept in the background reads its branch from its own cached overview, which
        // `root_label` prefers over the fresh workspace row. Ask for that overview again too.
        for root in self.open_roots(project, cx) {
            if root == project {
                continue;
            }
            let repo = self.git_repo_of(root);
            self.bus.send(Message::ProjectGit {
                project_id: root,
                repo,
            });
            self.bus.send(Message::RefreshProjectGit {
                project_id: root,
                full: true,
            });
        }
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
        self.refresh_api(root);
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

    // ── tabs keep their workspace (§11) ─────────────────────────────

    /// The root an item tab reads from: the workspace it records, else the root on screen.
    pub fn item_root(&self, item: &ItemKey, cx: &App) -> Option<ProjectId> {
        item.workspace.or_else(|| self.project(cx))
    }

    /// The open file behind a project file's item tab, from the editor of the root it reads from.
    pub fn item_file(&self, item: &ItemKey, cx: &App) -> Option<&crate::state::editor::OpenFile> {
        let root = self.item_root(item, cx)?;
        self.projects
            .get(&root)?
            .editor
            .open
            .iter()
            .find(|file| file.key() == item.tab)
    }

    /// Whether the file behind an item tab has edits that a close would lose.
    pub(crate) fn item_unsaved(&self, item: &ItemKey, cx: &App) -> bool {
        let root = self.item_root(item, cx);
        root.zip(self.item_file(item, cx))
            .is_some_and(|(root, file)| self.file_unsaved(root, file, cx))
    }

    /// The file tree of the root an item tab reads from, for its git colour.
    pub fn item_explorer(&self, item: &ItemKey, cx: &App) -> Option<&ExplorerState> {
        let root = self.item_root(item, cx)?;
        self.projects.get(&root).map(|open| &open.explorer)
    }

    /// Whether a tab of another workspace reads from a root this window does not hold open: the
    /// workspace was removed, or the window cannot open it (`settle_foreign_items`).
    pub fn item_root_unavailable(&self, item: &ItemKey) -> bool {
        item.workspace
            .is_some_and(|root| !self.projects.contains_key(&root))
    }

    /// What a tab of a root that is not open says in place of its buffer.
    pub fn item_unavailable_text(&self, item: &ItemKey, cx: &App) -> String {
        let path = crate::state::editor::from_tab_key(&item.tab).0;
        let name = item
            .workspace
            .map(|root| self.root_label(root, cx))
            .unwrap_or_default();
        format!("Open failed: \u{2387} {name} is not open, so {path} cannot be read.")
    }

    /// The branch mark an item tab wears: the name of the workspace it reads from, while that is
    /// not the workspace on screen. `None` for every other tab.
    pub fn item_branch_mark(&self, item: &ItemKey, cx: &App) -> Option<String> {
        let root = item.workspace?;
        (self.project(cx) != Some(root)).then(|| self.root_label(root, cx))
    }

    /// The workspaces a project file's tab offers **Open in ⎇ …** for: every open root of the
    /// project but the one the tab reads from and the one on screen (Follow is that one).
    pub fn item_open_in_targets(&self, item: &ItemKey, cx: &App) -> Vec<(ProjectId, String)> {
        let (Some(shown), Some(from)) = (self.project(cx), self.item_root(item, cx)) else {
            return Vec::new();
        };
        let (_, subject) = crate::state::editor::from_tab_key(&item.tab);
        if item.is_doc() || item.is_store_query() || subject != Subject::File {
            return Vec::new();
        }
        self.open_roots(shown, cx)
            .into_iter()
            .filter(|root| *root != shown && *root != from)
            .map(|root| (root, self.root_label(root, cx)))
            .collect()
    }

    /// The workspace rows a tab's right-click menu adds after its own rows: **Follow** for a tab
    /// of another workspace, then one **Open in ⎇ <name>** per other open workspace.
    pub fn tab_workspace_rows(&self, kind: &PanelKind, cx: &App) -> Vec<(String, TabWorkspaceRow)> {
        let Some(item) = kind.item_key() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if self.item_branch_mark(item, cx).is_some() {
            rows.push(("Follow".to_string(), TabWorkspaceRow::Follow));
        }
        for (root, name) in self.item_open_in_targets(item, cx) {
            rows.push((
                format!("Open in \u{2387} {name}"),
                TabWorkspaceRow::OpenIn(root),
            ));
        }
        for (root, name) in self.item_compare_targets(item, cx) {
            rows.push((
                format!("Compare with \u{2387} {name}"),
                TabWorkspaceRow::Compare(root),
            ));
        }
        rows
    }

    /// The workspaces a project file's tab offers **Compare with ⎇ …** for. A tab of the
    /// workspace on screen offers every other open workspace. A tab of another workspace offers
    /// the one on screen only, because the compare tab sits in the shown workspace's editor.
    pub fn item_compare_targets(&self, item: &ItemKey, cx: &App) -> Vec<(ProjectId, String)> {
        let (Some(shown), Some(from)) = (self.project(cx), self.item_root(item, cx)) else {
            return Vec::new();
        };
        let (_, subject) = crate::state::editor::from_tab_key(&item.tab);
        if item.is_doc() || item.is_store_query() || subject != Subject::File {
            return Vec::new();
        }
        if from != shown {
            return vec![(shown, self.root_label(shown, cx))];
        }
        self.compare_targets(cx)
    }

    /// The other open workspaces of the project on screen, with their branch: what a file of the
    /// shown workspace can be compared with.
    pub fn compare_targets(&self, cx: &App) -> Vec<(ProjectId, String)> {
        let Some(shown) = self.project(cx) else {
            return Vec::new();
        };
        self.open_roots(shown, cx)
            .into_iter()
            .filter(|root| *root != shown)
            .map(|root| (root, self.root_label(root, cx)))
            .collect()
    }

    /// Act on one of [`Self::tab_workspace_rows`].
    pub fn pick_tab_workspace_row(
        &mut self,
        kind: &PanelKind,
        row: TabWorkspaceRow,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = kind.item_key().cloned() else {
            return;
        };
        match row {
            TabWorkspaceRow::Follow => self.follow_item(&item, cx),
            TabWorkspaceRow::OpenIn(root) => self.open_item_in_workspace(&item, root, cx),
            TabWorkspaceRow::Compare(root) => {
                let path = crate::state::editor::from_tab_key(&item.tab).0;
                // A tab of another workspace compares that workspace with the one on screen.
                let other = match item.workspace {
                    Some(from) if Some(root) == self.project(cx) => from,
                    _ => root,
                };
                self.open_compare(path, other, cx);
            }
        }
    }

    /// **Open in ⎇ …**: open the same path as a tab of this arrangement that reads from another
    /// open workspace. The root's editor holds the buffer, so it reads and saves there.
    pub fn open_item_in_workspace(
        &mut self,
        item: &ItemKey,
        root: ProjectId,
        cx: &mut Context<Self>,
    ) {
        let path = crate::state::editor::from_tab_key(&item.tab).0;
        if self.project(cx) == Some(root) {
            self.select_file(path, cx);
            return;
        }
        if !self.ensure_item_root(root, cx) {
            return;
        }
        self.read_in_root(root, &path, cx);
        let kind = PanelKind::Item(ItemKey::in_workspace(tab_key(&path, Subject::File), root));
        match self.panels.contains_key(&kind) {
            true => self.pending_panels.push(PanelEdit::Reveal(kind)),
            false => self.pending_panels.push(PanelEdit::Open(kind)),
        }
        cx.notify();
    }

    /// **Follow**: re-point a tab that reads from another workspace to the same path in the
    /// workspace on screen. A path the shown tree lists as absent is refused with a toast.
    pub fn follow_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        let path = crate::state::editor::from_tab_key(&item.tab).0;
        let absent = self.open_project(cx).is_some_and(|open| {
            crate::state::explorer::is_listed_absent(&open.explorer.root, &path)
        });
        if absent {
            let shown = self
                .project(cx)
                .map(|root| self.root_label(root, cx))
                .unwrap_or_default();
            self.toast(
                crate::state::settings::Status::Error,
                &format!("Follow failed: {path} is not in \u{2387} {shown}"),
                cx,
            );
            return;
        }
        self.item_facets.remove(item);
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::Item(item.clone())));
        self.select_file(path, cx);
    }

    /// **Hide** a tab that reads from another workspace. The buffer stays in that workspace's
    /// editor, so a later **Open in ⎇ …** shows it again with its edits.
    pub fn hide_foreign_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        self.item_facets.remove(item);
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::Item(item.clone())));
        cx.notify();
    }

    /// **Close** a tab that reads from another workspace, and drop the buffer that workspace held
    /// for it. A buffer that is a tab of that workspace too stays. A buffer with unsaved edits is
    /// refused with a toast.
    pub fn close_foreign_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        let Some(root) = item.workspace else {
            return;
        };
        if self.item_unsaved(item, cx) {
            let path = crate::state::editor::from_tab_key(&item.tab).0;
            self.toast(
                crate::state::settings::Status::Error,
                &format!("Close failed: {path} has unsaved changes. Save it, or hide the tab."),
                cx,
            );
            return;
        }
        if let Some(open) = self.projects.get_mut(&root)
            && let Some(at) = open.editor.index_of_key(&item.tab)
            && open.editor.open[at].backing
        {
            open.editor.close(at);
        }
        self.hide_foreign_item(item, cx);
    }

    /// Write a tab that reads from another workspace back to that workspace's folder. A buffer
    /// that cannot be written says why, as the shown workspace's save does.
    pub fn save_foreign_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        let Some(root) = item.workspace else {
            return;
        };
        // A ⌘S that does nothing looks like a save, so every refusal says why.
        let path = crate::state::editor::from_tab_key(&item.tab).0;
        let Some(file) = self.item_file(item, cx) else {
            let name = self.root_label(root, cx);
            self.toast(
                crate::state::settings::Status::Error,
                &format!("Save failed: {path} is not open in \u{2387} {name}"),
                cx,
            );
            return;
        };
        if let Some(refusal) = file.save_refusal() {
            let refusal = refusal.to_string();
            self.toast(
                crate::state::settings::Status::Error,
                &format!("Save failed: {refusal}"),
                cx,
            );
            return;
        }
        let Some(buffer) = file.buffer() else {
            self.toast(
                crate::state::settings::Status::Error,
                &format!("Save failed: {path} has no text to write"),
                cx,
            );
            return;
        };
        let text = buffer.read(cx).value().to_string();
        let (path, expected, guest) = (file.path.clone(), file.version(), file.guest);
        let bytes = file.file_bytes(text.clone());
        if let Some(file) = self
            .projects
            .get_mut(&root)
            .and_then(|open| open.editor.find_mut(&path))
        {
            file.mark_saving(text);
        }
        self.send_file_write(root, guest, path, bytes, expected);
        cx.notify();
    }

    /// Open a root in the background so a tab can read from it: a workspace of a project this
    /// window holds. `false` when the window cannot open it.
    pub(super) fn ensure_item_root(&mut self, root: ProjectId, cx: &mut Context<Self>) -> bool {
        if self.projects.contains_key(&root) {
            return true;
        }
        let registry = WindowRegistry::read(cx);
        let held =
            registry.project(root).is_some() && registry.shown_root(self.window_id, root).is_some();
        if !held {
            return false;
        }
        self.open_root(root, cx);
        self.background_roots.insert(root);
        true
    }

    /// Open `path` in a root's editor without a panel, and ask the host for its bytes. A path the
    /// editor holds already is left as it is. The new buffer is a backing buffer
    /// (`OpenFile::backing`), not a tab of that root.
    fn read_in_root(&mut self, root: ProjectId, path: &str, cx: &mut Context<Self>) {
        let markdown_open = self.markdown_open(path, cx);
        let Some(open) = self.projects.get_mut(&root) else {
            return;
        };
        if open.editor.index_of(path).is_some() {
            return;
        }
        let at = open.editor.open_pending(path, markdown_open);
        open.editor.open[at].backing = true;
        self.bus.send(Message::ReadProjectFile {
            project_id: root,
            rel_path: path.to_string(),
            max_bytes: Some(MAX_FILE_BYTES),
        });
    }

    /// Give every tab that reads from another workspace its root and its buffer: a restored
    /// arrangement names them before either is open. Runs each frame before the panel edits.
    pub(super) fn settle_foreign_items(&mut self, cx: &mut Context<Self>) {
        // A tab whose close is queued would read its buffer back after Close dropped it.
        let closing = |kind: &PanelKind| {
            self.pending_panels
                .iter()
                .any(|edit| matches!(edit, PanelEdit::Close(closed) if closed == kind))
        };
        let foreign: Vec<ItemKey> = self
            .panels
            .keys()
            .filter(|kind| !closing(kind))
            .filter_map(|kind| kind.item_key())
            .filter(|item| item.is_foreign())
            .cloned()
            .collect();
        for item in foreign {
            let Some(root) = item.workspace else {
                continue;
            };
            let ready = self
                .projects
                .get(&root)
                .is_some_and(|open| open.editor.index_of_key(&item.tab).is_some());
            if ready || !self.ensure_item_root(root, cx) {
                continue;
            }
            let path = crate::state::editor::from_tab_key(&item.tab).0;
            self.read_in_root(root, &path, cx);
        }
    }

    // ── the compare facet (§11) ─────────────────────────────────────

    /// **Compare with ⎇ …**: open a diff of a file of the workspace on screen against the same
    /// path in another open workspace. The tab sits in the shown workspace's editor. The window
    /// reads both files and computes the diff itself (`settle_compares`).
    pub fn open_compare(&mut self, path: String, other: ProjectId, cx: &mut Context<Self>) {
        let Some(shown) = self.project(cx) else {
            return;
        };
        if other == shown || !self.ensure_item_root(other, cx) {
            return;
        }
        // The shown side is the file's own tab, opened if it is not open yet.
        let held = self
            .projects
            .get(&shown)
            .is_some_and(|open| open.editor.index_of(&path).is_some());
        if !held {
            self.select_file(path.clone(), cx);
        }
        self.read_in_root(other, &path, cx);
        let subject = Subject::Compare(other);
        let key = tab_key(&path, subject);
        let Some(open) = self.projects.get_mut(&shown) else {
            return;
        };
        let fresh = open.editor.index_of_key(&key).is_none();
        if fresh {
            open.editor.open.push(OpenFile::pending_on(&path, subject));
        }
        open.editor.active = open.editor.index_of_key(&key).unwrap_or(0);
        let kind = PanelKind::item(key);
        match fresh {
            true => self.pending_panels.push(PanelEdit::Open(kind)),
            false => self.pending_panels.push(PanelEdit::Reveal(kind)),
        }
        self.remember(shown, cx);
        cx.notify();
    }

    /// Fill every compare tab that waits: once both workspaces hold the file, the diff is the
    /// other workspace's text against the shown one's. A side that is not read yet is asked for.
    /// A side that failed fails the tab with its reason. Runs each frame before the panel edits.
    pub(super) fn settle_compares(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.project(cx) else {
            return;
        };
        let waiting: Vec<(String, ProjectId)> = self
            .projects
            .get(&shown)
            .map(|open| {
                open.editor
                    .open
                    .iter()
                    .filter(|file| file.is_loading())
                    .filter_map(|file| match file.subject {
                        Subject::Compare(other) => Some((file.path.clone(), other)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (path, other) in waiting {
            let old = self.compare_side(other, &path, cx);
            let new = self.compare_side(shown, &path, cx);
            let outcome = match (old, new) {
                (Some(Ok(old)), Some(Ok(new))) => Ok(crate::devtools::diff::line_diff(&old, &new)),
                (Some(Err(reason)), _) | (_, Some(Err(reason))) => Err(reason),
                (old, new) => {
                    let mut closed = None;
                    for (root, side) in [(other, &old), (shown, &new)] {
                        if side.is_none() {
                            match self.ensure_item_root(root, cx) {
                                true => self.read_in_root(root, &path, cx),
                                false => closed = Some(root),
                            }
                        }
                    }
                    // A workspace the window cannot open never answers: the tab fails.
                    match closed {
                        Some(root) => Err(format!(
                            "\u{2387} {} is not open",
                            self.root_label(root, cx)
                        )),
                        None => continue,
                    }
                }
            };
            let key = tab_key(&path, Subject::Compare(other));
            if let Some(file) = self
                .projects
                .get_mut(&shown)
                .and_then(|open| open.editor.find_key_mut(&key))
            {
                match outcome {
                    Ok(diff) => file.attach_diff(diff),
                    Err(reason) => file.set_failed(format!("Compare failed: {reason}")),
                }
            }
            cx.notify();
        }
    }

    /// One side of a compare: the text a root's editor holds for a path. `None` while the root's
    /// editor does not hold it or waits for its bytes. An error says why it has no text.
    fn compare_side(
        &self,
        root: ProjectId,
        path: &str,
        cx: &App,
    ) -> Option<Result<String, String>> {
        let file = self
            .projects
            .get(&root)?
            .editor
            .find_key(&tab_key(path, Subject::File))?;
        let label = || self.root_label(root, cx);
        match &file.body {
            crate::state::editor::FileBody::Loading => None,
            crate::state::editor::FileBody::Text { state, .. } => {
                Some(Ok(state.read(cx).value().to_string()))
            }
            crate::state::editor::FileBody::Failed(reason) => {
                Some(Err(format!("{path} in \u{2387} {}: {reason}", label())))
            }
            _ => Some(Err(format!("{path} in \u{2387} {} is not text", label()))),
        }
    }

    // ── workspaces as roots (§11) ───────────────────────────────────

    /// The roots the Explorer lens draws a files section for: every open workspace of the project
    /// on screen, the shown one first, while there are two or more. Empty otherwise, and in every
    /// other lens, where the explorer stays as it was.
    pub fn explorer_workspace_roots(&self, cx: &App) -> Vec<ProjectId> {
        if self.workbench.rail_mode != crate::state::RailMode::EXPLORER {
            return Vec::new();
        }
        let Some(shown) = self.project(cx) else {
            return Vec::new();
        };
        let mut roots = self.open_roots(shown, cx);
        if roots.len() < 2 {
            return Vec::new();
        }
        roots.retain(|root| *root != shown);
        roots.insert(0, shown);
        roots
    }

    /// The file tree of one open root, for another workspace's section of the Explorer lens.
    pub fn root_explorer(&self, root: ProjectId) -> Option<&ExplorerState> {
        self.projects.get(&root).map(|open| &open.explorer)
    }

    /// Fold or unfold one workspace's section of the Explorer lens.
    pub fn toggle_workspace_fold(&mut self, root: ProjectId, cx: &mut Context<Self>) {
        if !self.workbench.folded_workspaces.remove(&root) {
            self.workbench.folded_workspaces.insert(root);
        }
        cx.notify();
    }

    /// Open or shut a folder in the section of a workspace that is not on screen, asking the host
    /// what is inside it the first time. That section draws no filter.
    pub fn toggle_folder_in(&mut self, root: ProjectId, path: String, cx: &mut Context<Self>) {
        let Some(open) = self.projects.get_mut(&root) else {
            return;
        };
        open.explorer.set_cursor(&path);
        if open.explorer.toggle_drawn(&path, "") == crate::state::Toggle::Listing {
            open.explorer.set_loading(&path, true);
            self.bus.send(Message::ProjectTree {
                project_id: root,
                rel_path: path,
                depth: EXPAND_DEPTH,
                prefetch: false,
            });
        }
        cx.notify();
    }

    /// A press on a file row of another workspace's section: a tab that reads from it.
    pub fn open_in_workspace_section(
        &mut self,
        root: ProjectId,
        path: String,
        cx: &mut Context<Self>,
    ) {
        self.open_item_in_workspace(&ItemKey::new(tab_key(&path, Subject::File)), root, cx);
    }

    /// Raise the right-click menu on a row of another workspace's section.
    pub fn open_workspace_row_menu(
        &mut self,
        root: ProjectId,
        path: String,
        at: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        self.workbench.workspace_row_menu = Some((root, path, at));
        cx.notify();
    }

    /// Take the menu of a workspace section's row down.
    pub fn dismiss_workspace_row_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.workspace_row_menu = None;
        cx.notify();
    }

    /// What the menu on a row of another workspace's section offers: Open and **Compare with ⎇
    /// <shown>** on a file, nothing on a folder.
    pub fn workspace_row_menu_rows(&self, cx: &App) -> Vec<(String, WorkspaceRowAction)> {
        let Some((root, path, _)) = &self.workbench.workspace_row_menu else {
            return Vec::new();
        };
        let is_file = self.projects.get(root).is_some_and(|open| {
            crate::state::explorer::node_of(&open.explorer.root, path)
                .is_some_and(|node| matches!(node.kind, crate::state::NodeKind::File))
        });
        let Some(shown) = self.project(cx).filter(|_| is_file) else {
            return Vec::new();
        };
        vec![
            ("Open".to_string(), WorkspaceRowAction::Open),
            (
                format!("Compare with \u{2387} {}", self.root_label(shown, cx)),
                WorkspaceRowAction::CompareWithShown,
            ),
        ]
    }

    /// Act on one row of [`Self::workspace_row_menu_rows`].
    pub fn pick_workspace_row_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let rows = self.workspace_row_menu_rows(cx);
        let Some((root, path, _)) = self.workbench.workspace_row_menu.take() else {
            return;
        };
        match rows.get(index).map(|(_, action)| *action) {
            Some(WorkspaceRowAction::Open) => self.open_in_workspace_section(root, path, cx),
            Some(WorkspaceRowAction::CompareWithShown) => self.open_compare(path, root, cx),
            None => cx.notify(),
        }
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
                item: None,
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
                item: None,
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
