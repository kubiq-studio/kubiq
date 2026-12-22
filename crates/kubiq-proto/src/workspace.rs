//! Workspaces: a folder plus a branch, owned by a project (D249).
//!
//! Every project has one workspace already, its main working directory, which is implicit and
//! addressed by the project's own id. A project may add more, each a git linked worktree, recorded
//! on its [`crate::projects::ProjectRecord::workspaces`]. A linked workspace is addressed by an id of
//! the [`ProjectId`] type, so the rooted families (files, search, index, watch, git, panes,
//! conversations, view state) take it unchanged. The data families (tasks, missions, KB, DB, trust)
//! key on the owner, `project_of(id)` (D250): the host rewrites a workspace id to its owner on every
//! message [`crate::messages::Message::is_project_data`] names, and the window hands such a message
//! to every open workspace of the project.

use serde::{Deserialize, Serialize};

use crate::ids::{ProjectId, TaskId};

/// One linked workspace of a project, as the catalogue records it. The main workspace has no
/// record: it is the project itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    /// Minted by the host. The root id the rooted messages carry.
    pub id: ProjectId,
    /// The display name. Also git's worktree name.
    pub name: String,
    /// Host-resolved, like [`crate::projects::ProjectRecord::path`]: a label to the interface.
    pub path: String,
    /// The branch checked out there when the record was written. `None` is a detached head (D251).
    /// The live branch comes from git in [`WorkspaceRow::branch`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The ref it was branched from, for ahead/behind and the hand-off row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default)]
    pub origin: WorkspaceOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<WorkspaceBinding>,
    /// The work item it was made for, at a project provider. Beside `binding`, because an item
    /// can have a workspace and no Kubiq task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<crate::providers::ItemRef>,
}

/// Who made the worktree behind a workspace. Remove asks once more for an adopted one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOrigin {
    /// Kubiq ran `worktree add`.
    #[default]
    Created,
    /// Made by hand or by another tool, and recorded from `git worktree list`.
    Adopted,
}

/// What a workspace was made for. The binding lives on the workspace, never on the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBinding {
    Mission(TaskId),
    Task(TaskId),
}

/// Which branch a new workspace checks out (D251).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchSpec {
    /// Create `name` at `base` (default: the main workspace's current branch).
    New { name: String, base: Option<String> },
    /// Check out a branch that exists. Refused when another workspace holds it.
    Existing { name: String },
    /// A detached head at `at` (a branch name or a commit).
    Detached { at: String },
}

impl BranchSpec {
    /// The name the workspace and its folder take from this spec.
    pub fn label(&self) -> &str {
        match self {
            BranchSpec::New { name, .. } | BranchSpec::Existing { name } => name,
            BranchSpec::Detached { at } => at,
        }
    }
}

/// A workspace to create before a start (D252): [`crate::messages::Message::StartConversation`]'s
/// `workspace` field and [`crate::messages::Message::CreateWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWorkspace {
    pub branch: BranchSpec,
    #[serde(default)]
    pub binding: Option<WorkspaceBinding>,
    /// The work item it was made for, at a project provider. Beside `binding`, because an item
    /// can have a workspace and no Kubiq task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<crate::providers::ItemRef>,
}

/// What Remove does with the workspace's branch (D251).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchDelete {
    #[default]
    Keep,
    /// Delete it only when it is merged into the workspace's base.
    IfMerged,
    /// Delete it even when it is not merged. The dialog asks for a second tick.
    Force,
}

/// One row of [`crate::messages::Message::Workspaces`]: a workspace, or a worktree git knows and
/// Kubiq has not opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRow {
    /// `None` for an unadopted worktree. The main workspace's id is the project's.
    pub id: Option<ProjectId>,
    pub name: String,
    /// The folder, as a label.
    pub path: String,
    /// The branch checked out now. `None` is a detached head.
    pub branch: Option<String>,
    /// The short commit id of `HEAD`.
    pub head: String,
    /// The main workspace: the project's own folder.
    pub main: bool,
    pub locked: bool,
    pub prunable: bool,
    /// The record's folder is gone.
    pub missing: bool,
    /// Uncommitted changes, `None` when they could not be counted.
    pub changes: Option<u32>,
    /// The ref ahead/behind is counted against: the record's base, or the main workspace's branch.
    pub base: Option<String>,
    /// Commits ahead of and behind `base`.
    pub ahead_behind: Option<(u32, u32)>,
    /// Every commit of the branch is reachable from `base`.
    pub merged: bool,
    /// The branch changed files under `.kubiq/` since it left `base` (D250).
    pub kubiq_changed: bool,
    pub origin: WorkspaceOrigin,
    pub binding: Option<WorkspaceBinding>,
    /// The work item it was made for, at a project provider. Beside `binding`, because an item
    /// can have a workspace and no Kubiq task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<crate::providers::ItemRef>,
    /// Panes and conversations running there now.
    pub live: u32,
}

