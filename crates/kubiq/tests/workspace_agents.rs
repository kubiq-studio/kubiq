//! Agents and workspaces (D252, §6 Agents): the New agent form's Workspace row,
//! and the agents sidebar grouped by workspace.
//!
//! The row defaults to the window's active workspace, sends the root id it names, asks the host
//! for a new workspace with a prefilled branch, and keeps the form up with the host's refusal.
//! The sidebar's grouping is a pure reading of the sessions, tested without a frame.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq::state::agents::workspace_groups;
use kubiq::state::new_agent::{Target, WorkspacePick};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::git::{GitHead, RepoOverview};
use kubiq_proto::ids::{ProjectId, SessionId, TaskId};
use kubiq_proto::messages::{AgentTypeInfo, Message};
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};
use kubiq_proto::workspace::{
    BranchSpec, NewWorkspace, WorkspaceBinding, WorkspaceOrigin, WorkspaceRecord, WorkspaceRefusal,
};

/// Long enough for a message to cross a channel in the same process.
const PATIENCE: Duration = Duration::from_millis(500);

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    project: ProjectId,
    linked: ProjectId,
}

impl Fixture {
    /// A window on a git project with one linked workspace, a harness installed, and the New
    /// agent form up on that harness.
    fn open(cx: &mut TestAppContext) -> Self {
        let snapshot = a_project();
        let project = snapshot.record.id;
        let linked = snapshot.record.workspaces[0].id;
        let (hub, host) = bus::hub();

        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(snapshot);
        });

        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held
            .borrow_mut()
            .take()
            .expect("the window built its state");
        let fixture = Self {
            state,
            window,
            host,
            project,
            linked,
        };

        fixture.host.send(
            To::Everyone,
            Message::GitOverview {
                project_id: project,
                repo: String::new(),
                overview: Some(overview("main")),
            },
        );
        fixture.host.send(
            To::Everyone,
            Message::AgentTypes {
                agent_types: vec![a_harness()],
            },
        );
        cx.run_until_parked();
        let _ = fixture.said();

        fixture
            .window
            .update(cx, |_, window, cx| {
                fixture.state.update(cx, |state, cx| {
                    state.open_new_agent(Default::default(), window, cx);
                    state.pick_new_agent_target(
                        Target::Harness {
                            agent_type: "claude-code".to_string(),
                            account: None,
                        },
                        window,
                        cx,
                    );
                })
            })
            .expect("the window is open");
        cx.run_until_parked();
        fixture
    }

    fn pick(&self, pick: WorkspacePick, cx: &mut TestAppContext) {
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| {
                    state.pick_new_agent_workspace(pick, window, cx)
                })
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    fn start(&self, cx: &mut TestAppContext) -> Option<AgentId> {
        let id = self.state.update(cx, |state, cx| state.start_new_agent(cx));
        cx.run_until_parked();
        id
    }

    fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(PATIENCE) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }

    /// The `StartConversation` the window sent: its project and its workspace request.
    fn started(&self) -> (ProjectId, Option<NewWorkspace>) {
        self.said()
            .into_iter()
            .find_map(|message| match message {
                Message::StartConversation {
                    project_id,
                    workspace,
                    ..
                } => Some((project_id, workspace)),
                _ => None,
            })
            .expect("Start sent a StartConversation")
    }
}

fn overview(branch: &str) -> RepoOverview {
    RepoOverview {
        scoped_to: String::new(),
        head: GitHead::Branch(branch.to_string()),
        upstream: None,
        ahead: None,
        behind: None,
        operation: None,
        counts: None,
        is_bare: false,
        generation: 1,
        remotes: Vec::new(),
        submodules: Vec::new(),
    }
}

fn a_workspace(name: &str, branch: &str, binding: Option<WorkspaceBinding>) -> WorkspaceRecord {
    WorkspaceRecord {
        id: ProjectId::generate(),
        name: name.to_string(),
        path: format!("/tmp/kubiq-ws/{name}"),
        branch: Some(branch.to_string()),
        base: Some("main".to_string()),
        origin: WorkspaceOrigin::Created,
        binding,
        item: None,
    }
}

