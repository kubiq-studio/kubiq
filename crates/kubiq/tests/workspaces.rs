//! Workspaces in a window (D250, D254), through a real window and a fake bus:
//! open a project, hear its workspaces, create one, show it, route a data reply into it, remove
//! it, and land back on the main workspace.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::workspace::{
    BranchDelete, BranchSpec, WorkspaceOrigin, WorkspaceRecord, WorkspaceRow,
};

const PATIENCE: Duration = Duration::from_millis(300);

fn project(workspaces: Vec<WorkspaceRecord>, id: ProjectId) -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id,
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
            workspaces,
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    project: ProjectId,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        let snapshot = project(Vec::new(), ProjectId::generate());
        let project = snapshot.record.id;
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
        Self {
            state,
            window,
            host,
            project,
        }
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

    fn deliver(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, message);
        cx.run_until_parked();
    }

    fn act(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>),
    ) {
        let state = self.state.clone();
        self.window
            .update(cx, |_, window, cx| {
                state.update(cx, |s, cx| f(s, window, cx))
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    fn shown(&self, cx: &mut TestAppContext) -> Option<ProjectId> {
        let state = self.state.clone();
        cx.update(|cx| state.read(cx).project(cx))
    }
}

fn main_row(p: ProjectId) -> WorkspaceRow {
    WorkspaceRow {
        id: Some(p),
        name: "kubiq".into(),
        path: "/tmp/kubiq".into(),
        branch: Some("main".into()),
        main: true,
        ..Default::default()
    }
}

#[gpui::test]
fn a_workspace_is_created_shown_fed_and_removed(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let p = fx.project;

    // Opening the project asks for its workspaces.
    let said = fx.said();
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::ListWorkspaces { project_id } if *project_id == p)),
        "opening a project asks for its workspaces"
    );

    fx.deliver(
        Message::Workspaces {
            project_id: p,
            rows: vec![main_row(p)],
        },
        cx,
    );
    let state = fx.state.clone();
    let rows = cx.update(|cx| state.read(cx).workspace_rows(p, cx).map(<[_]>::len));
    assert_eq!(rows, Some(1));

    // New workspace: the dialog defaults the base to the main workspace's branch.
    fx.act(cx, |s, window, cx| {
        s.open_new_workspace(p, window, cx);
        s.workspace_name_input
            .update(cx, |input, cx| input.set_value("feat/auth", window, cx));
        s.create_workspace(cx);
    });
    let said = fx.said();
    let spec = said.iter().find_map(|m| match m {
        Message::CreateWorkspace { project_id, spec } if *project_id == p => {
            Some(spec.branch.clone())
        }
        _ => None,
    });
    assert_eq!(
        spec,
        Some(BranchSpec::New {
            name: "feat/auth".into(),
            base: Some("main".into())
        })
    );

    // The host answers: created, then the catalogue snapshot carrying the record.
    let ws = ProjectId::generate();
    fx.deliver(
        Message::WorkspaceCreated {
            project_id: p,
            workspace: ws,
        },
        cx,
    );
    let record = WorkspaceRecord {
        id: ws,
        name: "feat-auth".into(),
        path: "/tmp/kubiq.worktrees/feat-auth".into(),
        branch: Some("feat/auth".into()),
        base: Some("main".into()),
        origin: WorkspaceOrigin::Created,
        binding: None,
        item: None,
    };
    fx.deliver(
        Message::ProjectChanged {
            project: project(vec![record], p),
        },
        cx,
    );
    assert_eq!(fx.shown(cx), Some(ws), "the window shows the new workspace");
    let state = fx.state.clone();
    let (dialog, linked, owner, listed) = cx.update(|cx| {
        let s = state.read(cx);
        (
            s.workbench.new_workspace.is_some(),
            s.is_workspace(ws, cx),
            s.project_of(ws, cx),
            WindowRegistry::read(cx).all().count(),
        )
    });
    assert!(!dialog, "the dialog closes on WorkspaceCreated");
    assert!(linked);
    assert_eq!(owner, p);
    assert_eq!(listed, 1, "a workspace is never listed as a project");

    // Rooted messages carry the workspace's id.
    let said = fx.said();
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::ProjectTree { project_id, .. } if *project_id == ws)),
        "the tree of the new root is asked with its own id"
    );

    // A data reply with the owner's id lands in the shown root.
    fx.deliver(
        Message::WorkList {
            project_id: p,
            sessions: Vec::new(),
            agents: Vec::new(),
            tasks: vec![kubiq_proto::work::TaskRecord::new(
                "Check the token".to_string(),
                None,
                Utc::now(),
            )],
        },
        cx,
    );
    let state = fx.state.clone();
    let tasks = cx.update(|cx| {
        state
            .read(cx)
            .held_project(ws)
            .map(|open| open.work.tasks.len())
    });
    assert_eq!(
        tasks,
        Some(1),
        "the owner's reply reaches the workspace on screen"
    );

    // Remove: the request names the workspace, and the answer puts the window back on main.
    fx.deliver(
        Message::Workspaces {
            project_id: p,
            rows: vec![
                main_row(p),
                WorkspaceRow {
                    id: Some(ws),
                    branch: Some("feat/auth".into()),
                    merged: true,
                    ..Default::default()
                },
            ],
        },
        cx,
    );
    fx.act(cx, |s, _, cx| {
        s.open_remove_workspace(p, ws, cx);
        s.remove_workspace(false, cx);
    });
    let said = fx.said();
    assert!(said.iter().any(|m| matches!(
        m,
        Message::RemoveWorkspace { workspace, branch: BranchDelete::IfMerged, discard_changes: false, .. }
            if *workspace == ws
    )));
    fx.deliver(
        Message::WorkspaceRemoved {
            project_id: p,
            workspace: ws,
        },
        cx,
    );
    fx.deliver(
        Message::ProjectChanged {
            project: project(Vec::new(), p),
        },
        cx,
    );
    assert_eq!(
        fx.shown(cx),
        Some(p),
        "the window is back on the main workspace"
    );
    let state = fx.state.clone();
    let (gone, dialog) = cx.update(|cx| {
        let s = state.read(cx);
        (
            s.held_project(ws).is_none(),
            s.workbench.remove_workspace.is_some(),
        )
    });
    assert!(gone, "the removed root's state is dropped");
    assert!(!dialog);
}

