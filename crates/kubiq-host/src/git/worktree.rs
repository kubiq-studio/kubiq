//! A project's linked worktrees: list, create, adopt, remove, prune (D251, D253).
//!
//! Everything here uses `git2` and runs on the git worker's thread, like every other git
//! operation. No `git` subprocess runs, and no force flag is ever passed to git.
//!
//! The coordinator owns the records and the live counts. It hands them in with each request as a
//! [`Context`], and takes the outcome back as a [`Done`]. A listing and a prune need no record
//! change, so they answer the windows straight from this thread.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{
    BranchType, DiffOptions, Oid, Repository, StatusOptions, WorktreeAddOptions,
    WorktreeLockStatus, WorktreePruneOptions,
};
use kubiq_proto::bus::{ClientId, Mailbox, Voice};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::workspace::{
    BranchDelete, BranchSpec, NewWorkspace, WorkspaceBinding, WorkspaceOrigin, WorkspaceRecord,
    WorkspaceRefusal, WorkspaceRow, slug,
};

use super::observe::canonical;
use crate::host_path::wire_string;

/// The folder the project's data directory is in, when the project manages its own storage.
/// A branch that changed it changes tasks or definitions on merge (D250).
const KUBIQ_DIR: &str = ".kubiq";

/// What the coordinator knows about one project, copied for the git thread.
#[derive(Clone, Debug)]
pub struct Context {
    /// The owner's id. Every answer names it.
    pub project_id: ProjectId,
    pub project_name: String,
    /// The project's own folder: the main workspace.
    pub main: PathBuf,
    pub records: Vec<WorkspaceRecord>,
    /// Panes and conversations running in each root, the main one under the project's id.
    pub live: HashMap<ProjectId, u32>,
}

/// One workspace operation.
#[derive(Clone, Debug)]
pub enum Op {
    List,
    Create(NewWorkspace),
    /// A mission's create (D252). A branch that exists is checked out, not refused. See
    /// [`provision`].
    Provision(NewWorkspace),
    Adopt(String),
    Remove {
        workspace: WorkspaceRecord,
        branch: BranchDelete,
        discard_changes: bool,
    },
    Prune,
}

/// Who asked, and what the coordinator does after a create.
#[derive(Debug)]
pub struct Asked {
    pub client: ClientId,
    /// What follows a create.
    pub then: Then,
    /// The workspace a queued remove acts on, so the coordinator can clear its guard.
    pub removing: Option<ProjectId>,
}

/// What the coordinator does with the outcome of a create.
#[derive(Debug)]
pub enum Then {
    /// A window asked. It is told [`Message::WorkspaceCreated`] or the refusal.
    Answer,
    /// A [`Message::StartConversation`] to run in the new workspace's root (D252).
    Start(Box<Message>),
    /// Mission launches and agents' `create_workspace` calls wait for the workspace bound to this
    /// (D252). No window is told.
    Launch(WorkspaceBinding),
    /// An agent's `create_workspace` call waits for the record or the refusal (D252).
    Tool(flume::Sender<Result<WorkspaceRecord, String>>),
    /// A verb of a project provider waits for the end of a remove.
    Removed(flume::Sender<Result<(), WorkspaceRefusal>>),
}

/// A record change for the coordinator to apply.
#[derive(Debug)]
pub enum Change {
    Created(WorkspaceRecord),
    Removed(ProjectId),
}

/// The outcome of a create, an adopt or a remove.
#[derive(Debug)]
pub struct Done {
    pub project_id: ProjectId,
    pub asked: Asked,
    pub result: Result<Change, WorkspaceRefusal>,
}

/// Where a record-changing outcome goes: a channel the coordinator drains, and a voice to wake it.
pub struct Reply {
    pub asker: Mailbox,
    pub everyone: Mailbox,
    pub done: flume::Sender<Done>,
    pub wake: Voice,
    pub asked: Asked,
}

/// Run one operation on the git thread and answer it.
pub fn run(ctx: Context, op: Op, reply: Reply) {
    let project_id = ctx.project_id;
    let refused = |error: WorkspaceRefusal| Message::WorkspaceError {
        project_id,
        agent_id: None,
        error,
    };
    let change = match op {
        Op::List => {
            reply.asker.send(match list(&ctx) {
                Ok(rows) => Message::Workspaces { project_id, rows },
                Err(error) => refused(error),
            });
            return;
        }
        Op::Prune => {
            match prune(&ctx.main).and_then(|_| list(&ctx)) {
                Ok(rows) => {
                    reply
                        .everyone
                        .send(Message::Workspaces { project_id, rows });
                }
                Err(error) => {
                    reply.asker.send(refused(error));
                }
            }
            return;
        }
        Op::Create(spec) => create(&ctx, &spec).map(Change::Created),
        Op::Provision(spec) => provision(&ctx, &spec).map(Change::Created),
        Op::Adopt(path) => adopt(&ctx, &path).map(Change::Created),
        Op::Remove {
            workspace,
            branch,
            discard_changes,
        } => remove(&ctx, &workspace, branch, discard_changes)
            .map(|()| Change::Removed(workspace.id)),
    };
    let _ = reply.done.send(Done {
        project_id,
        asked: reply.asked,
        result: change,
    });
    // Any message wakes the run loop, which drains the channel after every event.
    reply.wake.say(Message::Ping { nonce: 0 });
}