fn a_record() -> ProjectRecord {
    ProjectRecord {
        id: ProjectId::generate(),
        name: "kubiq".to_string(),
        path: "/tmp/kubiq".to_string(),
        colour: 0,
        custom_colour: None,
        storage: Default::default(),
        temporary: false,
        created_at: Utc::now(),
        last_opened_at: None,
        search_excludes: Vec::new(),
        hidden: Vec::new(),
        index: None,
        mission_term: None,
        tools: Vec::new(),
        managed_repos: Vec::new(),
        lanes: Vec::new(),
        runs_on: None,
        initials: String::new(),
        definitions_use_global: true,
        tools_terminal_env: true,
        tools_shell: None,
        definitions_allowed: Vec::new(),
        harness_agents: Default::default(),
        workspaces: vec![a_workspace("feat-auth", "feat/auth", None)],
    }
}

fn a_project() -> ProjectSnapshot {
    ProjectSnapshot {
        record: a_record(),
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}

fn a_harness() -> AgentTypeInfo {
    AgentTypeInfo {
        id: "claude-code".to_string(),
        label: "Claude Code".to_string(),
        command: "claude".to_string(),
        available: true,
        chat: true,
        acp: false,
        modes: Vec::new(),
        unattended_mode: None,
        keeps_sessions: true,
        quota: Default::default(),
        shares_home: false,
        steers: false,
        device_login: false,
        native_logout: false,
        system_prompt: Default::default(),
    }
}

#[gpui::test]
fn the_workspace_row_defaults_to_the_active_root(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let choices = fixture
        .state
        .read_with(cx, |state, cx| state.new_agent_workspace_choices(cx))
        .expect("a git project offers the Workspace row");
    assert_eq!(choices.active, fixture.project);
    assert_eq!(
        choices.roots[0],
        ("\u{2387} main".to_string(), fixture.project)
    );
    assert_eq!(
        choices.roots[1],
        ("\u{2387} feat/auth".to_string(), fixture.linked)
    );
    assert_eq!(
        fixture
            .state
            .read_with(cx, |state, _| state.new_agent_form().map(|f| f.workspace)),
        Some(None),
        "nothing picked is the active workspace"
    );

    fixture.start(cx);
    let (project_id, workspace) = fixture.started();
    assert_eq!(project_id, fixture.project);
    assert_eq!(workspace, None);
}

#[gpui::test]
fn choosing_a_linked_root_starts_in_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.pick(WorkspacePick::Root(fixture.linked), cx);
    fixture.start(cx);
    let (project_id, workspace) = fixture.started();
    assert_eq!(project_id, fixture.linked);
    assert_eq!(workspace, None);
    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.new_agent_form().is_none()),
        "a start in an existing workspace closes the form"
    );
}

#[gpui::test]
fn new_workspace_asks_the_host_with_the_prefilled_branch(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.pick(WorkspacePick::New, cx);
    let agent_id = fixture.start(cx).expect("Start answered an id");
    let (project_id, workspace) = fixture.started();
    assert_eq!(project_id, fixture.project, "the owner project carries it");
    assert_eq!(
        workspace,
        Some(NewWorkspace {
            branch: BranchSpec::New {
                name: "kubiq/claude-code".to_string(),
                base: Some("main".to_string()),
            },
            binding: None,
            item: None,
        })
    );
    assert_eq!(
        fixture.state.read_with(cx, |state, _| state
            .new_agent_form()
            .and_then(|form| form.workspace_start)),
        Some(agent_id),
        "the form stays up while the host makes the workspace"
    );
    assert_eq!(fixture.start(cx), None, "a second Start waits");
}

#[gpui::test]
fn a_workspace_error_for_the_start_keeps_the_form_open(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.pick(WorkspacePick::New, cx);
    let agent_id = fixture.start(cx).expect("Start answered an id");
    let _ = fixture.said();

    let refusal = WorkspaceRefusal::CheckedOutIn {
        branch: "kubiq/claude-code".to_string(),
        workspace: "feat-auth".to_string(),
        id: Some(fixture.linked),
    };
    fixture.host.send(
        To::Everyone,
        Message::WorkspaceError {
            project_id: fixture.project,
            agent_id: Some(agent_id),
            error: refusal.clone(),
        },
    );
    cx.run_until_parked();

    let error = fixture.state.read_with(cx, |state, _| {
        state
            .new_agent_form()
            .and_then(|form| form.workspace_error.clone())
    });
    assert_eq!(error, Some(refusal), "the form is up, showing the refusal");

    // A retry sends the same id: nothing started under it.
    assert_eq!(fixture.start(cx), Some(agent_id));
}

