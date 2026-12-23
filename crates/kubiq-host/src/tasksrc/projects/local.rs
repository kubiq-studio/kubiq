//! What this machine knows about the work on an item: the branches, the workspaces, the links in
//! `tasksrc.toml`, and the open pull requests that were read.
//!
//! The activity of an item is derived from these on each answer. Only a hand-made link is stored.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use git2::{BranchType, Repository};
use kubiq_proto::ids::{BindingId, ProjectId, TaskId};
use kubiq_proto::providers::{Activity, Evidence, ItemLink, ItemRef, PullRow, Right, Setup, Way};
use kubiq_proto::tasksrc::{Binding, RemoteItem};
use kubiq_proto::workspace::{WorkspaceBinding, WorkspaceRecord, slug};

use crate::repos::lend::Lent;
use crate::tasksrc::store::TasksrcFile;

pub struct Local {
    pub project: ProjectId,
    pub main: PathBuf,
    /// The branch of the main workspace.
    pub main_branch: Option<String>,
    /// The linked workspaces that have a folder, each with the branch it is on now.
    pub workspaces: Vec<WorkspaceRecord>,
    pub branches: Vec<String>,
    /// The branches of the remotes, without the name of the remote.
    pub remote_branches: Vec<String>,
    pub file: TasksrcFile,
    /// The tasks that exist. A link to any other one is stale.
    pub tasks: HashSet<TaskId>,
    /// The open pull requests, each with its provider. `here` is false for a repository that this
    /// project is not a checkout of.
    pub pulls: Vec<Open>,
    /// The repositories that this project is a checkout of, by the id of their provider.
    pub repos: HashSet<String>,
    /// Whether this project can open a pull request at all.
    pub open_pull: Right,
}

pub struct Open {
    pub provider: BindingId,
    pub row: PullRow,
    pub here: bool,
}

impl Local {
    /// The work on one item. The first evidence that answers wins, in the order of [`Evidence`],
    /// with one exception: a link that a person made wins over a guess from a branch name.
    pub fn activity(&self, binding: &Binding, item: &RemoteItem) -> Activity {
        let at = ItemRef {
            provider: binding.id,
            item: item.id.clone(),
        };
        let link = self
            .file
            .link_of(&at)
            .filter(|row| self.tasks.contains(&row.task));
        let task = link.map(|row| row.task);
        let bound = self.workspaces.iter().find(|held| {
            held.item.as_ref() == Some(&at)
                || task.is_some_and(|id| held.binding == Some(WorkspaceBinding::Mission(id)))
        });
        let linked = item.facts.links.iter().find_map(|link| match link {
            ItemLink::Pull { repo, number } => self
                .pulls
                .iter()
                .find(|one| one.row.repo == *repo && one.row.number == *number),
            _ => None,
        });
        let found = bound
            .and_then(|held| Some((held.branch.clone()?, Evidence::Bound)))
            .or_else(|| {
                let (branch, _, evidence) = self.shared_branch(binding, item)?;
                Some((branch, evidence))
            })
            .or_else(|| Some((self.file.branch_of(&at)?.to_string(), Evidence::Manual)))
            .or_else(|| {
                self.branches
                    .iter()
                    .chain(&self.remote_branches)
                    .find(|name| names(&binding.setup, name, item))
                    .map(|name| (name.clone(), Evidence::Guess))
            });
        let (branch, evidence) = match found {
            Some((branch, evidence)) => (Some(plain(&branch).to_string()), Some(evidence)),
            None => (None, None),
        };
        // The pull request that the provider links is shown wherever its branch is.
        let pull = linked.map(|one| &one.row);
        let workspace = bound
            .map(|held| held.id)
            .or_else(|| self.holder(branch.as_deref()?));
        let pull = pull.cloned().or_else(|| {
            let branch = branch.as_deref()?;
            self.pulls
                .iter()
                .find(|one| one.here && plain(&one.row.source) == branch)
                .map(|one| one.row.clone())
        });
        Activity {
            workspace,
            branch,
            evidence,
            pull,
            task,
            way: link
                .map(|row| row.way)
                .or_else(|| workspace.map(|_| Way::Live)),
            summary: None,
        }
    }

    /// The branch that the provider or a pull request names for an item, with the repository that
    /// it is in. A branch of another repository or of a fork can have the name of one here, so it
    /// is no evidence.
    pub fn shared_branch(
        &self,
        binding: &Binding,
        item: &RemoteItem,
    ) -> Option<(String, String, Evidence)> {
        let pulls = || {
            self.pulls
                .iter()
                .filter(|one| one.here && !is_fork(&one.row.source))
                .map(|one| &one.row)
        };
        let of = |row: &PullRow, evidence| {
            Some((plain(&row.source).to_string(), row.repo.clone(), evidence))
        };
        item.facts
            .links
            .iter()
            .find_map(|link| match link {
                ItemLink::Pull { repo, number } => of(
                    pulls().find(|row| row.repo == *repo && row.number == *number)?,
                    Evidence::Linked,
                ),
                ItemLink::Branch { repo, name } if self.repos.contains(repo) => {
                    Some((plain(name).to_string(), repo.clone(), Evidence::Linked))
                }
                _ => None,
            })
            .or_else(|| {
                of(
                    pulls().find(|row| names(&binding.setup, plain(&row.source), item))?,
                    Evidence::Source,
                )
            })
    }