fn git(error: git2::Error) -> WorkspaceRefusal {
    WorkspaceRefusal::Git(error.message().to_string())
}

fn io(error: std::io::Error) -> WorkspaceRefusal {
    WorkspaceRefusal::Git(error.to_string())
}

/// The project's own repository. Its folder must be the repository's working directory.
fn open_main(main: &Path) -> Result<Repository, WorkspaceRefusal> {
    Repository::open(main).map_err(|_| WorkspaceRefusal::NotARepository)
}

/// Where a new worktree for `label` goes (D251): `<repo-parent>/<repo-name>.worktrees/<slug>`.
pub fn location(main: &Path, label: &str) -> PathBuf {
    let main = canonical(main);
    let name = main
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repository".to_string());
    let parent = main.parent().unwrap_or(&main).to_path_buf();
    parent.join(format!("{name}.worktrees")).join(slug(label))
}

/// The branch a `HEAD` file names, read straight from a git directory. `None` for a detached head
/// or an unreadable file.
fn head_branch_in(git_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    raw.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// The branch checked out in the folder at `path`, if it is a repository on a branch. Cheap: it
/// opens the repository and reads `HEAD`, with no tree walk (D252).
pub fn head_branch(path: &Path) -> Option<String> {
    let repo = Repository::open(path).ok()?;
    let head = repo.head().ok()?;
    if !head.is_branch() {
        return None;
    }
    head.shorthand().ok().map(str::to_string)
}

/// What is checked out in the folder at `path`: the branch, or the short commit id on a detached
/// `HEAD`. `None` when the folder is not a repository or `HEAD` names no commit yet.
pub fn head_name(path: &Path) -> Option<String> {
    let repo = Repository::open(path).ok()?;
    let head = repo.head().ok()?;
    match head.is_branch() {
        true => head.shorthand().ok().map(str::to_string),
        false => head.target().map(short),
    }
}

/// Git's names for the repository's linked worktrees.
fn worktree_names(repo: &Repository) -> Vec<String> {
    repo.worktrees()
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.ok().flatten().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Git's name for the linked worktree whose folder is `path`.
fn worktree_at(repo: &Repository, path: &Path) -> Option<String> {
    let path = canonical(path);
    worktree_names(repo).into_iter().find(|name| {
        repo.find_worktree(name)
            .is_ok_and(|wt| canonical(wt.path()) == path)
    })
}

/// A worktree that has a branch checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// Git's worktree name. `None` is the main working tree.
    pub name: Option<String>,
    pub path: PathBuf,
}

/// Which worktree of `repo`'s repository has `branch` checked out, the main one included (D251).
/// Reads each worktree's `HEAD` file, so a worktree whose folder vanished still holds its branch,
/// as git itself says.
pub fn holder_of(repo: &Repository, branch: &str) -> Option<Holder> {
    let common = repo.commondir().to_path_buf();
    if head_branch_in(&common).as_deref() == Some(branch) {
        let path = if common.file_name().is_some_and(|name| name == ".git") {
            common.parent().map(Path::to_path_buf).unwrap_or_default()
        } else {
            repo.workdir().map(Path::to_path_buf).unwrap_or_default()
        };
        return Some(Holder { name: None, path });
    }
    for name in worktree_names(repo) {
        let admin = common.join("worktrees").join(&name);
        if head_branch_in(&admin).as_deref() != Some(branch) {
            continue;
        }
        let path = repo
            .find_worktree(&name)
            .map(|wt| wt.path().to_path_buf())
            .unwrap_or_default();
        return Some(Holder {
            name: Some(name),
            path,
        });
    }
    None
}

/// The D251 refusal for `branch`, when a worktree other than the one at `here` holds it.
fn held_elsewhere(
    ctx: &Context,
    repo: &Repository,
    branch: &str,
    here: Option<&Path>,
) -> Option<WorkspaceRefusal> {
    let holder = holder_of(repo, branch)?;
    if here.is_some_and(|here| canonical(here) == canonical(&holder.path)) {
        return None;
    }
    let (workspace, id) = match &holder.name {
        None => (ctx.project_name.clone(), Some(ctx.project_id)),
        Some(name) => {
            let record = record_at(&ctx.records, &holder.path);
            (
                record
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| name.clone()),
                record.map(|r| r.id),
            )
        }
    };
    Some(WorkspaceRefusal::CheckedOutIn {
        branch: branch.to_string(),
        workspace,
        id,
    })
}

