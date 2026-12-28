//! Workspaces end to end over the bus (D249): a real repository made with `git2` in a
//! temp dir, a coordinator, and the workspace family's messages.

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
use kubiq_proto::ids::{ProjectId, SessionId, TaskId};
use kubiq_proto::messages::{AgentPicks, Message};
use kubiq_proto::projects::{ProjectRecord, StorageMode};
use kubiq_proto::work::{AgentId, WorkAgent};
use kubiq_proto::mission::{
    InitialPlan, MissionAction, MissionSettings, MissionWorkspace, NewMission, RunEvent,
};
use kubiq_proto::settings::{HostSettings, SettingsLayer};
use kubiq_proto::workspace::{
    BranchDelete, BranchSpec, NewWorkspace, WorkspaceBinding, WorkspaceRefusal,
};

const PATIENCE: Duration = Duration::from_secs(20);

fn coordinator() -> (Hub, Client) {
    let (hub, host) = bus::hub();
    let root = tempfile::TempDir::new().unwrap();
    let config = ConfigRoot {
        path: root.path().to_path_buf(),
        source: RootSource::Flag,
    };
    let (projects, pending) = Projects::open(
        config.path.clone(),
        Box::new(MemoryProjectStore::new()),
        Box::new(MemoryPreferenceStore::new()),
    );
    std::mem::forget(root);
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
    (hub, client)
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

/// A repository on `main` with one commit, in `<temp>/proj`, so its `proj.worktrees` sibling
/// lands inside the temp dir too. The temp dir outlives the test.
fn a_repo() -> PathBuf {
    let dir = tempfile::TempDir::new().unwrap().keep();
    let main = dir.join("proj");
    std::fs::create_dir(&main).unwrap();
    let repo = Repository::init(&main).unwrap();
    repo.set_head("refs/heads/main").unwrap();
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

/// Create a workspace and answer its id, or the refusal.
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

fn remove(
    ui: &Client,
    project_id: ProjectId,
    workspace: ProjectId,
    branch: BranchDelete,
) -> Result<(), WorkspaceRefusal> {
    ui.send(Message::RemoveWorkspace {
        project_id,
        workspace,
        branch,
        discard_changes: false,
    });
    wait_for(ui, |m| match m {
        Message::WorkspaceRemoved { .. } => Some(Ok(())),
        Message::WorkspaceError { error, .. } => Some(Err(error)),
        _ => None,
    })
}

#[test]
fn a_new_branch_workspace_is_listed_recorded_and_made_beside_the_repository() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);

    let workspace = create(&ui, project_id, new_branch("feat/x")).unwrap();

    let held = record(&ui, project_id);
    let ws = held
        .workspace(workspace)
        .expect("the record is on its project");
    assert_eq!(ws.branch.as_deref(), Some("feat/x"));
    let expected = main.parent().unwrap().join("proj.worktrees").join("feat-x");
    assert_eq!(Path::new(&ws.path), expected);
    assert!(expected.join("a.txt").is_file());

    ui.send(Message::ListWorkspaces {
        project_id: workspace,
    });
    let rows = wait_for(&ui, |m| match m {
        Message::Workspaces {
            project_id: p,
            rows,
        } if p == project_id => Some(rows),
        _ => None,
    });
    assert!(rows[0].main);
    assert_eq!(rows[0].id, Some(project_id));
    assert!(
        rows.iter()
            .any(|row| row.id == Some(workspace) && !row.main)
    );
}

#[test]
fn the_main_branch_is_refused_as_checked_out_in_the_project() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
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
}