#[gpui::test]
fn the_start_in_a_new_workspace_closes_the_form_when_it_arrives(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.pick(WorkspacePick::New, cx);
    let agent_id = fixture.start(cx).expect("Start answered an id");
    let _ = fixture.said();
    let session = a_session("kubiq-claude-code", "kubiq/claude-code", true);
    fixture.host.send(
        To::Everyone,
        Message::ConversationStarted {
            project_id: fixture.project,
            agent: Box::new(an_agent(agent_id, &session)),
            session,
            accepts_input: true,
        },
    );
    cx.run_until_parked();
    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.new_agent_form().is_none()),
        "the agent runs in its new workspace, so the form goes"
    );
}

#[gpui::test]
fn a_terminal_start_runs_in_the_picked_root_and_never_in_a_new_one(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let spawned = |said: Vec<Message>| {
        said.into_iter().find_map(|message| match message {
            Message::SpawnWorkspace { project_id, .. } => Some(project_id),
            _ => None,
        })
    };

    fixture.pick(WorkspacePick::New, cx);
    fixture
        .state
        .update(cx, |state, cx| state.start_new_agent_in_terminal(cx));
    cx.run_until_parked();
    assert_eq!(
        spawned(fixture.said()),
        None,
        "New workspace… is a chat start only"
    );

    fixture.pick(WorkspacePick::Root(fixture.linked), cx);
    fixture
        .state
        .update(cx, |state, cx| state.start_new_agent_in_terminal(cx));
    cx.run_until_parked();
    assert_eq!(spawned(fixture.said()), Some(fixture.linked));
}

fn an_agent(id: AgentId, session: &WorkSession) -> WorkAgent {
    WorkAgent {
        id,
        session: session.id,
        task: None,
        parent: None,
        name: "claude".to_string(),
        summary: None,
        title: None,
        definition: None,
        activity: Activity::Ended,
        branch: session.branch.clone(),
        tokens: 0.0,
        harness: "claude-code".to_string(),
        account: String::new(),
        model: String::new(),
        context_pct: 0,
        persistent: false,
        accept_all: false,
        restorable: false,
        debug_dump: None,
        run_dir: None,
        config_dir: None,
        control: Default::default(),
        thread: Vec::new(),
    }
}

/// An agent the host started in a linked workspace the window does not show lands in the root it
/// shows, with the agents screen, under the workspace's heading.
#[gpui::test]
fn an_agent_started_in_a_linked_workspace_lands_in_the_shown_root(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let agent_id = AgentId::generate();
    let session = a_session("feat-auth", "feat/auth", true);
    fixture.host.send(
        To::Everyone,
        Message::ConversationStarted {
            project_id: fixture.linked,
            agent: Box::new(an_agent(agent_id, &session)),
            session,
            accepts_input: true,
        },
    );
    cx.run_until_parked();

    let (held, live, heading, linked_open) = fixture.state.read_with(cx, |state, cx| {
        let open = state
            .held_project(fixture.project)
            .expect("the window holds main");
        let record = WindowRegistry::read(cx)
            .project(fixture.project)
            .map(|snapshot| snapshot.record.clone());
        let sessions: Vec<&WorkSession> = open
            .work
            .sessions
            .iter()
            .filter(|session| open.work.agents.iter().any(|a| a.session == session.id))
            .collect();
        let heading =
            workspace_groups(&sessions, record.as_ref(), Some("main")).and_then(|groups| {
                groups
                    .into_iter()
                    .find(|group| group.sessions.iter().any(|s| s.name == "feat-auth"))
                    .map(|group| (group.key, group.id))
            });
        (
            open.conversations.contains_key(&agent_id),
            open.agents.live.contains(&agent_id),
            heading,
            state.held_project(fixture.linked).is_some(),
        )
    });
    assert!(held, "the conversation lands in the shown root");
    assert!(live, "the agents screen can talk to it");
    assert_eq!(
        heading,
        Some(("feat-auth".to_string(), Some(fixture.linked))),
        "the sidebar lists it under its workspace's heading"
    );
    assert!(!linked_open, "the linked root is not opened for it");
}