    /// The workspace that has a branch checked out, the main one included.
    pub fn holder(&self, branch: &str) -> Option<ProjectId> {
        if self.main_branch.as_deref() == Some(branch) {
            return Some(self.project);
        }
        self.workspaces
            .iter()
            .find(|held| held.branch.as_deref() == Some(branch))
            .map(|held| held.id)
    }

    pub fn workspace(&self, id: ProjectId) -> Option<&WorkspaceRecord> {
        self.workspaces.iter().find(|held| held.id == id)
    }
}

/// A branch name without `refs/heads/`.
pub fn plain(name: &str) -> &str {
    name.strip_prefix("refs/heads/").unwrap_or(name)
}

/// A branch as its own repository names it: `origin/main` is `main` when `origin` is a remote here.
pub fn without_remote(root: &Path, name: &str) -> String {
    let name = plain(name);
    let name = name.strip_prefix("refs/remotes/").unwrap_or(name);
    remotes(root)
        .iter()
        .find_map(|(remote, _)| name.strip_prefix(remote.as_str())?.strip_prefix('/'))
        .unwrap_or(name)
        .to_string()
}

/// Whether the source of a pull request is in a fork: `owner:branch`.
pub fn is_fork(source: &str) -> bool {
    source.contains(':')
}

/// Whether a branch has the shape of the pattern, with the key of this item in it.
fn names(setup: &Setup, branch: &str, item: &RemoteItem) -> bool {
    let key = item.key.as_deref().unwrap_or(item.id.as_str());
    let key = slug(key.trim_start_matches('#'));
    let Some((before, after)) = setup.branch_pattern.split_once("{key}") else {
        return false;
    };
    let Some(rest) = branch
        .strip_prefix(before)
        .and_then(|rest| rest.strip_prefix(key.as_str()))
    else {
        return false;
    };
    !key.is_empty()
        && match rest.chars().next() {
            None => true,
            Some(next) => after
                .chars()
                .next()
                .map_or(!next.is_ascii_alphanumeric(), |separator| next == separator),
        }
}

// ── git, on the thread of the verb ───────────────────────────────────

fn open(root: &Path) -> Result<Repository, String> {
    Repository::open(root).map_err(|_| "This project is not a Git repository.".to_string())
}

fn say(error: git2::Error) -> String {
    error.message().to_string()
}

/// The local branches, and the ones of the remotes without the name of the remote.
pub fn branches(root: &Path) -> (Vec<String>, Vec<String>) {
    let (mut local, mut remote) = (Vec::new(), Vec::new());
    let Ok(repo) = open(root) else {
        return (local, remote);
    };
    for (branch, kind) in repo.branches(None).into_iter().flatten().flatten() {
        let Ok(name) = branch.get().shorthand() else {
            continue;
        };
        match kind {
            BranchType::Local => local.push(name.to_string()),
            BranchType::Remote => {
                if let Some((_, name)) = name.split_once('/').filter(|(_, name)| *name != "HEAD") {
                    remote.push(name.to_string());
                }
            }
        }
    }
    (local, remote)
}

/// Every remote: its name, and the address that a push goes to.
pub fn remotes(root: &Path) -> Vec<(String, String)> {
    let Ok(repo) = open(root) else {
        return Vec::new();
    };
    let Ok(names) = repo.remotes() else {
        return Vec::new();
    };
    names
        .iter()
        .filter_map(|name| name.ok().flatten())
        .filter_map(|name| {
            let remote = repo.find_remote(name).ok()?;
            let push = remote.pushurl().ok().flatten().map(str::to_string);
            let url = push.or_else(|| remote.url().ok().map(str::to_string))?;
            Some((name.to_string(), url))
        })
        .collect()
}

/// The branch that each remote starts from, when this repository knows it.
pub fn default_branches(root: &Path) -> Vec<String> {
    let Ok(repo) = open(root) else {
        return Vec::new();
    };
    remotes(root)
        .iter()
        .filter_map(|(remote, _)| {
            let head = repo.find_reference(&format!("refs/remotes/{remote}/HEAD"));
            let full = head.ok()?.symbolic_target().ok()??.to_string();
            let name = full.strip_prefix(&format!("refs/remotes/{remote}/"))?;
            Some(name.to_string())
        })
        .collect()
}

/// The commit that a name stands for.
pub fn tip(root: &Path, rev: &str) -> Option<String> {
    let repo = open(root).ok()?;
    let commit = repo.revparse_single(rev).ok()?.peel_to_commit().ok()?;
    Some(commit.id().to_string())
}