#[test]
fn a_file_read_through_the_workspace_id_roots_in_the_worktree() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let workspace = create(&ui, project_id, new_branch("feat/files")).unwrap();
    let ws_path = PathBuf::from(&record(&ui, project_id).workspace(workspace).unwrap().path);
    std::fs::write(ws_path.join("only-here.txt"), "worktree").unwrap();

    ui.send(Message::ReadProjectFile {
        project_id: workspace,
        rel_path: "only-here.txt".to_string(),
        max_bytes: None,
    });
    let bytes = wait_for(&ui, |m| match m {
        Message::ProjectFileContents { contents, .. } => Some(Ok(contents.bytes)),
        Message::ProjectFileError { error, .. } => Some(Err(error)),
        _ => None,
    })
    .expect("the file is in the worktree");
    assert_eq!(bytes, b"worktree");
}

#[test]
fn a_task_created_with_the_workspace_id_lands_in_the_project() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let workspace = create(&ui, project_id, new_branch("feat/tasks")).unwrap();

    ui.send(Message::CreateTask {
        project_id: workspace,
        title: "one store".to_string(),
        session: None,
    });
    let owner = wait_for(&ui, |m| match m {
        Message::TaskCreated { project_id, .. } => Some(project_id),
        _ => None,
    });
    assert_eq!(owner, project_id, "the reply names the owner");

    ui.send(Message::ListWork { project_id });
    let tasks = wait_for(&ui, |m| match m {
        Message::WorkList {
            project_id: p,
            tasks,
            ..
        } if p == project_id => Some(tasks),
        _ => None,
    });
    assert!(tasks.iter().any(|task| task.title == "one store"));
}

/// The list is the project's: `dispatch` reads a workspace id as its owner, so a folder inside the
/// main workspace is read back as the main workspace's folder from a linked workspace too, and the
/// answer names the owner.
#[test]
fn a_kb_folder_resolves_in_the_main_checkout_from_a_linked_workspace() {
    use kubiq_proto::ids::KbSourceId;
    use kubiq_proto::kb::{KbOrigin, KbSource};

    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let workspace = create(&ui, project_id, new_branch("feat/kb")).unwrap();
    let docs = main.join("docs").to_string_lossy().into_owned();
    let source = KbSource {
        id: KbSourceId::generate(),
        name: "docs".to_string(),
        origin: KbOrigin::Folder { path: docs.clone() },
        filter: String::new(),
        access: Default::default(),
        protected: false,
    };

    // Saved from the project (stored relative), then listed from both.
    ui.send(Message::SetKbSources {
        project_id,
        sources: vec![source],
    });
    for asked in [project_id, workspace] {
        ui.send(Message::KbSources { project_id: asked });
        let listed = wait_for(&ui, |m| match m {
            Message::KbSourcesListed {
                project_id: p,
                sources,
            } if p == project_id => Some(sources),
            _ => None,
        });
        match &listed[0].source.origin {
            KbOrigin::Folder { path } => assert_eq!(path, &docs, "asked as {asked:?}"),
            other => panic!("not a folder: {other:?}"),
        }
    }
}

#[test]
fn remove_refuses_uncommitted_changes_and_deletes_a_merged_branch_only() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);

    // Uncommitted changes refuse the remove.
    let dirty = create(&ui, project_id, new_branch("feat/dirty")).unwrap();
    let dirty_path = PathBuf::from(&record(&ui, project_id).workspace(dirty).unwrap().path);
    std::fs::write(dirty_path.join("new.txt"), "x").unwrap();
    assert_eq!(
        remove(&ui, project_id, dirty, BranchDelete::IfMerged),
        Err(WorkspaceRefusal::Uncommitted(1))
    );

    // A branch with nothing of its own is merged: IfMerged deletes it.
    let merged = create(&ui, project_id, new_branch("feat/merged")).unwrap();
    let merged_path = PathBuf::from(&record(&ui, project_id).workspace(merged).unwrap().path);
    remove(&ui, project_id, merged, BranchDelete::IfMerged).unwrap();
    assert!(!merged_path.exists());
    let repo = Repository::open(&main).unwrap();
    assert!(repo.find_branch("feat/merged", BranchType::Local).is_err());

    // A branch with a commit of its own is kept.
    let ahead = create(&ui, project_id, new_branch("feat/ahead")).unwrap();
    let ahead_path = PathBuf::from(&record(&ui, project_id).workspace(ahead).unwrap().path);
    commit_file(&Repository::open(&ahead_path).unwrap(), "b.txt", "b");
    remove(&ui, project_id, ahead, BranchDelete::IfMerged).unwrap();
    assert!(repo.find_branch("feat/ahead", BranchType::Local).is_ok());
    assert!(record(&ui, project_id).workspace(ahead).is_none());
}