#[gpui::test]
fn a_switch_keeps_the_left_root_open_and_asks_its_data_again(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(
        Message::ProjectChanged {
            project: project(
                vec![WorkspaceRecord {
                    id: ws,
                    name: "b".into(),
                    path: "/tmp/kubiq.worktrees/b".into(),
                    branch: Some("b".into()),
                    base: None,
                    origin: WorkspaceOrigin::Adopted,
                    binding: None,
                    item: None,
                }],
                p,
            ),
        },
        cx,
    );
    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    assert_eq!(fx.shown(cx), Some(ws));
    let state = fx.state.clone();
    assert!(
        cx.update(|cx| state.read(cx).held_project(p).is_some()),
        "main stays open"
    );
    fx.said();

    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));
    assert_eq!(fx.shown(cx), Some(p));
    let said = fx.said();
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::ListWork { project_id } if *project_id == p)),
        "the root back on screen asks its work again"
    );
    assert!(
        cx.update(|cx| state.read(cx).held_project(ws).is_some()),
        "the workspace stays open"
    );
}

/// A task's **Create workspace** (D252, by hand): one `CreateWorkspace` with a new branch named for
/// the task and bound to it. The window switches to the workspace the host answers with.
#[gpui::test]
fn create_workspace_on_a_task_sends_the_bound_spec_and_shows_it(cx: &mut TestAppContext) {
    use kubiq_proto::workspace::{NewWorkspace, WorkspaceBinding};

    let fx = Fixture::open(cx);
    let p = fx.project;
    let mut task = kubiq_proto::work::TaskRecord::new("Fix the login".into(), None, Utc::now());
    task.key = Some("T-12".into());
    let task_id = task.id;
    fx.deliver(
        Message::WorkList {
            project_id: p,
            sessions: Vec::new(),
            agents: Vec::new(),
            tasks: vec![task],
        },
        cx,
    );
    fx.said();

    fx.act(cx, |s, _, cx| s.create_task_workspace(task_id, cx));
    let spec = fx.said().into_iter().find_map(|m| match m {
        Message::CreateWorkspace { project_id, spec } if project_id == p => Some(spec),
        _ => None,
    });
    assert_eq!(
        spec,
        Some(NewWorkspace {
            branch: BranchSpec::New {
                name: "kubiq/T-12-fix-the-login".into(),
                base: None,
            },
            binding: Some(WorkspaceBinding::Task(task_id)),
            item: None,
        })
    );

    let ws = ProjectId::generate();
    fx.deliver(
        Message::WorkspaceCreated {
            project_id: p,
            workspace: ws,
        },
        cx,
    );
    fx.deliver(
        Message::ProjectChanged {
            project: project(
                vec![WorkspaceRecord {
                    id: ws,
                    name: "kubiq-T-12-fix-the-login".into(),
                    path: "/tmp/kubiq.worktrees/kubiq-T-12-fix-the-login".into(),
                    branch: Some("kubiq/T-12-fix-the-login".into()),
                    base: Some("main".into()),
                    origin: WorkspaceOrigin::Created,
                    binding: Some(WorkspaceBinding::Task(task_id)),
                    item: None,
                }],
                p,
            ),
        },
        cx,
    );
    assert_eq!(
        fx.shown(cx),
        Some(ws),
        "the window shows the task's workspace"
    );
    let state = fx.state.clone();
    let (branch, pending) = cx.update(|cx| {
        let s = state.read(cx);
        (
            s.bound_branch(p, WorkspaceBinding::Task(task_id), cx),
            s.task_workspace.is_some(),
        )
    });
    assert_eq!(branch, Some((ws, "kubiq/T-12-fix-the-login".to_string())));
    assert!(!pending, "the card's Create is answered");
}