/// Send a worker `MissionLaunch` to a window that shows the linked workspace, and read back the
/// root the window started the conversation in and the id it answered with.
fn launch_mission(
    fixture: &Fixture,
    root: Option<ProjectId>,
    cx: &mut TestAppContext,
) -> (Option<ProjectId>, Option<(ProjectId, bool)>) {
    use kubiq_proto::ids::SpawnId;
    use kubiq_proto::messages::{AgentDefinition, TAG_WORKER};
    use kubiq_proto::mission::{LaunchOutcome, LaunchRequest, LaunchRole};

    fixture
        .window
        .update(cx, |_, _, cx| {
            fixture
                .state
                .update(cx, |state, cx| state.switch_workspace(fixture.linked, cx))
        })
        .expect("the window is open");
    cx.run_until_parked();
    fixture.host.send(
        To::Everyone,
        Message::AgentDefinitions {
            definitions: vec![AgentDefinition {
                may_create_workspace: false,
                reach: Default::default(),
                delegates: Default::default(),
                override_system_prompt: false,
                id: "worker".to_string(),
                description: None,
                agent_type: "claude-code".to_string(),
                account: None,
                model: None,
                mode: None,
                thinking: None,
                max_subagents: None,
                prompt: None,
                mcps: Vec::new(),
                skills: Vec::new(),
                mission_assistant: None,
                tags: vec![TAG_WORKER.to_string()],
                disabled: false,
                project: None,
                grants: Vec::new(),
                policies: Vec::new(),
                local: None,
            }],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    let task = TaskId::generate();
    fixture.host.send(
        To::Everyone,
        Message::MissionLaunch {
            project_id: fixture.project,
            task_id: task,
            request: Box::new(LaunchRequest {
                id: SpawnId::generate(),
                role: LaunchRole::Worker,
                task,
                definition: None,
                mcps: Vec::new(),
                prompt: "work".to_string(),
                resume: None,
                persistent: false,
                root,
            }),
        },
    );
    cx.run_until_parked();

    let said = fixture.said();
    let started = said.iter().find_map(|message| match message {
        Message::StartConversation { project_id, .. } => Some(*project_id),
        _ => None,
    });
    let answered = said.iter().find_map(|message| match message {
        Message::MissionLaunched {
            project_id,
            outcome,
            ..
        } => Some((*project_id, matches!(outcome, LaunchOutcome::Launched(_)))),
        _ => None,
    });
    (started, answered)
}

/// A mission launch with no root starts its agent in the main workspace, even in a window that
/// shows a linked one, and the window answers with the owner's id.
#[gpui::test]
fn a_mission_agent_starts_in_the_main_workspace(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let (started, answered) = launch_mission(&fixture, None, cx);
    assert_eq!(
        started,
        Some(fixture.project),
        "the mission's agent starts in the main workspace"
    );
    assert_eq!(answered, Some((fixture.project, true)));
}

/// A mission launch with a root the host chose (D252) starts its agent in that workspace. The answer
/// still carries the owner's id.
#[gpui::test]
fn a_mission_agent_starts_in_the_root_the_host_chose(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let (started, answered) = launch_mission(&fixture, Some(fixture.linked), cx);
    assert_eq!(
        started,
        Some(fixture.linked),
        "the mission's agent starts in the linked workspace"
    );
    assert_eq!(answered, Some((fixture.project, true)));
}

/// Put one task on the project and, when `bound`, a linked workspace bound to it. Answers the task
/// and the bound workspace's id.
fn a_task_with_workspace(
    fixture: &Fixture,
    bound: bool,
    cx: &mut TestAppContext,
) -> (TaskId, Option<ProjectId>) {
    let mut task = kubiq_proto::work::TaskRecord::new("Fix the login".into(), None, Utc::now());
    task.key = Some("T-7".into());
    let task_id = task.id;
    fixture.host.send(
        To::Everyone,
        Message::WorkList {
            project_id: fixture.project,
            sessions: Vec::new(),
            agents: Vec::new(),
            tasks: vec![task],
        },
    );
    let mut snapshot = a_project();
    snapshot.record.id = fixture.project;
    snapshot.record.workspaces[0].id = fixture.linked;
    let bound_id = bound.then(|| {
        let ws = a_workspace(
            "kubiq-T-7",
            "kubiq/T-7-fix-the-login",
            Some(WorkspaceBinding::Task(task_id)),
        );
        let id = ws.id;
        snapshot.record.workspaces.push(ws);
        id
    });
    fixture
        .host
        .send(To::Everyone, Message::ProjectChanged { project: snapshot });
    cx.run_until_parked();
    let _ = fixture.said();
    (task_id, bound_id)
}

fn assign(fixture: &Fixture, task_id: TaskId, cx: &mut TestAppContext) {
    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture.state.update(cx, |state, cx| {
                state.assign_task_to_agent(task_id, window, cx)
            })
        })
        .expect("the window is open");
    cx.run_until_parked();
}

