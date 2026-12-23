//! The workspace user flow end to end, the way a window walks it: start, work, merge, close.
//! A real repository made with `git2` in a temp dir, a coordinator, and messages only — except
//! where the flow itself says a person or another tool touches the folder.

use std::path::{Path, PathBuf};
use std::time::Duration;

use git2::{BranchType, Repository, Signature};
use kubiq_host::config::{ConfigRoot, RootSource};
use kubiq_host::coordinator;
use kubiq_host::projects::Projects;
use kubiq_host::settings::Settings;
use kubiq_host::store::memory::{
    MemoryPreferenceStore, MemoryProjectStore, MemorySettingsStore, MemoryTaskStore,
};
use kubiq_host::work::Work;
use kubiq_proto::bus::{self, Client, Hub};
use kubiq_proto::git::GitWriteOp;
use kubiq_proto::ids::{PaneId, ProjectId, SessionId};
use kubiq_proto::messages::{AgentPicks, Message};
use kubiq_proto::projects::{ProjectRecord, StorageMode};
use kubiq_proto::workspace::{
    BranchDelete, BranchSpec, NewWorkspace, WorkspaceRefusal, WorkspaceRow,
};

const PATIENCE: Duration = Duration::from_secs(20);

/// A coordinator on memory stores, and the config root it writes under.
fn coordinator() -> (Hub, Client, PathBuf) {
    let (hub, host) = bus::hub();
    let root = tempfile::TempDir::new().unwrap().keep();
    let config = ConfigRoot {
        path: root.clone(),
        source: RootSource::Flag,
    };
    let (projects, pending) = Projects::open(
        config.path.clone(),
        Box::new(MemoryProjectStore::new()),
        Box::new(MemoryPreferenceStore::new()),
    );
    coordinator::start(
        host,
        config,
        projects,
        Work::open(Box::new(MemoryTaskStore::new())),
        Settings::open(Box::new(MemorySettingsStore::new())),
        kubiq_host::tasksrc::Registry::with_defaults(),
        kubiq_host::runners::Registry::with_defaults(),
        pending,
        kubiq_host::drone_modes::DroneModes::new(None, Default::default()),
    );
    let client = hub.connect();
    (hub, client, root)
}

fn commit_file(repo: &Repository, name: &str, text: &str) {
    let root = repo.workdir().unwrap().to_path_buf();
    std::fs::write(root.join(name), text).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(name)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = Signature::now("t", "t@example.com").unwrap();
    let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let parents: Vec<&git2::Commit> = parent.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, name, &tree, &parents)
        .unwrap();
}

/// A repository on `main` with one commit, in `<temp>/proj`, with an identity for the Git
/// screen's commits.
fn a_repo() -> PathBuf {
    let dir = tempfile::TempDir::new().unwrap().keep();
    let main = dir.join("proj");
    std::fs::create_dir(&main).unwrap();
    let repo = Repository::init(&main).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "t").unwrap();
    config.set_str("user.email", "t@example.com").unwrap();
    commit_file(&repo, "a.txt", "a");
    main.canonicalize().unwrap()
}

/// Wait for the first message `pick` answers, skipping everything else.
fn wait_for<T>(ui: &Client, mut pick: impl FnMut(Message) -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + PATIENCE;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match ui.from_host().recv_timeout(left) {
            Ok(message) => {
                if let Some(found) = pick(message) {
                    return found;
                }
            }
            Err(error) => panic!("nothing arrived in time: {error}"),
        }
    }
}