/// **Open workspace** on a task with a bound workspace switches the window to it, and a refused
/// Create is held for the task detail.
#[gpui::test]
fn open_workspace_switches_and_a_refused_create_is_kept(cx: &mut TestAppContext) {
    use kubiq_proto::workspace::{WorkspaceBinding, WorkspaceRefusal};

    let fx = Fixture::open(cx);
    let p = fx.project;
    let task = kubiq_proto::work::TaskRecord::new("Bound".into(), None, Utc::now());
    let task_id = task.id;
    let ws = ProjectId::generate();
    fx.deliver(
        Message::WorkList {
            project_id: p,
            sessions: Vec::new(),
            agents: Vec::new(),
            tasks: vec![task],
        },
        cx,
    );
    fx.deliver(
        Message::ProjectChanged {
            project: project(
                vec![WorkspaceRecord {
                    id: ws,
                    name: "kubiq-bound".into(),
                    path: "/tmp/kubiq.worktrees/kubiq-bound".into(),
                    branch: Some("kubiq/bound".into()),
                    base: None,
                    origin: WorkspaceOrigin::Created,
                    binding: Some(WorkspaceBinding::Task(task_id)),
                    item: None,
                }],
                p,
            ),
        },
        cx,
    );
    fx.act(cx, |s, _, cx| {
        s.open_bound_workspace(WorkspaceBinding::Task(task_id), cx)
    });
    assert_eq!(
        fx.shown(cx),
        Some(ws),
        "Open workspace shows the bound workspace"
    );

    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));
    fx.act(cx, |s, _, cx| s.create_task_workspace(task_id, cx));
    fx.deliver(
        Message::WorkspaceError {
            project_id: p,
            agent_id: None,
            error: WorkspaceRefusal::BranchExists("kubiq/bound".into()),
        },
        cx,
    );
    let state = fx.state.clone();
    let held = cx.update(|cx| state.read(cx).task_workspace.clone());
    assert_eq!(
        held,
        Some((
            task_id,
            p,
            Some(WorkspaceRefusal::BranchExists("kubiq/bound".into()))
        ))
    );
    assert_eq!(fx.shown(cx), Some(p));
}

/// A pending task create takes a refusal only from its own project, and a `ProjectError` for that
/// project ends it too.
#[gpui::test]
fn a_pending_task_create_ignores_other_projects_and_ends_on_a_project_error(
    cx: &mut TestAppContext,
) {
    use kubiq_proto::workspace::WorkspaceRefusal;

    let fx = Fixture::open(cx);
    let p = fx.project;
    let task = kubiq_proto::work::TaskRecord::new("Pending".into(), None, Utc::now());
    let task_id = task.id;
    fx.deliver(
        Message::WorkList {
            project_id: p,
            sessions: Vec::new(),
            agents: Vec::new(),
            tasks: vec![task],
        },
        cx,
    );
    fx.act(cx, |s, _, cx| s.create_task_workspace(task_id, cx));

    // Another project's refusal is not ours.
    fx.deliver(
        Message::WorkspaceError {
            project_id: ProjectId::generate(),
            agent_id: None,
            error: WorkspaceRefusal::NotARepository,
        },
        cx,
    );
    let state = fx.state.clone();
    let held = cx.update(|cx| state.read(cx).task_workspace.clone());
    assert_eq!(held, Some((task_id, p, None)), "still pending");

    // A project error for another project is not ours either.
    fx.deliver(
        Message::ProjectError {
            project_id: Some(ProjectId::generate()),
            error: "elsewhere".into(),
        },
        cx,
    );
    let held = cx.update(|cx| state.read(cx).task_workspace.clone());
    assert_eq!(held, Some((task_id, p, None)), "still pending");

    // A project error for ours ends the create with its message.
    fx.deliver(
        Message::ProjectError {
            project_id: Some(p),
            error: "disk full".into(),
        },
        cx,
    );
    let held = cx.update(|cx| state.read(cx).task_workspace.clone());
    assert_eq!(
        held,
        Some((task_id, p, Some(WorkspaceRefusal::Git("disk full".into()))))
    );

    // Once ended, a late refusal does not overwrite it.
    fx.deliver(
        Message::WorkspaceError {
            project_id: p,
            agent_id: None,
            error: WorkspaceRefusal::NotARepository,
        },
        cx,
    );
    let held = cx.update(|cx| state.read(cx).task_workspace.clone());
    assert_eq!(
        held,
        Some((task_id, p, Some(WorkspaceRefusal::Git("disk full".into()))))
    );
}