#[test]
fn checkout_of_a_branch_a_worktree_holds_is_refused_and_leaves_the_files() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let workspace = create(&ui, project_id, new_branch("feat/held")).unwrap();
    let ws_path = PathBuf::from(&record(&ui, project_id).workspace(workspace).unwrap().path);
    commit_file(&Repository::open(&ws_path).unwrap(), "held.txt", "held");

    ui.send(Message::WriteProjectGit {
        project_id,
        repo: String::new(),
        op: GitWriteOp::Checkout {
            rev: "feat/held".to_string(),
            force: false,
        },
    });
    let error = wait_for(&ui, |m| match m {
        Message::GitError { error, .. } => Some(error),
        _ => None,
    });
    assert!(format!("{error:?}").contains("checked out"), "{error:?}");
    assert!(!main.join("held.txt").exists(), "the files are untouched");
    let repo = Repository::open(&main).unwrap();
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "main");
}

#[test]
fn a_conversation_asking_for_a_refused_workspace_starts_nothing() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let agent_id = AgentId::generate();
    ui.send(Message::StartConversation {
        agent_id,
        project_id,
        session_id: SessionId::generate(),
        rel_path: None,
        agent_type: "claude-code".to_string(),
        account: None,
        definition: None,
        model: None,
        thinking: None,
        mode: None,
        mcps: Vec::new(),
        skills: Vec::new(),
        spawned_by: None,
        grants: Vec::new(),
        policies: Vec::new(),
        remote: None,
        workspace: Some(new_branch("main")),
        system_prompt: None,
    });
    let (asked, error) = wait_for(&ui, |m| match m {
        Message::WorkspaceError {
            agent_id, error, ..
        } => Some((agent_id, error)),
        Message::ConversationStarted { .. } => panic!("a conversation started"),
        _ => None,
    });
    assert_eq!(asked, Some(agent_id));
    assert_eq!(error, WorkspaceRefusal::BranchExists("main".to_string()));
}

#[test]
fn a_conversation_in_a_new_workspace_starts_there_and_tells_its_branch() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let agent_id = AgentId::generate();
    ui.send(Message::StartConversation {
        agent_id,
        project_id,
        session_id: SessionId::generate(),
        rel_path: None,
        agent_type: "claude-code".to_string(),
        account: None,
        definition: None,
        model: None,
        thinking: None,
        mode: None,
        mcps: Vec::new(),
        skills: Vec::new(),
        spawned_by: None,
        grants: Vec::new(),
        policies: Vec::new(),
        remote: None,
        workspace: Some(new_branch("kubiq/agent")),
        system_prompt: None,
    });
    let workspace = wait_for(&ui, |m| match m {
        Message::WorkspaceCreated { workspace, .. } => Some(workspace),
        Message::WorkspaceError { error, .. } => panic!("refused: {error}"),
        _ => None,
    });
    let (root, session, agent) = wait_for(&ui, |m| match m {
        Message::ConversationStarted {
            project_id,
            session,
            agent,
            ..
        } => Some((project_id, session, agent)),
        _ => None,
    });
    assert_eq!(root, workspace);
    assert!(session.worktree);
    assert_eq!(session.branch, "kubiq/agent");
    assert_eq!(agent.branch, "kubiq/agent");

    // The work projection keys the agent on the project, never on the workspace.
    ui.send(Message::ListWork {
        project_id: workspace,
    });
    let (listed, agents) = wait_for(&ui, |m| match m {
        Message::WorkList {
            project_id, agents, ..
        } => Some((project_id, agents)),
        _ => None,
    });
    assert_eq!(listed, project_id);
    assert!(agents.iter().any(|a| a.id == agent_id));
}