fn record_at<'a>(records: &'a [WorkspaceRecord], path: &Path) -> Option<&'a WorkspaceRecord> {
    let path = canonical(path);
    records
        .iter()
        .find(|record| canonical(Path::new(&record.path)) == path)
}

/// Uncommitted changes in the working tree at `path`: modified, staged and untracked files.
pub(crate) fn changes(path: &Path) -> Option<u32> {
    let repo = Repository::open(path).ok()?;
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false)
        .exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut opts)).ok()?;
    Some(statuses.len() as u32)
}

fn short(oid: Oid) -> String {
    oid.to_string().chars().take(7).collect()
}

/// The branch tip a ref names, in `repo`.
fn tip(repo: &Repository, rev: &str) -> Option<Oid> {
    repo.revparse_single(rev)
        .ok()?
        .peel_to_commit()
        .ok()
        .map(|commit| commit.id())
}

/// Ahead/behind, merged and `.kubiq/` changed, for `head` against `base`.
fn against_base(repo: &Repository, head: Oid, base: Oid) -> ((u32, u32), bool, bool) {
    let (ahead, behind) = repo.graph_ahead_behind(head, base).unwrap_or((0, 0));
    let merged = head == base || repo.graph_descendant_of(base, head).unwrap_or(false);
    let kubiq_changed = repo
        .merge_base(head, base)
        .ok()
        .and_then(|fork| {
            let old = repo.find_commit(fork).ok()?.tree().ok()?;
            let new = repo.find_commit(head).ok()?.tree().ok()?;
            let mut opts = DiffOptions::new();
            opts.pathspec(KUBIQ_DIR);
            let diff = repo
                .diff_tree_to_tree(Some(&old), Some(&new), Some(&mut opts))
                .ok()?;
            Some(diff.deltas().len() > 0)
        })
        .unwrap_or(false);
    ((ahead as u32, behind as u32), merged, kubiq_changed)
}

/// Every row the workspace dropdown lists: the main workspace first, then the records, then the
/// worktrees git knows that Kubiq has not opened.
pub fn list(ctx: &Context) -> Result<Vec<WorkspaceRow>, WorkspaceRefusal> {
    let repo = open_main(&ctx.main)?;
    let main_branch = head_branch_in(repo.commondir());
    let main_head = repo
        .head()
        .ok()
        .and_then(|head| head.target())
        .map(short)
        .unwrap_or_default();
    let live = |id: ProjectId| ctx.live.get(&id).copied().unwrap_or(0);

    let mut rows = vec![WorkspaceRow {
        id: Some(ctx.project_id),
        name: ctx.project_name.clone(),
        path: wire_string(&ctx.main),
        branch: main_branch.clone(),
        head: main_head,
        main: true,
        changes: changes(&ctx.main),
        live: live(ctx.project_id),
        ..Default::default()
    }];

    // Git's own list, by canonical folder, so a record and an unadopted row are told apart.
    let mut known: Vec<(String, PathBuf)> = Vec::new();
    for name in worktree_names(&repo) {
        if let Ok(wt) = repo.find_worktree(&name) {
            let at = canonical(wt.path());
            known.push((name, at));
        }
    }
    let flags = |name: &str| -> (bool, bool) {
        repo.find_worktree(name)
            .map(|wt| {
                (
                    matches!(wt.is_locked(), Ok(WorktreeLockStatus::Locked(_))),
                    wt.is_prunable(None).unwrap_or(false),
                )
            })
            .unwrap_or((false, false))
    };

    for record in &ctx.records {
        let path = PathBuf::from(&record.path);
        let missing = !path.is_dir();
        let git_name = known
            .iter()
            .find(|(_, at)| *at == canonical(&path))
            .map(|(name, _)| name.clone());
        let (locked, prunable) = git_name.as_deref().map(flags).unwrap_or((false, true));
        let mut row = WorkspaceRow {
            id: Some(record.id),
            name: record.name.clone(),
            path: record.path.clone(),
            branch: record.branch.clone(),
            main: false,
            locked,
            prunable,
            missing,
            origin: record.origin,
            binding: record.binding,
            item: record.item.clone(),
            live: live(record.id),
            ..Default::default()
        };
        if !missing && let Ok(here) = Repository::open(&path) {
            row.branch = here
                .head()
                .ok()
                .filter(|head| head.is_branch())
                .and_then(|head| head.shorthand().ok().map(str::to_string));
            let head = here.head().ok().and_then(|head| head.target());
            row.head = head.map(short).unwrap_or_default();
            row.changes = changes(&path);
            let base = record.base.clone().or_else(|| main_branch.clone());
            if let (Some(head), Some(base_name)) = (head, base.as_deref())
                && let Some(base_tip) = tip(&repo, base_name)
            {
                let (ahead_behind, merged, kubiq_changed) = against_base(&repo, head, base_tip);
                row.ahead_behind = Some(ahead_behind);
                row.merged = merged;
                row.kubiq_changed = kubiq_changed;
            }
            row.base = base;
        }
        rows.push(row);
    }

    for (name, path) in &known {
        if record_at(&ctx.records, path).is_some() {
            continue;
        }
        let (locked, prunable) = flags(name);
        let here = Repository::open(path).ok();
        let head = here.as_ref().and_then(|r| r.head().ok());
        rows.push(WorkspaceRow {
            id: None,
            name: name.clone(),
            path: wire_string(path),
            branch: head_branch_in(&repo.commondir().join("worktrees").join(name)),
            head: head
                .and_then(|head| head.target())
                .map(short)
                .unwrap_or_default(),
            locked,
            prunable,
            missing: !path.is_dir(),
            changes: path.is_dir().then(|| changes(path)).flatten(),
            origin: WorkspaceOrigin::Adopted,
            ..Default::default()
        });
    }
    Ok(rows)
}