#[gpui::test]
fn the_handoff_pushes_the_workspace_and_links_its_pull_request(cx: &mut TestAppContext) {
    use kubiq_proto::git::{GitHead, GitRemote, GitWriteOp, RepoOverview};

    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    let record = WorkspaceRecord {
        id: ws,
        name: "feat-auth".into(),
        path: "/tmp/kubiq.worktrees/feat-auth".into(),
        branch: Some("feat/auth".into()),
        base: Some("origin/main".into()),
        origin: WorkspaceOrigin::Created,
        binding: None,
        item: None,
    };
    fx.deliver(
        Message::ProjectChanged {
            project: project(vec![record], p),
        },
        cx,
    );
    let row = WorkspaceRow {
        id: Some(ws),
        name: "feat-auth".into(),
        path: "/tmp/kubiq.worktrees/feat-auth".into(),
        branch: Some("feat/auth".into()),
        base: Some("origin/main".into()),
        ..Default::default()
    };
    fx.deliver(
        Message::Workspaces {
            project_id: p,
            rows: vec![main_row(p), row.clone()],
        },
        cx,
    );
    let state = fx.state.clone();

    // No remote known yet: no pull request page.
    let pr = cx.update(|cx| state.read(cx).workspace_pr_url(&row, cx));
    assert_eq!(pr, None);

    // The main workspace's overview names the default remote. The base loses its remote prefix.
    fx.deliver(
        Message::GitOverview {
            project_id: p,
            repo: String::new(),
            overview: Some(RepoOverview {
                scoped_to: String::new(),
                head: GitHead::Branch("main".into()),
                upstream: None,
                ahead: None,
                behind: None,
                operation: None,
                counts: None,
                is_bare: false,
                generation: 1,
                remotes: vec![GitRemote {
                    name: "origin".into(),
                    url: "git@github.com:acme/kubiq.git".into(),
                    is_default: true,
                }],
                submodules: Vec::new(),
            }),
        },
        cx,
    );
    let pr = cx.update(|cx| state.read(cx).workspace_pr_url(&row, cx));
    assert_eq!(
        pr.as_deref(),
        Some("https://github.com/acme/kubiq/compare/main...feat/auth?expand=1")
    );
    let main = cx.update(|cx| state.read(cx).workspace_pr_url(&main_row(p), cx));
    assert_eq!(main, None, "the main workspace has no pull request");

    // Push from the main workspace: the window shows the workspace and pushes there.
    fx.said();
    fx.act(cx, |s, _, cx| s.push_workspace(ws, cx));
    assert_eq!(fx.shown(cx), Some(ws));
    let said = fx.said();
    assert!(
        said.iter().any(|m| matches!(
            m,
            Message::WriteProjectGit { project_id, op: GitWriteOp::Push, .. } if *project_id == ws
        )),
        "the push goes to the workspace's root"
    );
}

/// A project snapshot with one linked workspace on branch `feat/x`.
fn with_feature(p: ProjectId, ws: ProjectId) -> Message {
    Message::ProjectChanged {
        project: project(
            vec![WorkspaceRecord {
                id: ws,
                name: "x".into(),
                path: "/tmp/kubiq.worktrees/x".into(),
                branch: Some("feat/x".into()),
                base: None,
                origin: WorkspaceOrigin::Adopted,
                binding: None,
                item: None,
            }],
            p,
        ),
    }
}