#[test]
fn update_project_sent_with_a_workspace_id_renames_the_owner() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let workspace = create(&ui, project_id, new_branch("feat/rename")).unwrap();

    ui.send(Message::UpdateProject {
        project_id: workspace,
        name: Some("renamed".to_string()),
        colour: None,
        custom_colour: None,
        search_excludes: None,
        hidden: None,
        index: None,
        mission_term: None,
        tools: None,
        managed_repos: None,
        runs_on: None,
        definitions_use_global: None,
        definitions_allowed: None,
        lanes: None,
    });
    wait_for(&ui, |m| match m {
        Message::ProjectChanged { project } if project.id() == project_id => {
            assert_eq!(project.record.name, "renamed");
            Some(())
        }
        Message::ProjectError { error, .. } => panic!("the rename was refused: {error}"),
        _ => None,
    });
    assert_eq!(record(&ui, project_id).name, "renamed");
}

#[test]
fn a_pane_started_while_its_workspace_is_being_removed_is_refused() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let workspace = create(&ui, project_id, new_branch("feat/race")).unwrap();

    // Both are queued before the coordinator sees either: the spawn is dispatched while the
    // remove is still on the git thread.
    ui.send(Message::RemoveWorkspace {
        project_id,
        workspace,
        branch: BranchDelete::Keep,
        discard_changes: false,
    });
    ui.send(Message::SpawnWorkspace {
        session_id: SessionId::generate(),
        project_id: workspace,
        rel_path: None,
        agent_type: Some("/bin/sh".to_string()),
        args: vec!["-c".to_string(), "sleep 5".to_string()],
        picks: AgentPicks::default(),
    });
    let error = wait_for(&ui, |m| match m {
        Message::ProjectError { error, .. } => Some(error),
        Message::WorkspaceSpawned { .. } => panic!("a pane started in a root being removed"),
        _ => None,
    });
    assert!(error.contains("being removed"), "{error}");
    wait_for(&ui, |m| match m {
        Message::WorkspaceRemoved { .. } => Some(()),
        _ => None,
    });
}

// ── missions and tasks (D252, phases 3–5) ─────────────────────────────────

fn create_task(ui: &Client, project_id: ProjectId, title: &str) -> TaskId {
    ui.send(Message::CreateTask {
        project_id,
        title: title.to_string(),
        session: None,
    });
    wait_for(ui, |m| match m {
        Message::TaskCreated { task, .. } if task.title == title => Some(task.id),
        _ => None,
    })
}

fn create_mission(
    ui: &Client,
    project_id: ProjectId,
    title: &str,
    include: Vec<TaskId>,
    settings: MissionSettings,
) {
    ui.send(Message::CreateMission {
        project_id,
        mission: Box::new(NewMission {
            title: title.to_string(),
            description: String::new(),
            attachments: vec![],
            include,
            initial_plan: InitialPlan::Paste {
                body: "# Plan\n\nDo it.\n".to_string(),
            },
            settings,
        }),
    });
}

/// A planner and a worker definition, and a harness that reads its prompts and answers nothing.
fn with_agents(ui: &Client) {
    use std::os::unix::fs::PermissionsExt as _;
    let script = tempfile::TempDir::new().unwrap().keep().join("claude");
    std::fs::write(&script, "#!/bin/sh\nexec cat >/dev/null\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = HostSettings {
        // The wrapper of isolation runs this executable again, and a test binary cannot be one.
        isolate_agents: false,
        agent_commands: [("claude-code".to_string(), script.display().to_string())].into(),
        ..HostSettings::default()
    };
    ui.send(Message::SetSettings {
        layer: SettingsLayer::Host,
        value: serde_json::to_string(&settings).unwrap(),
    });
    for tag in ["planner", "worker"] {
        let definition = serde_json::json!({"id": tag, "agent_type": "claude-code", "tags": [tag]});
        ui.send(Message::SaveAgentDefinition {
            definition: serde_json::from_value(definition).unwrap(),
            replaces: None,
        });
    }
}