/// A worktree name git does not already use, from `label`.
fn free_name(repo: &Repository, label: &str) -> String {
    let base = slug(label);
    let taken = |name: &str| repo.find_worktree(name).is_ok();
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .expect("an unbounded range always finds a free name")
}

/// Make the target folder ready for `worktree add`: its parent made, an empty folder taken away.
fn clear_target(path: &Path) -> Result<(), WorkspaceRefusal> {
    if path.exists() {
        let empty = fs::read_dir(path)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(WorkspaceRefusal::PathOccupied(wire_string(path)));
        }
        fs::remove_dir(path).map_err(io)?;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io)?;
    }
    Ok(())
}

/// Create a linked worktree and answer its record (D251). The record's id is minted here.
pub fn create(ctx: &Context, spec: &NewWorkspace) -> Result<WorkspaceRecord, WorkspaceRefusal> {
    let repo = open_main(&ctx.main)?;
    let label = spec.branch.label().trim();
    if label.is_empty() {
        return Err(WorkspaceRefusal::Git("no branch was named".to_string()));
    }
    let path = location(&ctx.main, label);
    if path.exists()
        && fs::read_dir(&path)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(true)
    {
        return Err(WorkspaceRefusal::PathOccupied(wire_string(&path)));
    }

    let (name, branch, base) = match &spec.branch {
        BranchSpec::New { name, base } => {
            if repo.find_branch(name, BranchType::Local).is_ok() {
                return Err(WorkspaceRefusal::BranchExists(name.clone()));
            }
            // The default base is the main workspace's branch, else its commit.
            let base = base
                .clone()
                .filter(|base| !base.trim().is_empty())
                .or_else(|| head_branch_in(repo.commondir()));
            let at = base.as_deref().unwrap_or("HEAD");
            let commit = repo
                .revparse_single(at)
                .and_then(|object| object.peel_to_commit())
                .map_err(git)?;
            clear_target(&path)?;
            repo.branch(name, &commit, false).map_err(git)?;
            match add(&repo, &path, label, name) {
                Ok(git_name) => (git_name, Some(name.clone()), base),
                Err(error) => {
                    // The branch was made for this workspace only, so it goes with the failure.
                    if let Ok(mut made) = repo.find_branch(name, BranchType::Local) {
                        let _ = made.delete();
                    }
                    return Err(error);
                }
            }
        }
        BranchSpec::Existing { name } => {
            if repo.find_branch(name, BranchType::Local).is_err() {
                return Err(WorkspaceRefusal::Git(format!("there is no branch {name}")));
            }
            if let Some(refusal) = held_elsewhere(ctx, &repo, name, None) {
                return Err(refusal);
            }
            clear_target(&path)?;
            let git_name = add(&repo, &path, label, name)?;
            (
                git_name,
                Some(name.clone()),
                head_branch_in(repo.commondir()),
            )
        }
        BranchSpec::Detached { at } => {
            let commit = repo
                .revparse_single(at)
                .and_then(|object| object.peel_to_commit())
                .map_err(git)?;
            clear_target(&path)?;
            // libgit2 adds a worktree on a branch only. A branch of its own is made at the
            // commit, the new worktree's HEAD is detached from it, and the branch is deleted.
            let temporary = format!("kubiq-detached-{}", ProjectId::generate());
            repo.branch(&temporary, &commit, false).map_err(git)?;
            let added = add(&repo, &path, label, &temporary).and_then(|git_name| {
                let here = Repository::open(&path).map_err(git)?;
                here.set_head_detached(commit.id()).map_err(git)?;
                Ok(git_name)
            });
            if let Ok(mut made) = repo.find_branch(&temporary, BranchType::Local) {
                let _ = made.delete();
            }
            let git_name = added?;
            let base = repo
                .find_branch(at, BranchType::Local)
                .ok()
                .map(|_| at.clone());
            (git_name, None, base)
        }
    };

    let path = canonical(&path);
    Ok(WorkspaceRecord {
        id: ProjectId::generate(),
        name,
        path: wire_string(&path),
        branch,
        base,
        origin: WorkspaceOrigin::Created,
        binding: spec.binding,
        item: spec.item.clone(),
    })
}

