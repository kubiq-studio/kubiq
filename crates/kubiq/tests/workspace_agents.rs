//! Agents and workspaces (D252, §6 Agents): the New agent form's Workspace row,
//! and the agents sidebar grouped by workspace.
//!
//! The row defaults to the window's active workspace, sends the root id it names, asks the host
//! for a new workspace with a prefilled branch, and keeps the form up with the host's refusal.
//! The sidebar's grouping is a pure reading of the sessions, tested without a frame.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub, KubiqStatus};
use kubiq::state::WindowRegistry;
use kubiq::state::agents::workspace_groups;
use kubiq::state::new_agent::{Target, WorkspacePick};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::git::{GitHead, RepoOverview};
use kubiq_proto::ids::{ProjectId, SessionId, TaskId};
use kubiq_proto::messages::{AgentTypeInfo, Message};
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot, Scope};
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
        system: false,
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

/// The Kubiq agent has a side panel, and a project that no list shows (`D329`, `D342`, `D345`).
#[gpui::test]
fn the_kubiq_agent_lives_in_a_side_panel_and_in_no_list(cx: &mut TestAppContext) {
    use kubiq::state::RailMode;
    use kubiq::state::dock::PanelKind;
    let fixture = Fixture::open(cx);
    fixture.said();
    let asked = |said: Vec<Message>| {
        said.into_iter().find_map(|message| match message {
            Message::OpenKubiqAgent { start } => Some(start),
            _ => None,
        })
    };
    let tell = |cx: &mut TestAppContext, message: Message| {
        fixture.host.send(bus::To::Everyone, message);
        cx.run_until_parked();
    };
    fixture
        .state
        .update(cx, |state, cx| state.show_kubiq_agent(cx));
    cx.run_until_parked();
    assert_eq!(asked(fixture.said()), Some(false));

    let mut record = a_record();
    record.id = ProjectId::generate();
    record.name = "Kubiq".to_string();
    record.workspaces.clear();
    record.system = true;
    let system = record.id;
    let project = ProjectSnapshot {
        record,
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-agent-workarea".to_string(),
    };
    tell(cx, Message::ProjectAdded { project });
    tell(
        cx,
        Message::KubiqAgent {
            project_id: Some(system),
            error: None,
        },
    );
    let held = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::ProjectsHeld { projects, .. } => Some(projects),
            _ => None,
        });
    assert!(held.unwrap().contains(&system), "the host hears of it");
    fixture.state.read_with(cx, |state, cx| {
        let registry = WindowRegistry::read(cx);
        assert!(!state.window_projects(cx).contains(&system));
        assert!(state.held_projects(cx).contains(&system));
        assert!(registry.all().all(|it| it.record.id != system));
        assert!(!registry.all_matching("").contains(&system));
        assert_ne!(registry.most_recent(), Some(system));
        assert!(
            !state
                .project_groups_unfiltered(cx)
                .history
                .contains(&system)
        );
        assert_ne!(state.project(cx), Some(system));
    });

    fixture
        .state
        .update(cx, |state, cx| state.start_kubiq_agent(cx));
    assert_eq!(asked(fixture.said()), Some(true));
    let session = a_session("s", "", false);
    let started = |agent, session: &WorkSession| Message::ConversationStarted {
        project_id: system,
        agent: Box::new(agent),
        session: session.clone(),
        accepts_input: true,
    };
    let agent = AgentId::generate();
    tell(cx, started(an_agent(agent, &session), &session));
    // An agent that it starts at home does not take its place.
    let mut child = an_agent(AgentId::generate(), &session);
    child.parent = Some(agent);
    tell(cx, started(child, &session));
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.kubiq_agent(cx), Some(agent));
        assert_eq!(
            state.agent_for_slot(kubiq::state::agents::KUBIQ_SLOT, cx),
            Some(agent),
            "the composer of the panel sends to it"
        );
    });

    // A link to the project goes to the panel, and the window still shows its own project.
    let before = fixture.state.read_with(cx, |state, cx| state.project(cx));
    fixture.state.update(cx, |state, cx| {
        state.set_rail_mode(RailMode::IDE, cx);
        state.activate_project(system, cx);
    });
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.workbench.rail_mode, RailMode::IDE, "the mode stays");
        assert!(state.holds_panel(&PanelKind::KubiqAgent));
        assert!(state.in_kubiq_panel(agent, cx));
        assert_eq!(state.project(cx), before);
    });

    // Its board and its wiki are screens of their own (`D336`). Another mode goes back to the
    // project of the user, in that mode, and no list shows the system project meanwhile.
    for mode in [RailMode::TASKS, RailMode::KB] {
        fixture.state.update(cx, |state, cx| {
            assert!(state.show_kubiq_place(mode, cx));
        });
        cx.run_until_parked();
        fixture.state.read_with(cx, |state, cx| {
            assert_eq!(state.project(cx), Some(system));
            assert_eq!(state.workbench.rail_mode, mode);
            assert!(!state.window_projects(cx).contains(&system));
        });
        fixture
            .state
            .update(cx, |state, cx| state.set_rail_mode(RailMode::IDE, cx));
        cx.run_until_parked();
        fixture.state.read_with(cx, |state, cx| {
            assert_eq!(state.project(cx), before);
            assert_eq!(state.workbench.rail_mode, RailMode::IDE);
        });
    }
    fixture.said();
    fixture.state.update(cx, |state, cx| {
        state.show_kubiq_place(RailMode::TASKS, cx);
        state.activate_project(before.unwrap(), cx);
    });
    cx.run_until_parked();
    fixture
        .state
        .read_with(cx, |state, cx| assert_eq!(state.project(cx), before));
    let opened: Vec<ProjectId> = fixture
        .said()
        .into_iter()
        .filter_map(|message| match message {
            Message::OpenedProject { project_id } => Some(project_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        [system, before.unwrap()],
        "the host watches the one on screen"
    );

    // In a project the agent opens as a column, and the project does not get it.
    fixture.state.update(cx, |state, cx| {
        state.set_rail_mode(RailMode::AGENTS, cx);
        state.wake_kubiq_agent(cx);
    });
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.workbench.rail_mode, RailMode::AGENTS);
        assert!(state.agents(cx).unwrap().on_screen(agent));
        assert!(state.conversation(agent, cx).is_none());
        assert!(state.teams_conversation(agent, cx).is_some());
    });

    // **Close**, and then a start: the new conversation is the Kubiq agent. **Close** removes the
    // chat tab, and a start with no tab was lost.
    tell(cx, Message::ConversationDeleted { agent_id: agent });
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.kubiq_status(cx), KubiqStatus::Off);
        assert!(!state.agents(cx).unwrap().on_screen(agent));
    });
    fixture.said();
    fixture
        .state
        .update(cx, |state, cx| state.wake_kubiq_agent(cx));
    assert_eq!(asked(fixture.said()), Some(true));
    let second = AgentId::generate();
    tell(cx, started(an_agent(second, &session), &session));
    tell(
        cx,
        Message::KubiqAgent {
            project_id: Some(system),
            error: None,
        },
    );
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.kubiq_status(cx), KubiqStatus::Here(second));
        assert!(
            state.agents(cx).unwrap().on_screen(second),
            "it shows in the mode that started it"
        );
    });

    // Over the window the columns hold the agents of every project, and the list is one list.
    fixture.state.update(cx, |state, cx| {
        state.set_rail_mode(RailMode::TEAMS_ALL, cx);
        state.pick_listed_agent(second, cx);
    });
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, cx| {
        assert!(state.explorer_agents(cx).unwrap().is_live(second));
    });
    fixture.state.update(cx, |state, cx| {
        state.set_rail_mode(RailMode::AGENTS_ALL, cx);
        state.pick_listed_agent(second, cx);
    });
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.project(cx), before, "the project on screen stays");
        assert!(state.agents(cx).unwrap().on_screen(second));
        assert!(state.agents_work(cx).unwrap().agent(second).is_some());
    });
    // Focus mode finds the columns of the window, and not those of the project on screen.
    fixture.state.update(cx, |state, cx| {
        state.set_rail_mode(RailMode::AGENTS, cx);
        state.close_all_conversations(cx);
        state.set_rail_mode(RailMode::AGENTS_ALL, cx);
        let slot = state.agents(cx).unwrap().columns[0].slot;
        let host = kubiq::state::ChatHost::Column(slot);
        assert_eq!(state.chat_host_slot(host, cx), Some(slot));
    });
}