/// A link that names a workspace (§11) switches the window to it, by branch or by root id, and
/// then opens the file there. A link with no workspace stays in the one on screen.
#[gpui::test]
fn a_link_to_another_workspace_switches_to_it(cx: &mut TestAppContext) {
    use kubiq::state::nav::parse_link;
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(with_feature(p, ws), cx);
    fx.said();

    let link = parse_link(&format!("kubiq://{p}@feat%2Fx/files/src/a.rs"), None).expect("a link");
    fx.act(cx, |s, _, cx| s.navigate(link, cx));
    assert_eq!(fx.shown(cx), Some(ws), "the branch names the workspace");
    let read = fx.said().into_iter().any(|m| {
        matches!(m, Message::ReadProjectFile { project_id, rel_path, .. }
            if project_id == ws && rel_path == "src/a.rs")
    });
    assert!(read, "the file is read in the workspace");

    let plain = parse_link(&format!("kubiq://{p}/files/src/b.rs"), None).expect("a link");
    fx.act(cx, |s, _, cx| s.navigate(plain, cx));
    assert_eq!(
        fx.shown(cx),
        Some(ws),
        "no workspace means the one on screen"
    );

    let main = parse_link(&format!("kubiq://{p}@{p}/files/src/a.rs"), None).expect("a link");
    fx.act(cx, |s, _, cx| s.navigate(main, cx));
    assert_eq!(
        fx.shown(cx),
        Some(p),
        "the project's own id names the main workspace"
    );

    // The window's own link names the linked workspace it was copied in.
    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    let state = fx.state.clone();
    let text = cx.update(|cx| {
        let s = state.read(cx);
        let dest = kubiq::state::nav::Destination::new(
            ws,
            kubiq::state::nav::View::Ide {
                key: "src/a.rs".into(),
            },
        );
        s.link_text(&dest, cx)
    });
    assert_eq!(text, format!("kubiq://{p}@{ws}/files/src/a.rs"));
}

/// A tab keeps its workspace (§11): **Open in ⎇ …** opens the same path as a tab that reads from
/// another open workspace and wears its branch mark. **Follow** re-points it to the workspace on
/// screen.
#[gpui::test]
fn a_tab_opened_in_another_workspace_wears_its_mark_and_follows(cx: &mut TestAppContext) {
    use kubiq::app::TabWorkspaceRow;
    use kubiq::state::PanelKind;
    use kubiq::state::item::ItemKey;
    use kubiq_proto::files::FileContents;
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(with_feature(p, ws), cx);
    // Visit the workspace once, so it stays open in the background.
    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));
    fx.act(cx, |s, _, cx| s.select_file("src/a.rs".into(), cx));
    fx.said();

    let local = PanelKind::item("src/a.rs");
    let state = fx.state.clone();
    let rows = cx.update(|cx| state.read(cx).tab_workspace_rows(&local, cx));
    assert_eq!(
        rows,
        vec![
            (
                "Open in \u{2387} feat/x".to_string(),
                TabWorkspaceRow::OpenIn(ws)
            ),
            (
                "Compare with \u{2387} feat/x".to_string(),
                TabWorkspaceRow::Compare(ws)
            ),
        ]
    );
    fx.act(cx, |s, _, cx| {
        s.pick_tab_workspace_row(&local, TabWorkspaceRow::OpenIn(ws), cx)
    });
    let read = fx.said().into_iter().any(|m| {
        matches!(m, Message::ReadProjectFile { project_id, rel_path, .. }
            if project_id == ws && rel_path == "src/a.rs")
    });
    assert!(read, "the workspace's editor reads the file");
    let foreign = ItemKey::in_workspace("src/a.rs", ws);
    let foreign_kind = PanelKind::Item(foreign.clone());
    cx.update(|cx| {
        let s = state.read(cx);
        assert!(s.holds_panel(&foreign_kind));
        assert!(s.holds_panel(&local), "the shown workspace's tab stays");
        assert_eq!(s.item_branch_mark(&foreign, cx).as_deref(), Some("feat/x"));
        assert_eq!(s.item_branch_mark(&ItemKey::new("src/a.rs"), cx), None);
        assert_eq!(s.item_root(&foreign, cx), Some(ws));
    });

    fx.deliver(
        Message::ProjectFileContents {
            project_id: ws,
            rel_path: "src/a.rs".into(),
            contents: FileContents {
                bytes: b"fn feature() {}\n".to_vec(),
                len: 16,
                truncated: false,
                is_binary: false,
                version: None,
            },
        },
        cx,
    );
    cx.update(|cx| {
        assert!(
            state.read(cx).item_file(&foreign, cx).is_some(),
            "the tab has its buffer"
        );
    });

    let rows = cx.update(|cx| state.read(cx).tab_workspace_rows(&foreign_kind, cx));
    assert_eq!(
        rows,
        vec![
            ("Follow".to_string(), TabWorkspaceRow::Follow),
            (
                "Compare with \u{2387} main".to_string(),
                TabWorkspaceRow::Compare(p)
            ),
        ]
    );
    fx.act(cx, |s, _, cx| {
        s.pick_tab_workspace_row(&foreign_kind, TabWorkspaceRow::Follow, cx)
    });
    cx.update(|cx| {
        let s = state.read(cx);
        assert!(
            !s.holds_panel(&foreign_kind),
            "the tab of the other workspace goes"
        );
        assert!(
            s.holds_panel(&local),
            "the tab reads the workspace on screen"
        );
    });
}