/// Create the workspace a mission launch waits for (D252). A `New` branch that exists is not
/// refused, because a mission asks for the same name every time:
///
/// - When no worktree holds it, it is checked out. The record keeps the base the spec asked for.
/// - When a worktree holds it, or its folder is taken, the name takes the lowest `-2`, `-3`… that
///   is free. Another mission of the same title, or a workspace being removed, holds it then.
pub fn provision(ctx: &Context, spec: &NewWorkspace) -> Result<WorkspaceRecord, WorkspaceRefusal> {
    let BranchSpec::New { name, base } = &spec.branch else {
        return create(ctx, spec);
    };
    let repo = open_main(&ctx.main)?;
    let free = |candidate: &str| {
        let path = location(&ctx.main, candidate);
        let empty = !path.exists()
            || fs::read_dir(&path)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
        empty && holder_of(&repo, candidate).is_none()
    };
    let name = std::iter::once(name.clone())
        .chain((2..).map(|n| format!("{name}-{n}")))
        .find(|candidate| free(candidate))
        .expect("an unbounded range always finds a free name");
    if repo.find_branch(&name, BranchType::Local).is_err() {
        let branch = BranchSpec::New {
            name,
            base: base.clone(),
        };
        return create(
            ctx,
            &NewWorkspace {
                branch,
                binding: spec.binding,
                item: spec.item.clone(),
            },
        );
    }
    let mut record = create(
        ctx,
        &NewWorkspace {
            branch: BranchSpec::Existing { name },
            binding: spec.binding,
            item: spec.item.clone(),
        },
    )?;
    if let Some(base) = base.clone().filter(|base| !base.trim().is_empty()) {
        record.base = Some(base);
    }
    Ok(record)
}

/// `git worktree add <path> <branch>`, through libgit2. Answers git's name for the worktree.
fn add(
    repo: &Repository,
    path: &Path,
    label: &str,
    branch: &str,
) -> Result<String, WorkspaceRefusal> {
    let reference = repo
        .find_branch(branch, BranchType::Local)
        .map_err(git)?
        .into_reference();
    let mut opts = WorktreeAddOptions::new();
    opts.reference(Some(&reference));
    let name = free_name(repo, label);
    repo.worktree(&name, path, Some(&opts)).map_err(git)?;
    Ok(name)
}

/// Record a worktree git lists and Kubiq did not make (D251). An already recorded folder answers
/// its record, so the caller can point at it.
pub fn adopt(ctx: &Context, path: &str) -> Result<WorkspaceRecord, WorkspaceRefusal> {
    let repo = open_main(&ctx.main)?;
    let wanted = canonical(&crate::host_path::request_path(path));
    if wanted == canonical(&ctx.main) {
        return Err(WorkspaceRefusal::Git(
            "that folder is the main workspace".to_string(),
        ));
    }
    if let Some(record) = record_at(&ctx.records, &wanted) {
        return Ok(record.clone());
    }
    let name = worktree_at(&repo, &wanted).ok_or(WorkspaceRefusal::NoSuchWorkspace)?;
    let branch = head_branch_in(&repo.commondir().join("worktrees").join(&name));
    Ok(WorkspaceRecord {
        id: ProjectId::generate(),
        name,
        path: wire_string(&wanted),
        branch,
        base: head_branch_in(repo.commondir()),
        origin: WorkspaceOrigin::Adopted,
        binding: None,
        item: None,
    })
}