/// The next agent the host starts: the root it runs in and its record.
fn next_agent(ui: &Client) -> (ProjectId, WorkAgent) {
    wait_for(ui, |m| match m {
        Message::ConversationStarted {
            project_id, agent, ..
        } => Some((project_id, *agent)),
        _ => None,
    })
}

fn definition_of(agent: &WorkAgent) -> &str {
    agent.definition.as_deref().unwrap_or_default()
}

#[test]
fn a_per_mission_mission_launches_in_its_own_workspace_and_reuses_it() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    create_mission(
        &ui,
        project_id,
        "Ship it",
        vec![],
        MissionSettings {
            workspace: MissionWorkspace::PerMission,
            planner: Some("planner".to_string()),
            ..MissionSettings::default()
        },
    );

    // The definition is not there yet, so the launch fails. Its workspace stays.
    let reason = wait_for(&ui, launch_failure);
    assert!(reason.contains("is gone"), "{reason}");
    let record = record(&ui, project_id);
    assert_eq!(record.workspaces.len(), 1);
    let ws = &record.workspaces[0];
    assert_eq!(ws.branch.as_deref(), Some("kubiq/ship-it"));
    let Some(WorkspaceBinding::Mission(mission)) = ws.binding else {
        panic!("bound to {:?}", ws.binding);
    };

    // The user adds the definition and resumes the planner: the same workspace.
    with_agents(&ui);
    ui.send(Message::MissionControl {
        project_id,
        task_id: mission,
        action: MissionAction::ResumePlanner,
    });
    let (root, planner) = next_agent(&ui);
    assert_eq!(definition_of(&planner), "planner");
    assert_eq!(root, ws.id, "the bound workspace is reused");
    let owned = wait_for(&ui, |m| match m {
        Message::MissionPlannerStarted {
            task_id, agent_id, ..
        } => Some((task_id, agent_id)),
        _ => None,
    });
    assert_eq!(owned, (mission, planner.id));
    assert_eq!(workspace_count(&ui, project_id), 1);
}

/// Why a launch failed, from the line on its task.
fn launch_failure(message: Message) -> Option<String> {
    let Message::TaskChanged { task, .. } = message else {
        return None;
    };
    task.comments
        .iter()
        .find(|c| c.event == Some(RunEvent::LaunchFailed))
        .map(|c| c.text.clone())
}

fn workspace_count(ui: &Client, project_id: ProjectId) -> usize {
    record(ui, project_id).workspaces.len()
}

fn per_mission() -> MissionSettings {
    MissionSettings {
        workspace: MissionWorkspace::PerMission,
        ..MissionSettings::default()
    }
}

#[test]
fn a_mission_branch_that_exists_is_checked_out_and_a_held_one_takes_a_new_name() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    // The branch the first mission's workspace takes exists and no worktree holds it.
    let repo = Repository::open(&main).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("kubiq/ship-it", &head, false).unwrap();
    let project_id = add_project(&ui, &main);

    with_agents(&ui);
    create_mission(&ui, project_id, "Ship it", vec![], per_mission());
    let (first, _) = next_agent(&ui);
    // A second mission of the same title: the first one's worktree holds the branch.
    create_mission(&ui, project_id, "Ship it", vec![], per_mission());
    let (second, _) = next_agent(&ui);

    let record = record(&ui, project_id);
    let branch = |id| record.workspace(id).unwrap().branch.clone();
    assert_eq!(branch(first).as_deref(), Some("kubiq/ship-it"));
    assert_eq!(branch(second).as_deref(), Some("kubiq/ship-it-2"));
}