/// The rail's entry opens and closes the panel in the mode on screen. The mode and the project stay,
/// and each mode keeps its own answer (`D345`).
#[gpui::test]
fn the_rail_entry_toggles_the_kubiq_agent_in_each_mode(cx: &mut TestAppContext) {
    use kubiq::state::RailMode;
    let fixture = Fixture::open(cx);
    fixture
        .state
        .update(cx, |state, cx| state.close_new_agent(cx));
    let project = fixture.state.read_with(cx, |state, cx| state.project(cx));
    let click = |cx: &mut TestAppContext| {
        fixture
            .state
            .update(cx, |state, cx| state.toggle_kubiq_panel(cx));
        cx.run_until_parked();
    };
    let shown = |cx: &mut TestAppContext| {
        fixture
            .state
            .read_with(cx, |state, cx| state.kubiq_panel_shown(cx))
    };
    let go = |cx: &mut TestAppContext, mode| {
        fixture
            .state
            .update(cx, |state, cx| state.set_rail_mode(mode, cx));
        cx.run_until_parked();
    };
    for mode in [
        RailMode::IDE,
        RailMode::GIT,
        RailMode::AGENTS,
        RailMode::TASKS,
        RailMode::TEAMS_ALL,
        RailMode::CONTROL,
    ] {
        go(cx, mode);
        assert!(!shown(cx), "{}: closed until it is opened there", mode.label());
        click(cx);
        assert!(shown(cx), "{}: the click opens it", mode.label());
        fixture.state.read_with(cx, |state, cx| {
            assert_eq!(state.workbench.rail_mode, mode, "the mode stays");
            assert_eq!(state.project(cx), project, "the project stays");
        });
        if mode != RailMode::IDE {
            click(cx);
            assert!(!shown(cx), "{}: the second click closes it", mode.label());
        }
    }
    go(cx, RailMode::IDE);
    assert!(shown(cx), "the mode that had it open brings it back");
}

