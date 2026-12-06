//! Workspaces as the window holds them (D254): the workspace menu, the New
//! workspace dialog and the Remove dialog.
//!
//! A workspace is a folder plus a branch. The main one is the project itself; a linked one is a git
//! worktree with an id of its own. The host owns every git operation, and this module holds only
//! what the window asked and what it was answered. No path is composed here: a row's path is the
//! host's label.

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::workspace::{
    BranchDelete, BranchSpec, WorkspaceRecord, WorkspaceRefusal, WorkspaceRow,
};

/// Where the workspace menu is open: for which project, at which point, and whether it opens
/// upward (from the status bar) or downward (from the explorer header).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkspaceMenu {
    pub project: ProjectId,
    pub at: (f32, f32),
    pub up: bool,
}

/// Which branch a new workspace checks out (D251).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchMode {
    /// A new branch, made at a base.
    New,
    /// A branch that exists already.
    Existing,
    /// A detached head at a branch or a commit.
    Detached,
}

impl BranchMode {
    pub fn all() -> [BranchMode; 3] {
        [BranchMode::New, BranchMode::Existing, BranchMode::Detached]
    }

    pub fn label(self) -> &'static str {
        match self {
            BranchMode::New => "New branch",
            BranchMode::Existing => "Existing branch",
            BranchMode::Detached => "Detached",
        }
    }
}

/// The New workspace dialog. The two text fields are the window's `InputState`s; this holds what
/// is not typed.
#[derive(Clone, Debug, PartialEq)]
pub struct NewWorkspaceForm {
    /// The owner project.
    pub project: ProjectId,
    pub mode: BranchMode,
    /// The branch picked in `Existing` mode.
    pub existing: Option<String>,
    /// The host's last refusal, shown inline.
    pub error: Option<WorkspaceRefusal>,
    /// A `CreateWorkspace` is on its way and not answered yet.
    pub busy: bool,
}

impl NewWorkspaceForm {
    pub fn new(project: ProjectId) -> Self {
        Self {
            project,
            mode: BranchMode::New,
            existing: None,
            error: None,
            busy: false,
        }
    }

    /// The spec the dialog sends, from the two typed fields: `name` is the new branch's name in
    /// `New` mode, the branch in `Existing` mode when no list was available, and the ref in
    /// `Detached` mode. `None` while something required is empty.
    pub fn spec(&self, name: &str, base: &str) -> Option<BranchSpec> {
        let name = name.trim();
        let base = base.trim();
        match self.mode {
            BranchMode::New => (!name.is_empty()).then(|| BranchSpec::New {
                name: name.to_string(),
                base: (!base.is_empty()).then(|| base.to_string()),
            }),
            BranchMode::Existing => self
                .existing
                .clone()
                .or_else(|| (!name.is_empty()).then(|| name.to_string()))
                .map(|name| BranchSpec::Existing { name }),
            BranchMode::Detached => (!name.is_empty()).then(|| BranchSpec::Detached {
                at: name.to_string(),
            }),
        }
    }
}

/// The Remove dialog (D251).
#[derive(Clone, Debug, PartialEq)]
pub struct RemoveWorkspaceForm {
    pub project: ProjectId,
    pub workspace: ProjectId,
    /// *Delete branch if merged into `<base>`*.
    pub delete_branch: bool,
    /// *Delete even if not merged*. Only offered when the branch is not merged.
    pub force: bool,
    pub error: Option<WorkspaceRefusal>,
    pub busy: bool,
}

impl RemoveWorkspaceForm {
    /// The dialog for one workspace row: the branch box is ticked when the branch is merged.
    pub fn new(project: ProjectId, row: &WorkspaceRow) -> Option<Self> {
        Some(Self {
            project,
            workspace: row.id?,
            delete_branch: row.merged && row.branch.is_some(),
            force: false,
            error: None,
            busy: false,
        })
    }