#[test]
fn a_mission_workspace_that_cannot_be_made_is_a_failed_launch() {
    let (_hub, ui) = coordinator();
    // A folder that is not a git repository has no workspaces.
    let main = tempfile::TempDir::new().unwrap().keep().join("proj");
    std::fs::create_dir(&main).unwrap();
    let project_id = add_project(&ui, &main);
    create_mission(
        &ui,
        project_id,
        "Ship it",
        vec![],
        MissionSettings {
            workspace: MissionWorkspace::PerMission,
            ..MissionSettings::default()
        },
    );

    let reason = wait_for(&ui, |m| match m {
        Message::ConversationStarted { .. } => panic!("nothing starts without its workspace"),
        other => launch_failure(other),
    });
    assert!(reason.contains("not a git repository"), "{reason}");
    assert!(record(&ui, project_id).workspaces.is_empty());
}

#[test]
fn a_per_task_mission_gives_each_worker_its_own_bound_workspace() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    with_agents(&ui);
    let first = create_task(&ui, project_id, "first");
    let second = create_task(&ui, project_id, "second");
    create_mission(
        &ui,
        project_id,
        "Two at once",
        vec![first, second],
        MissionSettings {
            workspace: MissionWorkspace::PerTask,
            parallel: 2,
            ..MissionSettings::default()
        },
    );
    let (root, _) = next_agent(&ui);
    assert_eq!(root, project_id, "the planner of a per-task mission runs in main");
    let mission = wait_for(&ui, |m| match m {
        Message::MissionPlannerStarted { task_id, .. } => Some(task_id),
        _ => None,
    });
    for action in [MissionAction::ApprovePlan, MissionAction::StartMission] {
        ui.send(Message::MissionControl {
            project_id,
            task_id: mission,
            action,
        });
    }
    let ((ra, a), (rb, b)) = (next_agent(&ui), next_agent(&ui));
    for agent in [&a, &b] {
        // The definition that Kubiq ships, or the one of this test.
        assert!(definition_of(agent).eq_ignore_ascii_case("worker"));
    }
    assert_ne!(ra, rb, "each worker has its own workspace");
    let tasks = wait_for(&ui, |m| match m {
        Message::MissionChanged { .. } => {
            ui.send(Message::ListWork { project_id });
            None
        }
        Message::WorkList { tasks, .. } => {
            let of = |agent: &WorkAgent| {
                tasks
                    .iter()
                    .find(|t| t.worker == Some(agent.id))
                    .map(|t| t.id)
            };
            of(&a).zip(of(&b))
        }
        _ => None,
    });
    let record = record(&ui, project_id);
    for (root, task) in [(ra, tasks.0), (rb, tasks.1)] {
        let ws = record.workspace(root).expect("recorded");
        assert_eq!(ws.binding, Some(WorkspaceBinding::Task(task)));
        assert!(ws.branch.as_deref().unwrap().starts_with("kubiq/"));
        assert_eq!(ws.base.as_deref(), Some("main"));
    }
}

#[test]
fn a_create_for_a_task_with_a_bound_workspace_answers_that_one() {
    let (_hub, ui) = coordinator();
    let main = a_repo();
    let project_id = add_project(&ui, &main);
    let task = create_task(&ui, project_id, "bound");
    let bound = |name: &str| NewWorkspace {
        binding: Some(WorkspaceBinding::Task(task)),
        ..new_branch(name)
    };
    let first = create(&ui, project_id, bound("feat/a")).unwrap();
    let second = create(&ui, project_id, bound("feat/b")).unwrap();
    assert_eq!(first, second, "no second worktree for the task");
    let record = record(&ui, project_id);
    assert_eq!(record.workspaces.len(), 1);
    assert_eq!(
        record.workspaces[0].binding,
        Some(WorkspaceBinding::Task(task))
    );
}