/// A board card's **Assign to an agent** defaults the Workspace row to the task's bound workspace
/// (D252).
#[gpui::test]
fn assign_defaults_to_the_task_s_bound_workspace(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let (task_id, bound) = a_task_with_workspace(&fixture, true, cx);
    assign(&fixture, task_id, cx);
    let pick = fixture.state.read_with(cx, |state, _| {
        state.workbench.new_agent.as_ref().and_then(|f| f.workspace)
    });
    assert_eq!(pick, bound.map(WorkspacePick::Root));
}

/// With no bound workspace, **Assign to an agent** defaults to **New workspace…** named for the
/// task, and the start binds the new workspace to the task.
#[gpui::test]
fn assign_without_a_bound_workspace_creates_one_for_the_task(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let (task_id, _) = a_task_with_workspace(&fixture, false, cx);
    assign(&fixture, task_id, cx);
    let (pick, name) = fixture.state.read_with(cx, |state, cx| {
        (
            state.workbench.new_agent.as_ref().and_then(|f| f.workspace),
            state.workspace_name_input.read(cx).value().to_string(),
        )
    });
    assert_eq!(pick, Some(WorkspacePick::New));
    assert_eq!(name, "kubiq/T-7-fix-the-login");

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture.state.update(cx, |state, cx| {
                state.pick_new_agent_target(
                    Target::Harness {
                        agent_type: "claude-code".to_string(),
                        account: None,
                    },
                    window,
                    cx,
                )
            })
        })
        .expect("the window is open");
    cx.run_until_parked();
    let _ = fixture.start(cx);
    let (_, workspace) = fixture.started();
    assert_eq!(
        workspace.and_then(|ws| ws.binding),
        Some(WorkspaceBinding::Task(task_id))
    );
}

fn a_session(name: &str, branch: &str, worktree: bool) -> WorkSession {
    WorkSession {
        id: SessionId::generate(),
        name: name.to_string(),
        branch: branch.to_string(),
        worktree,
    }
}

#[test]
fn the_sidebar_groups_by_workspace_once_a_linked_one_has_agents() {
    let mut record = a_record();
    let task = TaskId::generate();
    record.workspaces.push(a_workspace(
        "fix-login",
        "fix/login",
        Some(WorkspaceBinding::Task(task)),
    ));
    let main = a_session("kubiq", "main", false);
    let other_main = a_session("scratch", "main", false);
    let auth = a_session("feat-auth", "feat/auth", true);
    let login = a_session("fix-login", "fix/login", true);

    // Only the main workspace has agents: no heading.
    assert_eq!(
        workspace_groups(&[&main, &other_main], Some(&record), None),
        None
    );

    // The linked ones come in the catalogue's order, after the main one.
    let groups = workspace_groups(
        &[&login, &main, &auth, &other_main],
        Some(&record),
        Some("main"),
    )
    .expect("a linked workspace has agents");
    let read: Vec<(&str, &str, usize)> = groups
        .iter()
        .map(|group| {
            (
                group.key.as_str(),
                group.branch.as_str(),
                group.sessions.len(),
            )
        })
        .collect();
    assert_eq!(
        read,
        vec![
            ("", "main", 2),
            ("feat-auth", "feat/auth", 1),
            ("fix-login", "fix/login", 1)
        ]
    );
    assert_eq!(groups[0].id, Some(record.id));
    assert_eq!(groups[1].id, Some(record.workspaces[0].id));
    assert_eq!(groups[2].binding, Some(WorkspaceBinding::Task(task)));
}