    /// What Remove does with the branch.
    pub fn branch_delete(&self) -> BranchDelete {
        match (self.delete_branch, self.force) {
            (false, _) => BranchDelete::Keep,
            (true, false) => BranchDelete::IfMerged,
            (true, true) => BranchDelete::Force,
        }
    }
}

/// A row's branch as the window prints it: the branch, or `<head> (detached)`.
pub fn branch_label(row: &WorkspaceRow) -> String {
    match &row.branch {
        Some(branch) => branch.clone(),
        None if row.head.is_empty() => "detached".to_string(),
        None => format!("{} (detached)", row.head),
    }
}

/// A bound workspace's branch as the window prints it: the live branch from the host's last row,
/// else the record's branch, else its name.
pub fn record_branch(record: &WorkspaceRecord, rows: &[WorkspaceRow]) -> String {
    rows.iter()
        .find(|row| row.id == Some(record.id))
        .map(branch_label)
        .or_else(|| record.branch.clone())
        .unwrap_or_else(|| record.name.clone())
}

/// `<branch>-<n>` with the lowest `n` from 2 that no branch takes (D251's *New branch from its tip*).
pub fn next_branch_name(branch: &str, taken: impl Fn(&str) -> bool) -> String {
    (2..)
        .map(|n| format!("{branch}-{n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| format!("{branch}-2"))
}

/// The branch a task's **Create workspace** asks for: `kubiq/<key-or-short-id>-<slug(title)>`.
/// The short id is the last six characters of the task's id. The title part is cut at 40
/// characters, so a long title does not make a long folder name.
pub fn task_branch(key: Option<&str>, id: TaskId, title: &str) -> String {
    kubiq_proto::workspace::task_branch(key, id, title)
}

/// The hand-off line of a linked workspace: `<branch> · N ahead, M behind <base> · clean` (§3).
pub fn handoff_line(row: &WorkspaceRow) -> String {
    let mut parts = vec![branch_label(row)];
    if let (Some((ahead, behind)), Some(base)) = (row.ahead_behind, row.base.as_ref()) {
        parts.push(format!("{ahead} ahead, {behind} behind {base}"));
    }
    parts.push(match row.changes {
        Some(0) => "clean".to_string(),
        Some(1) => "1 change".to_string(),
        Some(n) => format!("{n} changes"),
        None => "changes not counted".to_string(),
    });
    parts.join(" \u{b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_name_skips_the_taken_ones() {
        let taken = ["main-2".to_string(), "main-3".to_string()];
        assert_eq!(
            next_branch_name("main", |n| taken.iter().any(|t| t == n)),
            "main-4"
        );
    }

    #[test]
    fn the_handoff_line_says_ahead_behind_and_changes() {
        let row = WorkspaceRow {
            branch: Some("feat/x".into()),
            base: Some("main".into()),
            ahead_behind: Some((4, 1)),
            changes: Some(0),
            ..Default::default()
        };
        assert_eq!(
            handoff_line(&row),
            "feat/x \u{b7} 4 ahead, 1 behind main \u{b7} clean"
        );
    }

    #[test]
    fn a_task_branch_takes_the_key_and_the_title() {
        let id = TaskId::generate();
        assert_eq!(
            task_branch(Some("T-12"), id, "Fix the login form!"),
            "kubiq/T-12-fix-the-login-form"
        );
        let short = task_branch(None, id, "x");
        assert!(short.starts_with("kubiq/") && short.ends_with("-x"));
        assert_eq!(short.len(), "kubiq/".len() + 6 + 2);
    }

    #[test]
    fn a_new_branch_needs_a_name_and_takes_an_optional_base() {
        let form = NewWorkspaceForm::new(ProjectId::generate());
        assert_eq!(form.spec(" ", "main"), None);
        assert_eq!(
            form.spec("feat/a", ""),
            Some(BranchSpec::New {
                name: "feat/a".into(),
                base: None
            })
        );
    }
}