/// One click starts the agent in a window that does not hold its project yet. The start waits for
/// the preferences of that project, because they can name a chat that comes back. An error ends the
/// wait and stays to be read (`D342`).
#[gpui::test]
fn one_click_starts_the_kubiq_agent_with_no_project_yet(cx: &mut TestAppContext) {
    use kubiq::state::RailMode;
    let fixture = Fixture::open(cx);
    fixture.said();
    let asked = |said: Vec<Message>| -> Vec<bool> {
        said.into_iter()
            .filter_map(|message| match message {
                Message::OpenKubiqAgent { start } => Some(start),
                _ => None,
            })
            .collect()
    };
    let tell = |cx: &mut TestAppContext, message: Message| {
        fixture.host.send(bus::To::Everyone, message);
        cx.run_until_parked();
    };
    let wake = |cx: &mut TestAppContext| {
        fixture
            .state
            .update(cx, |state, cx| state.wake_kubiq_agent(cx));
        cx.run_until_parked();
    };
    fixture
        .state
        .update(cx, |state, cx| state.set_rail_mode(RailMode::AGENTS, cx));
    wake(cx);
    assert_eq!(asked(fixture.said()), [false], "the project comes first");
    let refused = Message::KubiqAgent {
        project_id: None,
        error: Some("no harness is installed on this machine".to_string()),
    };
    tell(cx, refused);
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.kubiq_status(cx), KubiqStatus::Off);
        assert!(state.stats.kubiq.error.is_some());
    });

    wake(cx);
    fixture.said();
    let mut record = a_record();
    record.id = ProjectId::generate();
    record.workspaces.clear();
    record.system = true;
    let system = record.id;
    let project = ProjectSnapshot {
        record,
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-agent-workarea".to_string(),
    };
    tell(cx, Message::ProjectAdded { project });
    tell(
        cx,
        Message::KubiqAgent {
            project_id: Some(system),
            error: None,
        },
    );
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.kubiq_status(cx), KubiqStatus::Starting);
    });
    let preferences = || Message::Preferences {
        scope: Scope::Project(system),
        value: None,
    };
    let said = fixture.said();
    assert!(
        said.iter().any(|message| matches!(
            message,
            Message::GetPreferences { scope: Scope::Project(id) } if *id == system
        )),
        "the window asks for the chat that the project was left with"
    );
    assert_eq!(asked(said), Vec::<bool>::new());
    tell(cx, preferences());
    assert_eq!(asked(fixture.said()), [true]);
    tell(cx, preferences());
    assert_eq!(asked(fixture.said()), Vec::<bool>::new(), "one start");
}

/// The panel asks for the project alone. A click before the answer is still a start (`D342`).
#[gpui::test]
fn a_click_while_the_panel_asks_for_the_project_starts_the_agent(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture
        .state
        .update(cx, |state, cx| state.show_kubiq_agent(cx));
    cx.run_until_parked();
    fixture.state.update(cx, |state, cx| {
        assert_eq!(state.kubiq_status(cx), KubiqStatus::Starting);
        assert!(!state.stats.kubiq.wake, "the panel starts nothing");
        state.wake_kubiq_agent(cx);
        assert!(state.stats.kubiq.wake, "the start waits for the project");
    });
}