/// Make a local branch at a name, when there is none yet.
pub fn make_branch(root: &Path, branch: &str, at: &str) -> Result<(), String> {
    let repo = open(root)?;
    if repo.find_branch(branch, BranchType::Local).is_ok() {
        return Ok(());
    }
    let commit = repo
        .revparse_single(at)
        .and_then(|object| object.peel_to_commit())
        .map_err(say)?;
    repo.branch(branch, &commit, false).map_err(say)?;
    Ok(())
}

/// Put a branch at a commit: make it, or move it forward when `forward` lets it. A branch with
/// commits of its own is refused, and so is a move of one that is checked out.
pub fn place_branch(root: &Path, branch: &str, head: &str, forward: bool) -> Result<(), String> {
    let full = format!("refs/heads/{branch}");
    let Some(held) = tip(root, &full) else {
        return make_branch(root, branch, head);
    };
    if held == head {
        return Ok(());
    }
    let repo = open(root)?;
    let (old, new) = (
        git2::Oid::from_str(&held).map_err(say)?,
        git2::Oid::from_str(head).map_err(say)?,
    );
    if !forward || !repo.graph_descendant_of(new, old).unwrap_or(false) {
        return Err(format!(
            "{branch} has commits that are not in the pull request."
        ));
    }
    if crate::git::worktree::holder_of(&repo, branch).is_some() {
        return Err(format!(
            "{branch} is checked out and older than the pull request. Pull it there."
        ));
    }
    repo.reference(&full, new, true, "kubiq: a newer pull request head")
        .map_err(say)?;
    Ok(())
}

/// Whether the checked out branch has every commit of `rev`.
pub fn contains(root: &Path, rev: &str) -> bool {
    let (Some(head), Some(rev), Ok(repo)) = (tip(root, "HEAD"), tip(root, rev), open(root)) else {
        return false;
    };
    let (Ok(head), Ok(rev)) = (git2::Oid::from_str(&head), git2::Oid::from_str(&rev)) else {
        return false;
    };
    head == rev || repo.graph_descendant_of(head, rev).unwrap_or(false)
}

/// The full name of a branch of a remote, `origin` first.
pub fn remote_branch(root: &Path, branch: &str) -> Option<String> {
    let mut remotes = remotes(root);
    remotes.sort_by_key(|(name, _)| name != "origin");
    remotes
        .into_iter()
        .map(|(remote, _)| format!("refs/remotes/{remote}/{branch}"))
        .find(|name| tip(root, name).is_some())
}

/// Push a branch to the branch of the same name. It never forces.
pub fn push(root: &Path, remote: &str, branch: &str, lent: &Lent) -> Result<(), String> {
    let repo = open(root)?;
    let mut held = repo.find_remote(remote).map_err(say)?;
    let refused = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mut callbacks = lent.callbacks();
    let seen = refused.clone();
    // The remote can take the connection and still refuse the branch.
    callbacks.push_update_reference(move |_, status| {
        if let Some(status) = status {
            *seen.borrow_mut() = Some(status.to_string());
        }
        Ok(())
    });
    let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
    held.push(&[&spec], Some(&mut lent.push_options(callbacks)))
        .map_err(say)?;
    if let Some(status) = refused.borrow_mut().take() {
        return Err(status);
    }
    // The branch follows what was pushed, so a later push and pull need no question.
    if let Ok(mut made) = repo.find_branch(branch, BranchType::Local)
        && made.upstream().is_err()
    {
        let _ = made.set_upstream(Some(&format!("{remote}/{branch}")));
    }
    Ok(())
}

/// Fetch one ref of a remote into a ref of this repository.
pub fn fetch(root: &Path, remote: &str, from: &str, to: &str, lent: &Lent) -> Result<(), String> {
    let repo = open(root)?;
    let mut held = repo.find_remote(remote).map_err(say)?;
    let mut options = lent.fetch_options(lent.callbacks());
    held.fetch(&[format!("+{from}:{to}")], Some(&mut options), None)
        .map_err(say)
}

/// Delete a local branch. `merged` says that its work is in the base already. Without that, a
/// branch with commits that the main workspace's branch does not have is kept.
pub fn delete_branch(root: &Path, branch: &str, merged: bool) -> Result<(), String> {
    let repo = open(root)?;
    let mut held = repo.find_branch(branch, BranchType::Local).map_err(say)?;
    if !merged {
        let head = repo.head().and_then(|head| head.peel_to_commit());
        let (head, tip) = match (head, held.get().peel_to_commit()) {
            (Ok(head), Ok(tip)) => (head.id(), tip.id()),
            _ => return Err("The commits of the branch could not be read.".into()),
        };
        if head != tip && !repo.graph_descendant_of(head, tip).unwrap_or(false) {
            return Err("It has commits that are not merged.".into());
        }
    }
    held.delete().map_err(say)
}