/// Why the host refused a workspace operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceRefusal {
    BranchExists(String),
    /// The branch is checked out in another workspace. `id` is set when that one is a Kubiq
    /// workspace, so the dialog can offer **Switch to it**.
    CheckedOutIn {
        branch: String,
        workspace: String,
        id: Option<ProjectId>,
    },
    PathOccupied(String),
    Uncommitted(u32),
    /// A pane or a conversation runs there.
    Live(u32),
    /// The branch is not merged and the remove did not force.
    NotMerged(String),
    /// A drone-served project. Workspaces are local only for now.
    Remote,
    NotARepository,
    NoSuchWorkspace,
    Git(String),
}

impl std::fmt::Display for WorkspaceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BranchExists(name) => write!(f, "A branch named {name} exists already."),
            Self::CheckedOutIn {
                branch, workspace, ..
            } => write!(
                f,
                "{branch} is checked out in {workspace}. Git does not check out one branch twice."
            ),
            Self::PathOccupied(path) => write!(f, "The folder {path} exists and is not empty."),
            Self::Uncommitted(n) => write!(f, "The workspace has {n} uncommitted changes."),
            Self::Live(n) => write!(f, "{n} agents or terminals run in the workspace."),
            Self::NotMerged(branch) => write!(f, "{branch} is not merged."),
            Self::Remote => write!(f, "Workspaces are not available on a remote project."),
            Self::NotARepository => write!(f, "The project folder is not a git repository."),
            Self::NoSuchWorkspace => write!(f, "The workspace does not exist."),
            Self::Git(reason) => write!(f, "{reason}"),
        }
    }
}

/// The folder name for a branch: `/` becomes `-`, and anything outside `[A-Za-z0-9._-]` becomes
/// `-` (D251).
pub fn slug(branch: &str) -> String {
    let s: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').trim_start_matches('.').to_string();
    if s.is_empty() {
        "workspace".to_string()
    } else {
        s
    }
}

/// The longest title part a workspace branch takes.
const BRANCH_TITLE_MAX: usize = 40;

/// The title part of a workspace branch: `slug(title)`, lowercase, cut at
/// [`BRANCH_TITLE_MAX`] characters. Empty when the slug is `workspace`, the slug of a title with
/// nothing to slug.
fn branch_title(title: &str) -> String {
    let cut: String = slug(&title.to_lowercase())
        .chars()
        .take(BRANCH_TITLE_MAX)
        .collect();
    match cut.trim_end_matches(['-', '.']) {
        "workspace" => String::new(),
        title => title.to_string(),
    }
}

/// The branch of a mission's workspace: `kubiq/<slug(title)>`. The slug is lowercase and cut at
/// 40 characters. A title whose slug is `workspace` gives `kubiq/workspace`, and the host adds a
/// short id to it, so two such missions do not share a branch.
pub fn mission_branch(title: &str) -> String {
    match branch_title(title) {
        title if title.is_empty() => "kubiq/workspace".to_string(),
        title => format!("kubiq/{title}"),
    }
}

/// The branch of a task's workspace: `kubiq/<key-or-short-id>-<slug(title)>`. The short id is
/// the last six characters of the task's id, lowercase. The title part is lowercase and cut at
/// 40 characters, so a long title does not make a long folder name. The host and the window
/// both call this, so they name a task's branch the same.
pub fn task_branch(key: Option<&str>, id: TaskId, title: &str) -> String {
    let id = id.to_string();
    let tag = match key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => slug(key),
        None => id[id.len().saturating_sub(6)..].to_lowercase(),
    };
    match branch_title(title) {
        title if title.is_empty() => format!("kubiq/{tag}"),
        title => format!("kubiq/{tag}-{title}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_branch_takes_the_key_or_the_short_id_and_the_title() {
        let id = TaskId::generate();
        assert_eq!(
            task_branch(Some("T-12"), id, "Fix the login form!"),
            "kubiq/T-12-fix-the-login-form"
        );
        let text = id.to_string();
        let short = text[text.len() - 6..].to_lowercase();
        assert_eq!(task_branch(None, id, "Fix"), format!("kubiq/{short}-fix"));
        assert_eq!(task_branch(Some("  "), id, "!!"), format!("kubiq/{short}"));
        let long = task_branch(Some("K"), id, &"a".repeat(60));
        assert_eq!(long, format!("kubiq/K-{}", "a".repeat(40)));
    }

    #[test]
    fn a_mission_branch_is_the_lowercase_slug_of_its_title() {
        assert_eq!(mission_branch("Ship the auth flow"), "kubiq/ship-the-auth-flow");
        assert_eq!(mission_branch("???"), "kubiq/workspace");
        assert_eq!(mission_branch("Workspace"), "kubiq/workspace");
    }

    #[test]
    fn slug_turns_slashes_into_dashes() {
        assert_eq!(slug("feat/auth"), "feat-auth");
        assert_eq!(slug("kubiq/T-12 fix"), "kubiq-T-12-fix");
        assert_eq!(slug("/"), "workspace");
    }
}