/// `git worktree remove`, then the branch as `branch` says (D251). The coordinator has already
/// refused a workspace that runs anything.
pub fn remove(
    ctx: &Context,
    workspace: &WorkspaceRecord,
    branch: BranchDelete,
    discard_changes: bool,
) -> Result<(), WorkspaceRefusal> {
    let repo = open_main(&ctx.main)?;
    let path = PathBuf::from(&workspace.path);
    let present = path.is_dir();

    if present && !discard_changes {
        // A status that cannot be read is not a clean tree: the folder is kept.
        match changes(&path) {
            None => {
                return Err(WorkspaceRefusal::Git(
                    "could not read the workspace's changes, so it was not removed".to_string(),
                ));
            }
            Some(count) if count > 0 => return Err(WorkspaceRefusal::Uncommitted(count)),
            Some(_) => {}
        }
    }

    // Git's own name for the worktree: the one whose folder is this record's.
    let git_name = worktree_at(&repo, &path);
    if present && git_name.is_none() {
        // A folder git does not list is not a worktree of this repository: deleting it would
        // delete something Kubiq never made.
        return Err(WorkspaceRefusal::Git(format!(
            "{} is not a worktree of this repository",
            workspace.path
        )));
    }
    if let Some(name) = &git_name
        && let Ok(wt) = repo.find_worktree(name)
        && matches!(wt.is_locked(), Ok(WorktreeLockStatus::Locked(_)))
    {
        return Err(WorkspaceRefusal::Git(format!(
            "the worktree {name} is locked"
        )));
    }

    // The branch question is answered while the worktree still holds it. The branch is the live
    // one in the worktree's admin `HEAD`, not the one recorded at create: someone may have run
    // `git switch` in it. A detached worktree deletes no branch. A worktree git no longer lists
    // has no admin `HEAD`, so the recorded branch stands.
    let live_branch = match &git_name {
        Some(name) => head_branch_in(&repo.commondir().join("worktrees").join(name)),
        None => workspace.branch.clone(),
    };
    let delete_branch = match (branch, live_branch.as_deref()) {
        (BranchDelete::Keep, _) | (_, None) => None,
        (BranchDelete::Force, Some(name)) => Some(name.to_string()),
        (BranchDelete::IfMerged, Some(name)) => {
            let base = workspace
                .base
                .clone()
                .or_else(|| head_branch_in(repo.commondir()));
            let merged = match (
                tip(&repo, name),
                base.as_deref().and_then(|b| tip(&repo, b)),
            ) {
                (Some(head), Some(base)) => {
                    head == base || repo.graph_descendant_of(base, head).unwrap_or(false)
                }
                _ => false,
            };
            merged.then(|| name.to_string())
        }
    };

    if present {
        fs::remove_dir_all(&path).map_err(io)?;
    }
    if let Some(name) = &git_name
        && let Ok(wt) = repo.find_worktree(name)
    {
        // The folder is gone, so git calls the worktree invalid: a plain prune takes its admin
        // entry.
        wt.prune(Some(&mut WorktreePruneOptions::new()))
            .map_err(git)?;
    }
    if let Some(name) = delete_branch
        && let Ok(mut found) = repo.find_branch(&name, BranchType::Local)
    {
        // A branch another worktree still holds is not deleted.
        if holder_of(&repo, &name).is_none() {
            found.delete().map_err(git)?;
        }
    }
    Ok(())
}

/// Prune every worktree git reports prunable. Answers how many went.
pub fn prune(main: &Path) -> Result<u32, WorkspaceRefusal> {
    let repo = open_main(main)?;
    let mut pruned = 0;
    for name in worktree_names(&repo) {
        let Ok(wt) = repo.find_worktree(&name) else {
            continue;
        };
        if wt.is_prunable(None).unwrap_or(false) {
            wt.prune(None).map_err(git)?;
            pruned += 1;
        }
    }
    Ok(pruned)
}