/// A tab of another workspace (§11): its menu offers Hide, Close and Save. A save that cannot go
/// out says why. The tab survives a lens switch. Its buffer is not a tab of the other workspace,
/// so a switch there opens no tab for it. Hide keeps the buffer and Close drops it. A tab whose
/// workspace is not open says so instead of loading for ever.
#[gpui::test]
fn a_foreign_tab_hides_closes_and_survives_a_lens_switch(cx: &mut TestAppContext) {
    use kubiq::app::TabWorkspaceRow;
    use kubiq::state::item::ItemKey;
    use kubiq::state::{PanelKind, RailMode};
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(with_feature(p, ws), cx);
    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));
    fx.act(cx, |s, _, cx| s.select_file("src/a.rs".into(), cx));
    let local = PanelKind::item("src/a.rs");
    fx.act(cx, |s, _, cx| {
        s.pick_tab_workspace_row(&local, TabWorkspaceRow::OpenIn(ws), cx)
    });
    let foreign = ItemKey::in_workspace("src/a.rs", ws);
    let foreign_kind = PanelKind::Item(foreign.clone());
    let state = fx.state.clone();
    assert_eq!(
        kubiq::ui::tab_menu::rows(&foreign_kind, false, false, false),
        vec!["Hide", "Close", "Save"]
    );

    // The bytes have not arrived: the save says why.
    fx.act(cx, |s, _, cx| s.save_foreign_item(&foreign, cx));
    cx.update(|cx| {
        let toasts = &state.read(cx).workbench.toasts.queue;
        assert!(
            toasts.iter().any(|t| t.text.starts_with("Save failed")),
            "a quiet save is refused"
        );
    });

    fx.act(cx, |s, _, cx| s.set_rail_mode(RailMode::EXPLORER, cx));
    fx.act(cx, |s, _, cx| s.set_rail_mode(RailMode::IDE, cx));
    cx.update(|cx| {
        assert!(
            state.read(cx).holds_panel(&foreign_kind),
            "a lens switch keeps the tab"
        );
    });

    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    cx.update(|cx| {
        assert!(
            !state.read(cx).holds_panel(&local),
            "the buffer read for the tab is not a tab of the workspace"
        );
    });
    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));

    fx.act(cx, |s, _, cx| s.hide_foreign_item(&foreign, cx));
    cx.update(|cx| {
        let s = state.read(cx);
        assert!(!s.holds_panel(&foreign_kind));
        assert!(s.item_file(&foreign, cx).is_some(), "Hide keeps the buffer");
    });
    fx.act(cx, |s, _, cx| {
        s.pick_tab_workspace_row(&local, TabWorkspaceRow::OpenIn(ws), cx)
    });
    fx.act(cx, |s, _, cx| s.close_foreign_item(&foreign, cx));
    cx.update(|cx| {
        let s = state.read(cx);
        assert!(!s.holds_panel(&foreign_kind));
        assert!(
            s.item_file(&foreign, cx).is_none(),
            "Close drops the buffer"
        );
    });

    let gone = ItemKey::in_workspace("src/a.rs", ProjectId::generate());
    cx.update(|cx| {
        let s = state.read(cx);
        assert!(s.item_root_unavailable(&gone));
        assert!(!s.item_root_unavailable(&foreign));
        assert!(
            s.item_unavailable_text(&gone, cx)
                .starts_with("Open failed")
        );
    });

    // A file crumb of the tab reveals the path in the tab's workspace.
    fx.act(cx, |s, _, cx| {
        s.reveal_crumb(
            kubiq::state::item::CrumbTarget::File("src".into()),
            Some(ws),
            cx,
        )
    });
    assert_eq!(fx.shown(cx), Some(ws));
}