fn add_project(ui: &Client, path: &Path) -> ProjectId {
    ui.send(Message::AddProject {
        path: path.to_string_lossy().into_owned(),
        name: Some("proj".to_string()),
        colour: None,
        custom_colour: None,
        temporary: false,
        storage: StorageMode::KubiqManaged,
        runs_on: None,
    });
    wait_for(ui, |m| match m {
        Message::ProjectAdded { project } => Some(project.id()),
        _ => None,
    })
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

fn create(
    ui: &Client,
    project_id: ProjectId,
    spec: NewWorkspace,
) -> Result<ProjectId, WorkspaceRefusal> {
    ui.send(Message::CreateWorkspace { project_id, spec });
    wait_for(ui, |m| match m {
        Message::WorkspaceCreated { workspace, .. } => Some(Ok(workspace)),
        Message::WorkspaceError { error, .. } => Some(Err(error)),
        _ => None,
    })
}

fn record(ui: &Client, project_id: ProjectId) -> ProjectRecord {
    ui.send(Message::ListProjects);
    wait_for(ui, |m| match m {
        Message::ProjectList { projects } => projects
            .into_iter()
            .find(|p| p.id() == project_id)
            .map(|p| p.record),
        _ => None,
    })
}

fn rows(ui: &Client, project_id: ProjectId) -> Vec<WorkspaceRow> {
    ui.send(Message::ListWorkspaces { project_id });
    wait_for(ui, |m| match m {
        Message::Workspaces {
            project_id: p,
            rows,
        } if p == project_id => Some(rows),
        _ => None,
    })
}

fn remove(
    ui: &Client,
    project_id: ProjectId,
    workspace: ProjectId,
    branch: BranchDelete,
    discard_changes: bool,
) -> Result<(), WorkspaceRefusal> {
    ui.send(Message::RemoveWorkspace {
        project_id,
        workspace,
        branch,
        discard_changes,
    });
    wait_for(ui, |m| match m {
        Message::WorkspaceRemoved { workspace: w, .. } if w == workspace => Some(Ok(())),
        Message::WorkspaceError { error, .. } => Some(Err(error)),
        _ => None,
    })
}

/// One Git screen write, answered by the overview or the error.
fn git_write(ui: &Client, project_id: ProjectId, op: GitWriteOp) -> Result<(), String> {
    ui.send(Message::WriteProjectGit {
        project_id,
        repo: String::new(),
        op,
    });
    wait_for(ui, |m| match m {
        Message::GitOverview { project_id: p, .. } if p == project_id => Some(Ok(())),
        Message::GitError { error, .. } => Some(Err(format!("{error:?}"))),
        _ => None,
    })
}

/// The pane, and what it printed before the host said that it exists: a fast shell can be first.
fn spawn_shell(ui: &Client, project_id: ProjectId, script: &str) -> (PaneId, String) {
    ui.send(Message::SpawnWorkspace {
        session_id: SessionId::generate(),
        project_id,
        rel_path: None,
        agent_type: Some("/bin/sh".to_string()),
        args: vec!["-c".to_string(), script.to_string()],
        picks: AgentPicks::default(),
    });
    let mut early = String::new();
    let pane = wait_for(ui, |m| match m {
        Message::WorkspaceSpawned { workspace } => {
            assert_eq!(workspace.project_id, project_id);
            Some(workspace.id)
        }
        Message::TerminalOutput { bytes, .. } => {
            early.push_str(&String::from_utf8_lossy(&bytes));
            None
        }
        Message::ProjectError { .. } => panic!("the spawn was refused: {m:?}"),
        _ => None,
    });
    (pane, early)
}

#[test]
fn a_workspace_is_started_worked_in_merged_and_closed() {
    let (_hub, ui, config_root) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let repo = Repository::open(&main).unwrap();

    // ── 1. Start ─────────────────────────────────────────────────────────────────────────────
    let before = rows(&ui, project_id);
    assert_eq!(before.len(), 1, "only the main workspace: {before:?}");
    assert!(before[0].main);
    assert_eq!(before[0].id, Some(project_id));

    let w = create(&ui, project_id, new_branch("feat/x")).unwrap();
    let held = record(&ui, project_id);
    let ws = held.workspace(w).expect("the snapshot carries the record");
    assert_eq!(ws.branch.as_deref(), Some("feat/x"));
    let w_path = main.parent().unwrap().join("proj.worktrees").join("feat-x");
    assert_eq!(Path::new(&ws.path), w_path);
    assert!(w_path.is_dir());

    let refused = create(
        &ui,
        project_id,
        NewWorkspace {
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
            id: Some(project_id),
        }
    );

    // A terminal in the workspace starts in its folder, and stays live for step 4.
    let (pane, mut seen) = spawn_shell(&ui, w, "pwd; exec sleep 120");
    let want = w_path.canonicalize().unwrap();
    if !seen.contains(&*want.to_string_lossy()) {
        wait_for(&ui, |m| match m {
            Message::TerminalOutput { bytes, .. } => {
                seen.push_str(&String::from_utf8_lossy(&bytes));
                seen.contains(&*want.to_string_lossy()).then_some(())
            }
            Message::PaneExited { .. } => panic!("the shell ended: {seen:?}"),
            _ => None,
        });
    }

    // ── 2. Work ──────────────────────────────────────────────────────────────────────────────
    ui.send(Message::WriteProjectFile {
        project_id: w,
        rel_path: "note.txt".to_string(),
        bytes: b"in the workspace".to_vec(),
        expected: None,
        overwrite: false,
    });
    wait_for(&ui, |m| match m {
        Message::ProjectFileWritten { project_id: p, .. } if p == w => Some(()),
        Message::ProjectFileError { .. } => panic!("the write failed: {m:?}"),
        _ => None,
    });
    assert!(w_path.join("note.txt").is_file());
    assert!(!main.join("note.txt").exists(), "main is untouched");

    ui.send(Message::ProjectTree {
        project_id: w,
        rel_path: String::new(),
        depth: 1,
        prefetch: false,
    });
    let listings = wait_for(&ui, |m| match m {
        Message::ProjectTreeListing {
            project_id: p,
            listings,
            ..
        } if p == w => Some(listings),
        _ => None,
    });
    assert!(
        listings[0].entries.iter().any(|e| e.name == "note.txt"),
        "{listings:?}"
    );

    git_write(
        &ui,
        w,
        GitWriteOp::Stage {
            rel_path: "note.txt".to_string(),
        },
    )
    .unwrap();
    git_write(
        &ui,
        w,
        GitWriteOp::Commit {
            message: "note".to_string(),
            amend: false,
        },
    )
    .unwrap();
    assert_eq!(
        repo.find_branch("main", BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .message(),
        Ok("a.txt"),
        "the commit landed on feat/x, not main"
    );

    let row = rows(&ui, project_id)
        .into_iter()
        .find(|r| r.id == Some(w))
        .unwrap();
    assert_eq!(row.ahead_behind, Some((1, 0)), "{row:?}");
    assert_eq!(row.changes, Some(0), "{row:?}");
    assert!(!row.merged, "{row:?}");

    ui.send(Message::CreateTask {
        project_id: w,
        title: "one store".to_string(),
        session: None,
    });
    let owner = wait_for(&ui, |m| match m {
        Message::TaskCreated { project_id, .. } => Some(project_id),
        _ => None,
    });
    assert_eq!(owner, project_id);
    ui.send(Message::ListWork { project_id });
    let tasks = wait_for(&ui, |m| match m {
        Message::WorkList {
            project_id: p,
            tasks,
            ..
        } if p == project_id => Some(tasks),
        _ => None,
    });
    assert!(tasks.iter().any(|t| t.title == "one store"));

    let error = git_write(
        &ui,
        project_id,
        GitWriteOp::Checkout {
            rev: "feat/x".to_string(),
            force: false,
        },
    )
    .unwrap_err();
    assert!(error.contains("checked out"), "{error}");
    assert!(!main.join("note.txt").exists(), "the files are untouched");
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "main");

    // ── 3. Merge, as a hand-off on the main workspace ────────────────────────────────────────
    git_write(
        &ui,
        project_id,
        GitWriteOp::Merge {
            rev: "feat/x".to_string(),
        },
    )
    .unwrap();
    assert!(main.join("note.txt").is_file(), "the merge reached main");
    let row = rows(&ui, project_id)
        .into_iter()
        .find(|r| r.id == Some(w))
        .unwrap();
    assert!(row.merged, "{row:?}");

    // ── 4. Close ─────────────────────────────────────────────────────────────────────────────
    assert_eq!(
        remove(&ui, project_id, w, BranchDelete::IfMerged, false),
        Err(WorkspaceRefusal::Live(1))
    );
    ui.send(Message::CloseWorkspace { pane_id: pane });
    wait_for(&ui, |m| match m {
        Message::PaneExited { pane_id, .. } if pane_id == pane => Some(()),
        _ => None,
    });

    std::fs::write(w_path.join("note.txt"), "changed").unwrap();
    assert_eq!(
        remove(&ui, project_id, w, BranchDelete::IfMerged, false),
        Err(WorkspaceRefusal::Uncommitted(1))
    );

    // The workspace's own directory under the config root. Nothing in this flow is bound to
    // write it, so make sure there is one to remove.
    let w_config = config_root.join("projects").join(w.to_string());
    std::fs::create_dir_all(&w_config).unwrap();
    std::fs::write(w_config.join("view.toml"), "").unwrap();

    remove(&ui, project_id, w, BranchDelete::IfMerged, true).unwrap();
    assert!(!w_path.exists(), "the folder is gone");
    assert!(repo.find_branch("feat/x", BranchType::Local).is_err());
    assert!(record(&ui, project_id).workspace(w).is_none());
    assert!(!w_config.exists(), "the config directory is gone");

    // An unmerged branch survives IfMerged.
    let y = create(&ui, project_id, new_branch("feat/y")).unwrap();
    let y_path = PathBuf::from(&record(&ui, project_id).workspace(y).unwrap().path);
    commit_file(&Repository::open(&y_path).unwrap(), "y.txt", "y");
    remove(&ui, project_id, y, BranchDelete::IfMerged, false).unwrap();
    assert!(!y_path.exists());
    assert!(repo.find_branch("feat/y", BranchType::Local).is_ok());

    // Forget drops the record and keeps the folder.
    let z = create(&ui, project_id, new_branch("feat/z")).unwrap();
    let z_path = PathBuf::from(&record(&ui, project_id).workspace(z).unwrap().path);
    ui.send(Message::ForgetWorkspace {
        project_id,
        workspace: z,
    });
    wait_for(&ui, |m| match m {
        Message::WorkspaceRemoved { workspace, .. } if workspace == z => Some(()),
        Message::WorkspaceError { error, .. } => panic!("forget refused: {error}"),
        _ => None,
    });
    assert!(z_path.join("a.txt").is_file(), "the folder stays");
    assert!(record(&ui, project_id).workspace(z).is_none());
    assert!(repo.find_branch("feat/z", BranchType::Local).is_ok());
}