/// A linked worktree's git directories outside its folder: its admin dir and the common dir's
/// `refs/` (D253). `None` for a main working tree or a folder that is not a repository.
pub fn outside_dirs(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let repo = Repository::open(root).ok()?;
    if !repo.is_worktree() {
        return None;
    }
    Some((repo.path().to_path_buf(), repo.commondir().join("refs")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::Signature;

    fn commit_file(repo: &Repository, name: &str, text: &str, message: &str) -> Oid {
        let root = repo.workdir().unwrap().to_path_buf();
        fs::write(root.join(name), text).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(name)).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = Signature::now("t", "t@example.com").unwrap();
        let parents: Vec<git2::Commit> = repo
            .head()
            .ok()
            .and_then(|h| h.peel_to_commit().ok())
            .into_iter()
            .collect();
        let refs: Vec<&git2::Commit> = parents.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &refs)
            .unwrap()
    }

    /// A repository with one commit on `main`, in a folder of its own inside a temp dir, so the
    /// sibling `.worktrees` folder lands inside the temp dir too.
    fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::TempDir::new().unwrap();
        let main = dir.path().join("proj");
        fs::create_dir(&main).unwrap();
        let repo = Repository::init(&main).unwrap();
        repo.set_head("refs/heads/main").unwrap();
        commit_file(&repo, "a.txt", "a", "first");
        (dir, main)
    }

    fn ctx(main: &Path) -> Context {
        Context {
            project_id: ProjectId::generate(),
            project_name: "proj".to_string(),
            main: main.to_path_buf(),
            records: Vec::new(),
            live: HashMap::new(),
        }
    }

    fn new_branch(name: &str) -> NewWorkspace {
        NewWorkspace {
            branch: BranchSpec::New {
                name: name.to_string(),
                base: None,
            },
            binding: None,
            item: None,
        }
    }

    #[test]
    fn location_is_beside_the_repository() {
        let (dir, main) = repo();
        let at = location(&main, "feat/auth");
        assert_eq!(
            at,
            canonical(dir.path())
                .join("proj.worktrees")
                .join("feat-auth")
        );
    }

    #[test]
    fn a_new_branch_workspace_is_made_and_listed() {
        let (_dir, main) = repo();
        let mut ctx = ctx(&main);
        let record = create(&ctx, &new_branch("feat/x")).unwrap();
        assert!(Path::new(&record.path).join("a.txt").is_file());
        assert_eq!(record.branch.as_deref(), Some("feat/x"));
        assert_eq!(record.base.as_deref(), Some("main"));
        ctx.records.push(record.clone());
        let rows = list(&ctx).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].main);
        assert_eq!(rows[0].branch.as_deref(), Some("main"));
        assert_eq!(rows[1].id, Some(record.id));
        assert_eq!(rows[1].branch.as_deref(), Some("feat/x"));
        assert_eq!(rows[1].ahead_behind, Some((0, 0)));
        assert!(rows[1].merged);
        assert_eq!(rows[1].changes, Some(0));
    }

    #[test]
    fn the_main_branch_is_refused_as_checked_out() {
        let (_dir, main) = repo();
        let ctx = ctx(&main);
        let refused = create(
            &ctx,
            &NewWorkspace {
                branch: BranchSpec::Existing {
                    name: "main".to_string(),
                },
                binding: None,
                item: None,
            },
        )
        .unwrap_err();
        assert_eq!(
            refused,
            WorkspaceRefusal::CheckedOutIn {
                branch: "main".to_string(),
                workspace: "proj".to_string(),
                id: Some(ctx.project_id),
            }
        );
    }

    #[test]
    fn an_existing_branch_name_is_refused_for_a_new_one() {
        let (_dir, main) = repo();
        let refused = create(&ctx(&main), &new_branch("main")).unwrap_err();
        assert_eq!(refused, WorkspaceRefusal::BranchExists("main".to_string()));
    }

    #[test]
    fn a_provision_checks_out_an_existing_branch_and_keeps_its_base() {
        let (_dir, main) = repo();
        let repo = Repository::open(&main).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch("kubiq/m", &head, false).unwrap();
        repo.branch("base", &head, false).unwrap();
        let spec = NewWorkspace {
            branch: BranchSpec::New {
                name: "kubiq/m".to_string(),
                base: Some("base".to_string()),
            },
            binding: None,
            item: None,
        };
        let record = provision(&ctx(&main), &spec).unwrap();
        assert_eq!(record.branch.as_deref(), Some("kubiq/m"));
        assert_eq!(record.base.as_deref(), Some("base"));
        assert_eq!(head_branch(Path::new(&record.path)).as_deref(), Some("kubiq/m"));
    }

    #[test]
    fn a_provision_on_a_held_branch_takes_the_next_free_name() {
        let (_dir, main) = repo();
        let ctx = ctx(&main);
        let first = provision(&ctx, &new_branch("kubiq/m")).unwrap();
        let second = provision(&ctx, &new_branch("kubiq/m")).unwrap();
        assert_eq!(first.branch.as_deref(), Some("kubiq/m"));
        assert_eq!(second.branch.as_deref(), Some("kubiq/m-2"));
        assert_ne!(first.path, second.path);
        // A window's create of the same name is still refused.
        assert!(create(&ctx, &new_branch("kubiq/m")).is_err());
    }

    #[test]
    fn a_detached_workspace_has_no_branch_and_leaves_none_behind() {
        let (_dir, main) = repo();
        let ctx = ctx(&main);
        let record = create(
            &ctx,
            &NewWorkspace {
                branch: BranchSpec::Detached {
                    at: "main".to_string(),
                },
                binding: None,
                item: None,
            },
        )
        .unwrap();
        assert_eq!(record.branch, None);
        let here = Repository::open(&record.path).unwrap();
        assert!(here.head_detached().unwrap());
        let repo = Repository::open(&main).unwrap();
        let branches: Vec<String> = repo
            .branches(Some(BranchType::Local))
            .unwrap()
            .flatten()
            .filter_map(|(b, _)| b.name().ok().flatten().map(str::to_string))
            .collect();
        assert_eq!(branches, vec!["main".to_string()]);
    }

    #[test]
    fn an_occupied_folder_is_refused() {
        let (_dir, main) = repo();
        let at = location(&main, "feat/y");
        fs::create_dir_all(&at).unwrap();
        fs::write(at.join("x"), "x").unwrap();
        let refused = create(&ctx(&main), &new_branch("feat/y")).unwrap_err();
        assert!(matches!(refused, WorkspaceRefusal::PathOccupied(_)));
    }

    #[test]
    fn a_folder_that_is_not_a_repository_is_refused() {
        let dir = tempfile::TempDir::new().unwrap();
        let refused = create(&ctx(dir.path()), &new_branch("x")).unwrap_err();
        assert_eq!(refused, WorkspaceRefusal::NotARepository);
    }

    #[test]
    fn remove_keeps_an_unmerged_branch_unless_forced() {
        let (_dir, main) = repo();
        let ctx = ctx(&main);
        let record = create(&ctx, &new_branch("feat/z")).unwrap();
        let here = Repository::open(&record.path).unwrap();
        commit_file(&here, "b.txt", "b", "on the branch");
        remove(&ctx, &record, BranchDelete::IfMerged, false).unwrap();
        assert!(!Path::new(&record.path).exists());
        let repo = Repository::open(&main).unwrap();
        assert!(repo.find_branch("feat/z", BranchType::Local).is_ok());
        assert!(repo.worktrees().unwrap().is_empty());
    }

    #[test]
    fn remove_refuses_when_the_changes_cannot_be_read() {
        let (_dir, main) = repo();
        let ctx = ctx(&main);
        let record = create(&ctx, &new_branch("feat/r")).unwrap();
        let repo = Repository::open(&main).unwrap();
        let admin = repo.commondir().join("worktrees").join("feat-r");
        fs::write(admin.join("index"), "not an index").unwrap();
        assert_eq!(changes(Path::new(&record.path)), None);
        let refused = remove(&ctx, &record, BranchDelete::Keep, false).unwrap_err();
        assert!(matches!(refused, WorkspaceRefusal::Git(ref m) if m.contains("could not read")));
        assert!(Path::new(&record.path).join("a.txt").is_file());
    }

    #[test]
    fn remove_deletes_the_live_branch_not_the_recorded_one() {
        let (_dir, main) = repo();
        let ctx = ctx(&main);
        let record = create(&ctx, &new_branch("feat/a")).unwrap();
        let here = Repository::open(&record.path).unwrap();
        let head = here.head().unwrap().peel_to_commit().unwrap();
        here.branch("feat/b", &head, false).unwrap();
        here.set_head("refs/heads/feat/b").unwrap();
        remove(&ctx, &record, BranchDelete::Force, false).unwrap();
        let repo = Repository::open(&main).unwrap();
        assert!(repo.find_branch("feat/b", BranchType::Local).is_err());
        assert!(repo.find_branch("feat/a", BranchType::Local).is_ok());
    }

    #[test]
    fn adopt_records_a_worktree_made_elsewhere_and_prune_takes_a_vanished_one() {
        let (dir, main) = repo();
        let ctx = ctx(&main);
        let repo = Repository::open(&main).unwrap();
        let commit = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch("side", &commit, false).unwrap();
        let reference = repo
            .find_branch("side", BranchType::Local)
            .unwrap()
            .into_reference();
        let mut opts = WorktreeAddOptions::new();
        opts.reference(Some(&reference));
        let by_hand = dir.path().join("by-hand");
        repo.worktree("by-hand", &by_hand, Some(&opts)).unwrap();

        let rows = list(&ctx).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].id, None);
        assert_eq!(rows[1].branch.as_deref(), Some("side"));

        let record = adopt(&ctx, &by_hand.to_string_lossy()).unwrap();
        assert_eq!(record.origin, WorkspaceOrigin::Adopted);
        assert_eq!(record.branch.as_deref(), Some("side"));

        fs::remove_dir_all(&by_hand).unwrap();
        assert_eq!(prune(&main).unwrap(), 1);
        assert!(repo.worktrees().unwrap().is_empty());
    }
}