/// A link to a workspace no root answers to stays in the workspace on screen, and says so.
#[gpui::test]
fn a_link_to_an_unknown_workspace_says_so(cx: &mut TestAppContext) {
    use kubiq::state::nav::parse_link;
    let fx = Fixture::open(cx);
    let p = fx.project;
    let link = parse_link(&format!("kubiq://{p}@gone/files/src/a.rs"), None).expect("a link");
    fx.act(cx, |s, _, cx| s.navigate(link, cx));
    assert_eq!(fx.shown(cx), Some(p));
    let state = fx.state.clone();
    cx.update(|cx| {
        let toasts = &state.read(cx).workbench.toasts.queue;
        assert!(
            toasts
                .iter()
                .any(|t| t.text.starts_with("\u{2387} gone is not open")),
            "{:?}",
            toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
    });
}

/// The bytes of one file, as the host answers a read.
fn contents(project_id: ProjectId, rel_path: &str, text: &str) -> Message {
    Message::ProjectFileContents {
        project_id,
        rel_path: rel_path.into(),
        contents: kubiq_proto::files::FileContents {
            bytes: text.as_bytes().to_vec(),
            len: text.len() as u64,
            truncated: false,
            is_binary: false,
            version: None,
        },
    }
}

/// Workspaces as roots (§11): with two open workspaces the Explorer lens draws a files section
/// for each, the shown one first. Another lens, or one open workspace, changes nothing. A file of
/// another workspace's section opens a tab that keeps that workspace.
#[gpui::test]
fn the_explorer_lens_draws_a_section_per_open_workspace(cx: &mut TestAppContext) {
    use kubiq::state::PanelKind;
    use kubiq::state::RailMode;
    use kubiq::state::item::ItemKey;
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(with_feature(p, ws), cx);
    fx.act(cx, |s, _, cx| s.set_rail_mode(RailMode::EXPLORER, cx));
    let state = fx.state.clone();
    let roots = cx.update(|cx| state.read(cx).explorer_workspace_roots(cx));
    assert!(roots.is_empty(), "one open workspace draws as before");

    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    let roots = cx.update(|cx| state.read(cx).explorer_workspace_roots(cx));
    assert_eq!(roots, vec![ws, p], "the shown workspace comes first");
    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));
    let roots = cx.update(|cx| state.read(cx).explorer_workspace_roots(cx));
    assert_eq!(roots, vec![p, ws]);

    fx.act(cx, |s, _, cx| s.toggle_workspace_fold(ws, cx));
    cx.update(|cx| assert!(state.read(cx).workbench.folded_workspaces.contains(&ws)));

    fx.act(cx, |s, _, cx| s.set_rail_mode(RailMode::IDE, cx));
    let roots = cx.update(|cx| state.read(cx).explorer_workspace_roots(cx));
    assert!(roots.is_empty(), "the other lenses stay as they were");
    fx.act(cx, |s, _, cx| s.set_rail_mode(RailMode::EXPLORER, cx));

    fx.said();
    fx.act(cx, |s, _, cx| {
        s.open_in_workspace_section(ws, "src/a.rs".into(), cx)
    });
    let read = fx.said().into_iter().any(|m| {
        matches!(m, Message::ReadProjectFile { project_id, rel_path, .. }
            if project_id == ws && rel_path == "src/a.rs")
    });
    assert!(read, "the workspace's editor reads the file");
    let foreign = PanelKind::Item(ItemKey::in_workspace("src/a.rs", ws));
    cx.update(|cx| assert!(state.read(cx).holds_panel(&foreign)));

    // A folder row offers nothing, and a row the tree does not hold is not a file.
    fx.act(cx, |s, _, cx| {
        s.open_workspace_row_menu(ws, "src".into(), (0., 0.), cx)
    });
    let rows = cx.update(|cx| state.read(cx).workspace_row_menu_rows(cx));
    assert!(rows.is_empty());
    fx.act(cx, |s, _, cx| s.dismiss_workspace_row_menu(cx));
}

/// The compare facet (§11): a file tab of the shown workspace offers **Compare with ⎇ …** for
/// each other open workspace. The compare tab holds the diff of the two buffers.
#[gpui::test]
fn compare_with_another_workspace_diffs_the_two_buffers(cx: &mut TestAppContext) {
    use kubiq::app::TabWorkspaceRow;
    use kubiq::state::PanelKind;
    use kubiq::state::editor::{FileBody, Subject, tab_key};
    use kubiq::state::item::ItemKey;
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(with_feature(p, ws), cx);
    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    fx.act(cx, |s, _, cx| s.switch_workspace(p, cx));
    fx.act(cx, |s, _, cx| s.select_file("src/a.rs".into(), cx));
    fx.deliver(contents(p, "src/a.rs", "one\ntwo\n"), cx);
    fx.said();

    let local = PanelKind::item("src/a.rs");
    let state = fx.state.clone();
    let rows = cx.update(|cx| state.read(cx).tab_workspace_rows(&local, cx));
    assert!(rows.contains(&(
        "Compare with \u{2387} feat/x".to_string(),
        TabWorkspaceRow::Compare(ws)
    )));
    fx.act(cx, |s, _, cx| {
        s.pick_tab_workspace_row(&local, TabWorkspaceRow::Compare(ws), cx)
    });
    let read = fx.said().into_iter().any(|m| {
        matches!(m, Message::ReadProjectFile { project_id, rel_path, .. }
            if project_id == ws && rel_path == "src/a.rs")
    });
    assert!(read, "the other workspace's file is read");
    let key = tab_key("src/a.rs", Subject::Compare(ws));
    cx.update(|cx| {
        let s = state.read(cx);
        assert!(s.holds_panel(&PanelKind::item(key.clone())));
        assert!(s.file(&key, cx).is_some_and(|file| file.is_loading()));
    });

    fx.deliver(contents(ws, "src/a.rs", "one\nthree\n"), cx);
    // The settle runs on the next frame.
    fx.act(cx, |_, window, _| window.refresh());
    cx.update(|cx| {
        let s = state.read(cx);
        let file = s.file(&key, cx).expect("the compare tab");
        let FileBody::Diff(diff) = &file.body else {
            panic!("the compare tab holds a diff");
        };
        assert_eq!(diff.hunks.len(), 1);
    });

    // A tab of the other workspace compares with the workspace on screen only.
    let foreign = ItemKey::in_workspace("src/a.rs", ws);
    let rows = cx.update(|cx| state.read(cx).item_compare_targets(&foreign, cx));
    assert_eq!(rows, vec![(p, "main".to_string())]);
}

/// The explorer's refresh button: one click asks again for the workspaces and for the git state of
/// the root on screen. Local reads only, so no fetch or other write goes out.
#[gpui::test]
fn the_refresh_button_asks_for_workspaces_and_git_and_nothing_remote(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let p = fx.project;
    let ws = ProjectId::generate();
    fx.deliver(
        Message::ProjectChanged {
            project: project(
                vec![WorkspaceRecord {
                    id: ws,
                    name: "b".into(),
                    path: "/tmp/kubiq.worktrees/b".into(),
                    branch: Some("b".into()),
                    base: None,
                    origin: WorkspaceOrigin::Adopted,
                    binding: None,
                    item: None,
                }],
                p,
            ),
        },
        cx,
    );

    let check = |said: &[Message], shown: ProjectId| {
        assert!(
            said.iter()
                .any(|m| matches!(m, Message::ListWorkspaces { project_id } if *project_id == p)),
            "the workspaces are asked for the owner"
        );
        assert!(
            said.iter().any(
                |m| matches!(m, Message::RefreshProjectGit { project_id, .. } if *project_id == shown)
            ),
            "the working tree of the root on screen"
        );
        assert!(
            said.iter()
                .any(|m| matches!(m, Message::ProjectGit { project_id, .. } if *project_id == shown)),
            "the overview that carries the branch"
        );
        assert!(
            said.iter().all(|m| !matches!(m, Message::WriteProjectGit { .. })),
            "no fetch and no other write"
        );
    };

    fx.said();
    fx.act(cx, |s, _, cx| s.refresh_workspaces(cx));
    check(&fx.said(), p);

    // On a linked workspace the workspaces are still the owner's, the git state is the root's,
    // and main, open in the background, is asked again as well.
    fx.act(cx, |s, _, cx| s.switch_workspace(ws, cx));
    fx.said();
    fx.act(cx, |s, _, cx| s.refresh_workspaces(cx));
    let said = fx.said();
    check(&said, ws);
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::ProjectGit { project_id, .. } if *project_id == p)),
        "main's overview, which carries its head label"
    );
    assert!(
        said.iter().any(
            |m| matches!(m, Message::RefreshProjectGit { project_id, .. } if *project_id == p)
        ),
        "main's working tree"
    );
}
