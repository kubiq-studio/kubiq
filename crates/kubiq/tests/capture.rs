//! Headless screenshots of the real window, for a machine with no display.
//!
//! The window is the app's own `Root` over an `AppState`, fed through a fake host bus (`seed`), and
//! drawn by GPUI's `HeadlessAppContext` through wgpu. On Linux with no GPU, wgpu uses Mesa's
//! software Vulkan driver (lavapipe). Text is shaped by cosmic-text with the system's Inter.
//!
//! Run it with `just shots`, which prepares the machine first (`_tools/headless-shots.sh`). PNGs go
//! to `$KUBIQ_SHOTS`, default `target/shots/`, at scale 2. The test is `#[ignore]`: `just test`
//! never runs it, because it needs a Vulkan driver.
//!
//! On macOS, run the app instead: see `_docs/tech/operations.md`, "Screenshots on macOS".
//!
//! To photograph another state: send the host messages that build it in `seed`, switch with
//! `Fx::mode`, and call `Fx::shot` and `crop` (crop rectangles are in logical pixels).

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;
#[cfg(feature = "gpui-fast")]
extern crate gpui_fast_wgpu as gpui_wgpu;

use std::sync::Arc;

use chrono::Utc;
use gpui::{AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, px, size};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::dock::Region;
use kubiq::state::new_agent::{NewAgentTab, OpenList, Target, WorkspacePick};
use kubiq::state::{RailMode, WindowRegistry};
use kubiq::theme::ThemeId;
use kubiq_proto::bus::{self, To};
use kubiq_proto::conversation::{
    ConvUpdate, StopReason, Subagent, TokenSpend, ToolCallPatch, ToolCallRecord, ToolKind,
    ToolStatus, UsageRecord,
};
use kubiq_proto::files::{DirEntry, DirListing, EntryKind};
use kubiq_proto::git::{
    GitCommit, GitCounts, GitDecoration, GitDecorationKind, GitEntry, GitHead, GitNested,
    GitPathChange, GitRef, GitRefKind, GitWho, RepoOverview,
};
use kubiq_proto::ids::TaskId;
use kubiq_proto::ids::{ProjectId, SessionId};
use kubiq_proto::messages::AgentTypeInfo;
use kubiq_proto::messages::Message;
use kubiq_proto::nav::{NavHit, NavRole, NavTarget, SymbolKind};
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};
use kubiq_proto::work::{Priority, Status, TaskRecord};
use kubiq_proto::workspace::{
    WorkspaceBinding, WorkspaceOrigin, WorkspaceRecord, WorkspaceRefusal, WorkspaceRow,
};

/// The connectors and the project providers. In a file of its own: `tests/providers.rs` is another
/// test.
#[path = "capture/providers.rs"]
mod provider_shots;

/// The Tasks mode over the project providers. `tests/work_items.rs` starts from the same project.
#[path = "work_demo/mod.rs"]
mod work_demo;
#[path = "capture/work.rs"]
mod work_shots;

/// The A2UI surfaces, in a view of their own that is not the workbench.
#[path = "capture/a2ui.rs"]
mod a2ui_shots;

/// The list of spaces, and a space in the docks.
#[path = "capture/spaces.rs"]
mod spaces_shots;

/// The scrollbars of the long views.
#[path = "capture/scrollbars.rs"]
mod scrollbar_shots;

// The notebook viewer beside a small runbook.
#[path = "capture/notebook.rs"]
mod notebook_shots;

/// The tables, the charts and the controls of a notebook.
#[path = "capture/notebook_outputs.rs"]
mod notebook_output_shots;

/// The Outline panel, and the link under a held `secondary`.
#[path = "capture/outline.rs"]
mod outline_shots;

/// The Teams graph over several projects, as agents and subagents start.
#[path = "capture/teams.rs"]
mod teams_shots;

/// The two looks of an NSH view.
#[cfg(feature = "nsh-test")]
#[path = "capture/nsh.rs"]
mod nsh_shots;

const W: f32 = 1440.;
const H: f32 = 900.;

struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = kubiq::ui::kit::icons::bytes(path) {
            return Ok(Some(std::borrow::Cow::Borrowed(bytes)));
        }
        gpui::AssetSource::load(&gpui_kit_assets::Assets, path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        gpui::AssetSource::list(&gpui_kit_assets::Assets, path)
    }
}

fn out_dir() -> std::path::PathBuf {
    let dir = std::env::var("KUBIQ_SHOTS")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/shots").to_string());
    std::fs::create_dir_all(&dir).unwrap();
    dir.into()
}

fn snapshot() -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id: ProjectId::generate(),
            name: "kubiq".to_string(),
            path: "/tmp/kubiq".to_string(),
            colour: 2,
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
            managed_repos: vec!["vendor/gpui-terminal".to_string()],
            lanes: Vec::new(),
            runs_on: None,
            initials: String::new(),
            definitions_use_global: true,
            tools_terminal_env: true,
            tools_shell: None,
            definitions_allowed: Vec::new(),
            harness_agents: Default::default(),
            workspaces: Vec::new(),
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}

fn entry(parent: &str, name: &str, kind: EntryKind) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        rel_path: if parent.is_empty() {
            name.to_string()
        } else {
            format!("{parent}/{name}")
        },
        size: matches!(kind, EntryKind::File).then_some(1024),
        kind,
        symlink: false,
    }
}

fn listing(rel_path: &str, entries: Vec<DirEntry>) -> DirListing {
    DirListing {
        rel_path: rel_path.to_string(),
        entries,
        truncated: false,
        unwatched: Vec::new(),
    }
}

fn overview(head: &str) -> RepoOverview {
    RepoOverview {
        scoped_to: String::new(),
        head: GitHead::Branch(head.to_string()),
        upstream: Some("origin/main".to_string()),
        ahead: Some(2),
        behind: None,
        operation: None,
        counts: Some(GitCounts {
            staged: 1,
            modified: 2,
            untracked: 1,
            conflicted: 0,
        }),
        is_bare: false,
        generation: 1,
        remotes: Vec::new(),
        submodules: Vec::new(),
    }
}

fn gref(name: &str, kind: GitRefKind, current: bool) -> GitRef {
    GitRef {
        name: name.to_string(),
        kind,
        target: "abc123d".to_string(),
        current,
        ahead: current.then_some(2),
        behind: None,
    }
}

fn who(time: i64) -> GitWho {
    GitWho {
        name: "Marco De Nittis".to_string(),
        email: "marco@example.test".to_string(),
        time,
        offset: 0,
    }
}

fn dec(name: &str, kind: GitDecorationKind) -> GitDecoration {
    GitDecoration {
        name: name.to_string(),
        kind,
    }
}

fn commit(short: &str, summary: &str, parent: Option<&str>, refs: Vec<GitDecoration>) -> GitCommit {
    GitCommit {
        id: format!("{short}000000000"),
        short_id: short.to_string(),
        summary: summary.to_string(),
        author: who(1_765_000_000),
        committer: who(1_765_000_000),
        parents: parent
            .map(|p| vec![format!("{p}000000000")])
            .unwrap_or_default(),
        lane: 0,
        merges: Vec::new(),
        refs,
        mine: true,
    }
}

fn gentry(path: &str, index: Option<GitPathChange>, wt: Option<GitPathChange>) -> GitEntry {
    GitEntry {
        rel_path: path.to_string(),
        index,
        worktree: wt,
        conflicted: false,
        ignored: false,
    }
}

fn agent(
    name: &str,
    session: SessionId,
    branch: &str,
    activity: Activity,
    harness: &str,
) -> WorkAgent {
    WorkAgent {
        id: AgentId::generate(),
        session,
        task: None,
        parent: None,
        name: name.to_string(),
        summary: Some(format!("{name} working")),
        title: Some(format!("{name}: refactor the store")),
        definition: None,
        activity,
        branch: branch.to_string(),
        tokens: 12_400.0,
        harness: harness.to_string(),
        account: "work".to_string(),
        model: "claude-opus".to_string(),
        context_pct: 37,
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

struct Fx {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    state: Entity<AppState>,
    host: bus::HostEnd,
    project: ProjectId,
}

impl Fx {
    fn send(&mut self, message: Message) {
        self.host.send(To::Everyone, message);
        self.cx.run_until_parked();
    }

    fn mode(&mut self, mode: RailMode) {
        let state = self.state.clone();
        state.update(&mut self.cx, |state, cx| state.set_rail_mode(mode, cx));
        self.cx.run_until_parked();
    }

    fn theme(&mut self, id: ThemeId) {
        self.cx.update(|cx| {
            kubiq::theme::set_mode(id, cx);
            cx.refresh_windows();
        });
        self.cx.run_until_parked();
    }

    fn shot(&mut self, name: &str) -> image::RgbaImage {
        // Two frames: layout-dependent measurements settle on the second.
        for _ in 0..2 {
            self.cx
                .update_window(self.window, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            self.cx.run_until_parked();
        }
        let img = self.cx.capture_screenshot(self.window).expect("capture");
        let path = out_dir().join(format!("{name}.png"));
        img.save(&path).unwrap();
        println!(
            "wrote {} ({}x{})",
            path.display(),
            img.width(),
            img.height()
        );
        img
    }
}

/// Crop in logical pixels (the test window is scale 2).
fn crop(img: &image::RgbaImage, name: &str, x: u32, y: u32, w: u32, h: u32) {
    let s = img.width() / W as u32;
    let (x, y) = (x * s, y * s);
    let w = (w * s).min(img.width() - x);
    let h = (h * s).min(img.height() - y);
    let sub = image::imageops::crop_imm(img, x, y, w, h).to_image();
    let path = out_dir().join(format!("{name}.png"));
    sub.save(&path).unwrap();
    println!("wrote {}", path.display());
}

fn open() -> Fx {
    open_sized(W, H)
}

fn open_sized(w: f32, h: f32) -> Fx {
    let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
    let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Assets), || {
        gpui_wgpu::WgpuHeadlessRenderer::new()
            .map(|r| Some(Box::new(r) as Box<dyn gpui::PlatformHeadlessRenderer>))
    });
    let snap = snapshot();
    let project = snap.record.id;
    let (hub, host) = bus::hub();
    cx.update(|cx| {
        gpui_component::init(cx);
        kubiq::theme::set_mode(ThemeId::DARK, cx);
        BusHub::install(hub, cx);
        WindowRegistry::install(cx);
        cx.global_mut::<WindowRegistry>().apply(snap);
    });
    let held: std::rc::Rc<std::cell::RefCell<Option<Entity<AppState>>>> = Default::default();
    let taken = held.clone();
    let window = cx
        .open_window(size(px(w), px(h)), move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            cx.new(|cx| Root::new(state, window, cx))
        })
        .expect("window");
    cx.run_until_parked();
    let state = held.borrow_mut().take().unwrap();
    Fx {
        cx,
        window: window.into(),
        state,
        host,
        project,
    }
}

fn seed(fx: &mut Fx) {
    let p = fx.project;
    use EntryKind::{Dir, File};
    fx.send(Message::ProjectTreeListing {
        project_id: p,
        rel_path: String::new(),
        listings: vec![listing(
            "",
            vec![
                entry("", ".github", Dir),
                entry("", "crates", Dir),
                entry("", "docs", Dir),
                entry("", "vendor", Dir),
                entry("", "Cargo.toml", File),
                entry("", "Justfile", File),
                entry("", "README.md", File),
            ],
        )],
    });
    fx.send(Message::ProjectTreeListing {
        project_id: p,
        rel_path: "vendor".to_string(),
        listings: vec![listing(
            "vendor",
            vec![
                entry("vendor", "gpui-terminal", Dir),
                entry("vendor", "zed-docs", Dir),
            ],
        )],
    });
    fx.send(Message::ProjectTreeListing {
        project_id: p,
        rel_path: "crates".to_string(),
        listings: vec![listing(
            "crates",
            vec![
                entry("crates", "kubiq", Dir),
                entry("crates", "kubiq-host", Dir),
                entry("crates", "kubiq-proto", Dir),
            ],
        )],
    });
    fx.send(Message::GitOverview {
        project_id: p,
        repo: String::new(),
        overview: Some(overview("main")),
    });
    fx.send(Message::GitRefs {
        project_id: p,
        repo: String::new(),
        refs: vec![
            gref("main", GitRefKind::Local, true),
            gref("feat/auth", GitRefKind::Local, false),
            gref("fix/terminal-refit", GitRefKind::Local, false),
            gref("origin/main", GitRefKind::Remote, false),
            gref("origin/feat/auth", GitRefKind::Remote, false),
            gref("v0.3.0", GitRefKind::Tag, false),
        ],
    });
    fx.send(Message::GitLogPage {
        project_id: p,
        repo: String::new(),
        cursor: None,
        commits: vec![
            commit(
                "9f3a10c",
                "Refit the terminal on resize",
                Some("4c8b221"),
                vec![
                    dec("HEAD", GitDecorationKind::Head),
                    dec("main", GitDecorationKind::Current),
                    dec("origin/HEAD", GitDecorationKind::RemoteHead),
                    dec("origin/main", GitDecorationKind::Remote),
                ],
            ),
            commit(
                "4c8b221",
                "Add the session store",
                Some("1aa5c62"),
                Vec::new(),
            ),
            commit(
                "1aa5c62",
                "Cut 0.3.0",
                None,
                vec![dec("v0.3.0", GitDecorationKind::Tag)],
            ),
        ],
        next_cursor: None,
    });
    fx.send(Message::GitWorkingTree {
        project_id: p,
        generation: 1,
        entries: vec![
            gentry(
                "crates/kubiq/src/app.rs",
                Some(GitPathChange::Modified),
                None,
            ),
            gentry("Cargo.toml", None, Some(GitPathChange::Modified)),
            gentry("README.md", None, Some(GitPathChange::Modified)),
            gentry("docs/notes.md", None, Some(GitPathChange::Untracked)),
        ],
        rollups: Vec::new(),
        repos: vec![
            GitNested {
                rel_path: "vendor/gpui-terminal".to_string(),
                head: GitHead::Branch("main".to_string()),
                submodule: false,
                counts: Some(GitCounts {
                    staged: 0,
                    modified: 1,
                    untracked: 0,
                    conflicted: 0,
                }),
                ahead: None,
                behind: Some(3),
                managed: true,
            },
            GitNested {
                rel_path: "vendor/zed-docs".to_string(),
                head: GitHead::Branch("feat/auth".to_string()),
                submodule: false,
                counts: None,
                ahead: Some(1),
                behind: None,
                managed: true,
            },
        ],
        truncated: false,
    });
    let main = WorkSession {
        id: SessionId::generate(),
        name: "kubiq".to_string(),
        branch: "main".to_string(),
        worktree: false,
    };
    let auth = WorkSession {
        id: SessionId::generate(),
        name: "auth rework".to_string(),
        branch: "feat/auth".to_string(),
        worktree: true,
    };
    let agents = vec![
        agent(
            "planner",
            main.id,
            "main",
            Activity::Thinking,
            "Claude Code",
        ),
        agent("reviewer", main.id, "main", Activity::NeedsYou, "Codex"),
        agent(
            "auth-impl",
            auth.id,
            "feat/auth",
            Activity::Writing,
            "Claude Code",
        ),
        agent(
            "auth-tests",
            auth.id,
            "feat/auth",
            Activity::Tools,
            "Gemini CLI",
        ),
    ];
    // An agent is drawn only once this window holds a live conversation for it.
    for a in &agents {
        let session = if a.session == main.id {
            main.clone()
        } else {
            auth.clone()
        };
        fx.send(Message::ConversationStarted {
            project_id: p,
            agent: Box::new(a.clone()),
            session,
            accepts_input: true,
        });
    }
    fx.send(Message::WorkList {
        project_id: p,
        sessions: vec![main, auth],
        agents,
        tasks: Vec::new(),
    });
}

#[test]
#[ignore]
fn capture() {
    let mut fx = open();
    seed(&mut fx);

    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);

        fx.mode(RailMode::IDE);
        let img = fx.shot(&format!("{tag}-ide"));
        crop(&img, &format!("{tag}-ide-explorer-header"), 0, 0, 420, 140);
        crop(&img, &format!("{tag}-ide-explorer"), 0, 0, 420, 520);
        crop(&img, &format!("{tag}-titlebar"), 0, 0, W as u32, 48);

        fx.mode(RailMode::GIT);
        let img = fx.shot(&format!("{tag}-git"));
        crop(&img, &format!("{tag}-git-refs"), 0, 0, 420, 700);
        // The columns of the history after a drag: a narrow author, a wide id.
        let state = fx.state.clone();
        state.update(&mut fx.cx, |s, _| {
            s.workbench.git_columns.author = 60.;
            s.workbench.git_columns.sha = 140.;
        });
        fx.shot(&format!("{tag}-git-columns"));
        state.update(&mut fx.cx, |s, _| {
            s.workbench.git_columns = Default::default()
        });

        // The Explorer lens with the KB mode off and its section on.
        fx.mode(RailMode::EXPLORER);
        state.update(&mut fx.cx, |s, cx| {
            s.toggle_mode(RailMode::KB, cx);
            if tag == "dark" {
                s.toggle_folder("vendor".to_string(), cx);
            }
            s.open_edit_project(cx);
        });
        fx.shot(&format!("{tag}-project-general"));
        scroll(&mut fx, -2000.);
        fx.shot(&format!("{tag}-project-general-modes"));
        state.update(&mut fx.cx, |s, cx| {
            s.close_project_settings(cx);
            s.toggle_mode(RailMode::KB, cx);
        });

        fx.mode(RailMode::AGENTS);
        let img = fx.shot(&format!("{tag}-agents"));
        crop(&img, &format!("{tag}-agents-sidebar"), 0, 0, 420, 700);
    }

    // The Dashboard: context rings, and an agent that waits for the subagents it spawned.
    let delegating = seed_dashboard(&mut fx);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        fx.mode(RailMode::CONTROL);
        fx.shot(&format!("{tag}-dashboard"));
        let state = fx.state.clone();
        state.update(&mut fx.cx, |s, cx| {
            s.toggle_control_subagents(delegating, cx)
        });
        fx.shot(&format!("{tag}-dashboard-subagents"));
        state.update(&mut fx.cx, |s, cx| {
            s.toggle_control_subagents(delegating, cx)
        });
    }

    // Workspaces (D254): one linked workspace and one unadopted worktree.
    let ws = seed_workspaces(&mut fx);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        workspace_scenes(&mut fx, ws, tag);
    }

    // Agents and workspaces (D252, §6 Agents): the sidebar's workspace headings, and the New agent
    // form's Workspace row.
    seed_agent_workspaces(&mut fx, ws);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        agent_workspace_scenes(&mut fx, ws, tag);
    }

    // Tasks, missions and Teams with workspaces (D252, §3, §6): the board's Create and Open, the
    // task detail's hand-off, the mission dialog's Workspace row, the mission panel's chip and
    // Review hand-off, and a Teams card's branch chip.
    let tasks = seed_task_workspaces(&mut fx, ws);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        task_workspace_scenes(&mut fx, &tasks, tag);
    }

    // The Outline panel and the code-navigation popovers.
    seed_code_nav(&mut fx);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        code_nav_scenes(&mut fx, tag);
    }
}

/// Bring the seeded agents to life: one in a turn, one that asks permission, one idle, and one
/// whose turn ended while two of its three subagents still run. Answers that last one.
fn seed_dashboard(fx: &mut Fx) -> AgentId {
    let state = fx.state.clone();
    let mut ids: Vec<(String, AgentId)> = state.read_with(&fx.cx, |s, cx| {
        s.work(cx)
            .map(|work| work.agents.iter().map(|a| (a.name.clone(), a.id)).collect())
            .unwrap_or_default()
    });
    ids.sort();
    let id = |name: &str| ids.iter().find(|(n, _)| n == name).expect("seeded").1;
    let (planner, reviewer) = (id("planner"), id("reviewer"));
    let (auth, tests) = (id("auth-impl"), id("auth-tests"));

    let started = || ConvUpdate::Started {
        session_id: None,
        model: Some("claude-opus".to_string()),
        mode: None,
        tools: Vec::new(),
        agents: Vec::new(),
        steers: false,
    };
    let usage = |used: u64, subagent_id: Option<&str>| {
        ConvUpdate::Usage(UsageRecord {
            used,
            size: 200_000,
            cost_usd: None,
            model: None,
            spend: Some(TokenSpend {
                input: used,
                ..Default::default()
            }),
            subagent: subagent_id.map(|_| "general-purpose".to_string()),
            subagent_id: subagent_id.map(str::to_string),
        })
    };
    let call = |id: &str, title: &str, kind: ToolKind, status: ToolStatus, by: Option<&str>| {
        ConvUpdate::ToolCall(ToolCallRecord {
            id: id.to_string(),
            title: title.to_string(),
            kind,
            status,
            content: Vec::new(),
            locations: Vec::new(),
            subagent: by.map(|by| Subagent {
                id: by.to_string(),
                kind: Some("general-purpose".to_string()),
                model: Some("claude-haiku".to_string()),
                ..Default::default()
            }),
        })
    };
    use ToolStatus::{Completed, InProgress};
    let spawn = |id: &str, title: &str, status| call(id, title, ToolKind::Delegate, status, None);
    let ended = || ConvUpdate::TurnEnded {
        stop_reason: StopReason::EndTurn,
        error: None,
    };
    let scripts = [
        (
            planner,
            vec![
                started(),
                usage(62_000, None),
                spawn("t1", "Map the session store", InProgress),
                spawn("t2", "Audit the token refresh path", InProgress),
                spawn("t3", "List the callers of login()", Completed),
                call(
                    "t1a",
                    "rg -n SessionStore crates",
                    ToolKind::Other,
                    InProgress,
                    Some("t1"),
                ),
                usage(18_400, Some("t1")),
                ended(),
            ],
        ),
        (
            auth,
            vec![
                started(),
                usage(158_000, None),
                call(
                    "b1",
                    "cargo check -p auth",
                    ToolKind::Other,
                    InProgress,
                    None,
                ),
            ],
        ),
        (
            reviewer,
            vec![
                started(),
                usage(186_000, None),
                ConvUpdate::PermissionRequest {
                    request_id: "r1".to_string(),
                    tool_call: ToolCallPatch {
                        id: "p1".to_string(),
                        title: Some("git push".to_string()),
                        ..Default::default()
                    },
                    options: Vec::new(),
                },
            ],
        ),
        (tests, vec![started(), ended()]),
    ];
    for (agent_id, updates) in scripts {
        for (seq, update) in updates.into_iter().enumerate() {
            fx.send(Message::ConversationUpdate {
                agent_id,
                seq: seq as u64 + 1,
                update: Box::new(update),
                raw: None,
            });
        }
    }
    planner
}

const NAV_PATH: &str = "src/geom.rs";
const NAV_SRC: &str = "mod outer {
    pub struct Point {
        pub x: f64,
        pub y: f64,
    }

    impl Point {
        pub fn new(x: f64, y: f64) -> Point {
            Point { x, y }
        }

        pub fn dist(&self, other: &Point) -> f64 {
            let dx = self.x - other.x;
            let dy = self.y - other.y;
            (dx * dx + dy * dy).sqrt() + dx.abs() * 0.0
        }
    }
}

fn main() {
    let p = outer::Point::new(1.0, 2.0);
    println!(\"{}\", p.dist(&p));
}
";

/// Open [`NAV_PATH`] in the editor, answered the way the host answers a read.
fn seed_code_nav(fx: &mut Fx) {
    fx.mode(RailMode::IDE);
    let state = fx.state.clone();
    state.update(&mut fx.cx, |s, cx| s.select_file(NAV_PATH.to_string(), cx));
    fx.cx.run_until_parked();
    let len = NAV_SRC.len() as u64;
    fx.send(Message::ProjectFileContents {
        project_id: fx.project,
        rel_path: NAV_PATH.to_string(),
        contents: kubiq_proto::files::FileContents {
            bytes: NAV_SRC.as_bytes().to_vec(),
            len,
            truncated: false,
            is_binary: false,
            version: Some(kubiq_proto::files::FileVersion {
                len,
                modified: None,
            }),
        },
    });
    // The arrival is applied on a draw.
    fx.shot("code-nav-warmup");
}

fn code_nav_scenes(fx: &mut Fx, tag: &str) {
    let state = fx.state.clone();
    let window = fx.window;
    fx.mode(RailMode::IDE);
    // The caret on the first `dx` use inside `dist`.
    let dx_decl = NAV_SRC.find("let dx").unwrap() + 4;
    let key = state.read_with(&fx.cx, |s, cx| {
        s.editor(cx)
            .and_then(|e| e.active_file())
            .map(|f| f.key())
            .expect("the file is open")
    });
    state.update(&mut fx.cx, |s, cx| {
        let buffer = s.file(&key, cx).and_then(|f| f.buffer()).cloned().unwrap();
        buffer.update(cx, |b, cx| b.set_selected_range(dx_decl..dx_decl, cx));
    });
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| s.reveal_outline(w, cx))
        })
        .unwrap();
    fx.cx.run_until_parked();
    let img = fx.shot(&format!("{tag}-outline"));
    crop(&img, &format!("{tag}-outline-crop"), 0, 40, 420, 520);

    let filter = state.read_with(&fx.cx, |s, _| s.outline_filter.clone());
    fx.cx
        .update_window(window, |_, w, cx| {
            filter.update(cx, |f, cx| f.set_value("di", w, cx))
        })
        .unwrap();
    fx.cx.run_until_parked();
    let img = fx.shot(&format!("{tag}-outline-filter"));
    crop(&img, &format!("{tag}-outline-filter-crop"), 0, 40, 420, 520);
    fx.cx
        .update_window(window, |_, w, cx| {
            filter.update(cx, |f, cx| f.set_value("", w, cx))
        })
        .unwrap();
    fx.cx.run_until_parked();

    // `secondary`+`shift`+click on a word far below the first line finds that word: the pointer is
    // mapped through the lines as painted, scroll and gutter included.
    let at = NAV_SRC.find("dx * dx").unwrap();
    let point = state
        .read_with(&fx.cx, |s, cx| {
            let buffer = s.file(&key, cx).and_then(|f| f.buffer())?.read(cx);
            buffer.range_to_bounds(&(at..at + 2)).map(|b| b.center())
        })
        .expect("the word is on screen");
    let opened = fx
        .cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| s.code_nav_click(&key, point, w, cx))
        })
        .unwrap();
    assert!(opened, "the click opens the occurrences of `dx`");
    let word = state.read_with(&fx.cx, |s, _| s.code_nav.as_ref().map(|n| n.word.clone()));
    assert_eq!(word, Some(at..at + 2));
    fx.cx.run_until_parked();
    let img = fx.shot(&format!("{tag}-nav-click"));
    crop(&img, &format!("{tag}-nav-click-crop"), 300, 200, 1000, 560);
    state.update(&mut fx.cx, |s, cx| s.close_code_nav(cx));

    // Occurrences of `dx`, as shift-F12 opens them.
    let nav = |fx: &mut Fx, occurrences: bool| {
        state.update(&mut fx.cx, |s, cx| {
            let off = NAV_SRC.find("dx * dx").unwrap();
            s.open_code_nav(&key, off, occurrences, cx);
            cx.notify();
        });
        fx.cx.run_until_parked();
    };
    nav(fx, true);
    let img = fx.shot(&format!("{tag}-nav-occurrences"));
    crop(
        &img,
        &format!("{tag}-nav-occurrences-crop"),
        300,
        200,
        1000,
        560,
    );
    state.update(&mut fx.cx, |s, cx| s.close_code_nav(cx));

    nav(fx, false);
    let img = fx.shot(&format!("{tag}-nav-definitions"));
    crop(
        &img,
        &format!("{tag}-nav-definitions-crop"),
        300,
        200,
        1000,
        560,
    );
    state.update(&mut fx.cx, |s, cx| s.close_code_nav(cx));
    fx.cx.run_until_parked();

    // The caret on a use of `dx`: every occurrence is marked, the definition a step stronger.
    let caret = |fx: &mut Fx, at: usize| {
        state.update(&mut fx.cx, |s, cx| {
            let buffer = s.file(&key, cx).and_then(|f| f.buffer()).cloned().unwrap();
            buffer.update(cx, |b, cx| b.set_selected_range(at..at, cx));
        });
        fx.cx.run_until_parked();
        fx.cx.advance_clock(std::time::Duration::from_millis(200));
        fx.cx.run_until_parked();
    };
    caret(fx, NAV_SRC.find("dx * dx").unwrap() + 1);
    let img = fx.shot(&format!("{tag}-nav-highlight"));
    crop(
        &img,
        &format!("{tag}-nav-highlight-crop"),
        300,
        200,
        1000,
        560,
    );

    // The pointer resting on `other`, with the caret on no name: that word only is marked.
    caret(fx, 0);
    let at = NAV_SRC.find("other.x").unwrap();
    let point = state
        .read_with(&fx.cx, |s, cx| {
            let buffer = s.file(&key, cx).and_then(|f| f.buffer())?.read(cx);
            buffer.range_to_bounds(&(at..at + 5)).map(|b| b.center())
        })
        .expect("the word is on screen");
    fx.cx
        .update_window(window, |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: point,
                    pressed_button: None,
                    modifiers: gpui::Modifiers::default(),
                }),
                cx,
            )
        })
        .unwrap();
    fx.cx.run_until_parked();
    fx.cx.advance_clock(std::time::Duration::from_millis(300));
    fx.cx.run_until_parked();
    let img = fx.shot(&format!("{tag}-nav-pointer"));
    crop(
        &img,
        &format!("{tag}-nav-pointer-crop"),
        300,
        200,
        1000,
        560,
    );

    project_nav_scenes(fx, &key, tag);
}

/// A definition somewhere in the project, as the host names one.
fn target(
    path: &str,
    line: u32,
    name: &str,
    kind: SymbolKind,
    container: Option<&str>,
) -> NavTarget {
    NavTarget {
        path: path.to_string(),
        line,
        col: 4,
        name: name.to_string(),
        kind,
        container: container.map(str::to_string),
    }
}

/// An occurrence of `name` on `line_text`, as the host sends one.
fn hit(path: &str, line: u32, line_text: &str, name: &str, role: NavRole) -> NavHit {
    let col = line_text.find(name).unwrap() as u32;
    let len = name.len() as u32;
    NavHit {
        path: path.to_string(),
        line,
        col,
        range: (col, col + len),
        line_text: line_text.to_string(),
        mark: (col, col + len),
        role,
    }
}

/// Navigation across the project (`D258`): the candidates popover, the occurrences popover, the
/// References panel and the symbol picker, each fed the host's answer by hand.
fn project_nav_scenes(fx: &mut Fx, key: &str, tag: &str) {
    let state = fx.state.clone();
    let window = fx.window;
    let project = fx.project;
    let pane = state.read_with(&fx.cx, |s, _| s.nav_pane);
    let bottom_open = state.read_with(&fx.cx, |s, cx| s.regions_open(cx).1);

    // Go to definition of `sqrt`, which the file does not define: two candidates.
    let at = NAV_SRC.find("sqrt").unwrap();
    let asked = state.update(&mut fx.cx, |s, cx| {
        s.find_definition_in_project(key, at, cx)
    });
    assert!(asked, "`sqrt` is asked of the project");
    let nav_id = state
        .read_with(&fx.cx, |s, _| s.nav_pending.as_ref().map(|p| p.nav_id))
        .expect("a pending definition");
    fx.send(Message::DefinitionsFound {
        pane_id: pane,
        nav_id,
        candidates: vec![
            target("src/math.rs", 12, "sqrt", SymbolKind::Function, None),
            target(
                "src/fixed.rs",
                40,
                "sqrt",
                SymbolKind::Method,
                Some("Fixed"),
            ),
        ],
        partial: false,
    });
    let img = fx.shot(&format!("{tag}-nav-xfile-candidates"));
    crop(
        &img,
        &format!("{tag}-nav-xfile-candidates-crop"),
        300,
        200,
        1000,
        560,
    );
    state.update(&mut fx.cx, |s, cx| s.close_code_nav(cx));

    // Find occurrences of `sqrt`: the popover streams, grouped by file.
    let opened = state.update(&mut fx.cx, |s, cx| {
        s.find_occurrences_in_project(key, at, false, cx)
    });
    assert!(opened, "the occurrences popover opens at once");
    let nav_id = state
        .read_with(&fx.cx, |s, _| {
            s.code_nav
                .as_ref()
                .and_then(|n| n.list.running().map(|h| h.nav_id))
        })
        .expect("a running occurrences search");
    let math = "pub fn sqrt(x: f64) -> f64 {";
    fx.send(Message::ReferencesBatch {
        pane_id: pane,
        nav_id,
        hits: vec![
            hit("src/math.rs", 12, math, "sqrt", NavRole::Definition),
            hit(
                "src/math.rs",
                30,
                "    let r = sqrt(a * a + b * b);",
                "sqrt",
                NavRole::Reference,
            ),
        ],
    });
    fx.send(Message::ReferencesBatch {
        pane_id: pane,
        nav_id,
        hits: vec![hit(
            NAV_PATH,
            16,
            "(dx * dx + dy * dy).sqrt() + dx.abs() * 0.0",
            "sqrt",
            NavRole::Reference,
        )],
    });
    let img = fx.shot(&format!("{tag}-nav-xfile-occurrences"));
    crop(
        &img,
        &format!("{tag}-nav-xfile-occurrences-crop"),
        300,
        200,
        1000,
        560,
    );
    state.update(&mut fx.cx, |s, cx| s.close_code_nav(cx));

    // The References panel for `dist`, two files, every role.
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| {
                s.find_references(project, "dist".to_string(), cx);
                s.reveal_references(w, cx);
            })
        })
        .unwrap();
    fx.cx.run_until_parked();
    let nav_id = state
        .read_with(&fx.cx, |s, _| s.references.query.as_ref().map(|q| q.nav_id))
        .expect("a references query");
    fx.send(Message::ReferencesBatch {
        pane_id: pane,
        nav_id,
        hits: vec![
            hit(
                NAV_PATH,
                12,
                "        pub fn dist(&self, other: &Point) -> f64 {",
                "dist",
                NavRole::Definition,
            ),
            hit(
                NAV_PATH,
                22,
                "    println!(\"{}\", p.dist(&p));",
                "dist",
                NavRole::Reference,
            ),
        ],
    });
    fx.send(Message::ReferencesBatch {
        pane_id: pane,
        nav_id,
        hits: vec![
            hit(
                "src/route.rs",
                8,
                "    let total: f64 = legs.iter().map(|l| l.a.dist(&l.b)).sum();",
                "dist",
                NavRole::Reference,
            ),
            hit(
                "src/route.rs",
                3,
                "/// The summed dist of every leg.",
                "dist",
                NavRole::Text,
            ),
        ],
    });
    fx.send(Message::ReferencesFinished {
        pane_id: pane,
        nav_id,
        truncated: false,
    });
    let img = fx.shot(&format!("{tag}-references-panel"));
    crop(
        &img,
        &format!("{tag}-references-panel-crop"),
        300,
        560,
        1140,
        340,
    );

    // The path filter on `geom`, text matches shown, and F4 pressed twice: the second hit of the
    // visible order is the current row.
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| {
                s.references.show_text = true;
                s.references.set_path_filter("geom");
                let field = s.references_filter.clone();
                field.update(cx, |f, cx| f.set_value("geom", w, cx));
                s.step_references(true, cx);
                s.step_references(true, cx);
            })
        })
        .unwrap();
    fx.cx.run_until_parked();
    let img = fx.shot(&format!("{tag}-references-filter"));
    crop(
        &img,
        &format!("{tag}-references-filter-crop"),
        300,
        560,
        1140,
        380,
    );
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| {
                s.references.show_text = false;
                s.references.set_path_filter("");
                s.references.current = None;
                let field = s.references_filter.clone();
                field.update(cx, |f, cx| f.set_value("", w, cx));
            })
        })
        .unwrap();
    fx.cx.run_until_parked();

    // Go to symbol in project: the navigator on `#`, answered by `SymbolsListed`.
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| s.go_to_symbol(&kubiq::app::GoToSymbol, w, cx))
        })
        .unwrap();
    fx.cx.run_until_parked();
    // The request waits for the typing to pause.
    fx.cx.advance_clock(std::time::Duration::from_millis(200));
    fx.cx.run_until_parked();
    let nav_id = state
        .read_with(&fx.cx, |s, _| s.symbols.asked.as_ref().map(|(id, ..)| *id))
        .expect("a symbols query");
    fx.send(Message::SymbolsListed {
        pane_id: pane,
        nav_id,
        symbols: vec![
            target(NAV_PATH, 2, "Point", SymbolKind::Class, Some("outer")),
            target(NAV_PATH, 12, "dist", SymbolKind::Method, Some("Point")),
            target("src/math.rs", 12, "sqrt", SymbolKind::Function, None),
            target("src/route.rs", 5, "Route", SymbolKind::Class, None),
            target("src/route.rs", 20, "ROUTE_MAX", SymbolKind::Constant, None),
        ],
        partial: false,
    });
    let img = fx.shot(&format!("{tag}-symbol-picker"));
    crop(&img, &format!("{tag}-symbol-picker-crop"), 300, 0, 900, 420);
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| {
                s.close_navigator(cx);
                let field = s.command_input.clone();
                field.update(cx, |f, cx| f.set_value("", w, cx));
            })
        })
        .unwrap();
    fx.cx.run_until_parked();

    // Leave the window as the scenes found it, so the next palette's shots match this one's: the
    // References panel empty and its region put back, no symbols on hand, the keyboard in the
    // buffer, the pointer off the text.
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| {
                s.references.query = None;
                s.symbols.answered = None;
                if s.regions_open(cx).1 && !bottom_open {
                    s.toggle_region(Region::Bottom, w, cx);
                }
                if let Some(buffer) = s.file(key, cx).and_then(|f| f.buffer()).cloned() {
                    buffer.update(cx, |b, cx| b.focus(w, cx));
                }
                cx.notify();
            });
            w.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: gpui::point(px(40.), px(1000.)),
                    pressed_button: None,
                    modifiers: gpui::Modifiers::default(),
                }),
                cx,
            );
        })
        .unwrap();
    fx.cx.run_until_parked();
}

/// The ids [`seed_task_workspaces`] makes.
struct TaskWorkspaces {
    /// A task with no workspace.
    plain: TaskId,
    /// A task in review, bound to `feat-auth`.
    review: TaskId,
    /// A mission in Review, bound to `kubiq/ship-v2`.
    mission: TaskId,
}

fn a_task(key: &str, title: &str, status: Status) -> TaskRecord {
    let mut task = TaskRecord::new(title.to_string(), None, Utc::now());
    task.key = Some(key.to_string());
    task.status = status;
    task
}

/// `feat-auth` bound to a task in review, `ship-v2` bound to a mission, and the board's tasks.
fn seed_task_workspaces(fx: &mut Fx, ws: ProjectId) -> TaskWorkspaces {
    let p = fx.project;
    update(fx, |s, _, cx| s.switch_workspace(p, cx));
    let plain = a_task("T-40", "Rate-limit the login endpoint", Status::Ready);
    let review = a_task("T-41", "Token check on every request", Status::InReview);
    let mut mission = a_task("M-2", "Ship v2", Status::InProgress);
    mission.level = Some(kubiq_proto::work::Level::Mission);
    let mut sub = a_task("T-43", "Write the migration notes", Status::InProgress);
    sub.parent = Some(mission.id);
    let ids = TaskWorkspaces {
        plain: plain.id,
        review: review.id,
        mission: mission.id,
    };
    let mission_ws = ProjectId::generate();
    let mut snap = snapshot();
    snap.record.id = p;
    snap.record.workspaces = vec![
        WorkspaceRecord {
            id: ws,
            name: "feat-auth".to_string(),
            path: "/tmp/kubiq.worktrees/feat-auth".to_string(),
            branch: Some("feat/auth".to_string()),
            base: Some("main".to_string()),
            origin: WorkspaceOrigin::Created,
            binding: Some(WorkspaceBinding::Task(ids.review)),
            item: None,
        },
        WorkspaceRecord {
            id: mission_ws,
            name: "kubiq-ship-v2".to_string(),
            path: "/tmp/kubiq.worktrees/kubiq-ship-v2".to_string(),
            branch: Some("kubiq/ship-v2".to_string()),
            base: Some("main".to_string()),
            origin: WorkspaceOrigin::Created,
            binding: Some(WorkspaceBinding::Mission(ids.mission)),
            item: None,
        },
    ];
    fx.send(Message::ProjectChanged { project: snap });
    let mut rows = workspace_rows(p, ws);
    rows[1].binding = Some(WorkspaceBinding::Task(ids.review));
    rows.push(WorkspaceRow {
        id: Some(mission_ws),
        name: "kubiq-ship-v2".to_string(),
        path: "/tmp/kubiq.worktrees/kubiq-ship-v2".to_string(),
        branch: Some("kubiq/ship-v2".to_string()),
        head: "5d0e9a1".to_string(),
        changes: Some(0),
        base: Some("main".to_string()),
        ahead_behind: Some((7, 0)),
        binding: Some(WorkspaceBinding::Mission(ids.mission)),
        ..Default::default()
    });
    fx.send(Message::Workspaces {
        project_id: p,
        rows,
    });
    for task in [plain, review, mission, sub] {
        fx.send(Message::TaskCreated {
            project_id: p,
            task,
        });
    }
    fx.send(Message::MissionChanged {
        project_id: p,
        mission: Box::new(kubiq_proto::mission::MissionSnapshot {
            project_id: p,
            task_id: ids.mission,
            phase: kubiq_proto::mission::Phase::Review,
            settings: kubiq_proto::mission::MissionSettings {
                workspace: kubiq_proto::mission::MissionWorkspace::PerMission,
                ..Default::default()
            },
            documents: Vec::new(),
            open_threads: 0,
            needs_you: Vec::new(),
            running: Vec::new(),
            next: Vec::new(),
            agents: Vec::new(),
            replan_at: None,
        }),
    });
    ids
}

fn task_workspace_scenes(fx: &mut Fx, ids: &TaskWorkspaces, tag: &str) {
    let p = fx.project;
    update(fx, |s, _, cx| s.switch_workspace(p, cx));

    // The board: Create workspace on a card, the bound branch on another.
    fx.mode(RailMode::TASKS);
    update(fx, |s, _, cx| s.select_task(ids.plain, cx));
    let img = fx.shot(&format!("{tag}-ws-board"));
    crop(&img, &format!("{tag}-ws-board-cards"), 0, 40, 1000, 420);
    // The task in review: its detail's hand-off row.
    update(fx, |s, _, cx| s.select_task(ids.review, cx));
    fx.shot(&format!("{tag}-ws-task-handoff"));

    // The mission panel: the workspace chip and the Review hand-off.
    update(fx, |s, _, cx| s.open_mission_panel(ids.mission, cx));
    fx.shot(&format!("{tag}-ws-mission-panel"));

    // The mission dialog's Workspace row.
    update(fx, |s, window, cx| s.open_new_mission(window, cx));
    fx.shot(&format!("{tag}-ws-mission-dialog"));
    update(fx, |s, _, cx| s.close_new_mission(cx));

    // Teams: the auth agents run on `feat/auth` and wear the branch chip.
    fx.mode(RailMode::TEAMS);
    fx.shot(&format!("{tag}-ws-teams"));
}

/// `feat-auth` bound to a task, the task itself, and a harness to start.
fn seed_agent_workspaces(fx: &mut Fx, ws: ProjectId) {
    let p = fx.project;
    update(fx, |s, _, cx| s.switch_workspace(p, cx));
    let task = TaskId::generate();
    let mut snap = snapshot();
    snap.record.id = p;
    snap.record.workspaces = vec![WorkspaceRecord {
        id: ws,
        name: "feat-auth".to_string(),
        path: "/tmp/kubiq.worktrees/feat-auth".to_string(),
        branch: Some("feat/auth".to_string()),
        base: Some("main".to_string()),
        origin: WorkspaceOrigin::Created,
        binding: Some(WorkspaceBinding::Task(task)),
        item: None,
    }];
    fx.send(Message::ProjectChanged { project: snap });
    let now = Utc::now();
    fx.send(Message::TaskCreated {
        project_id: p,
        task: TaskRecord {
            id: task,
            session: None,
            status: Status::InProgress,
            priority: Priority::Normal,
            shape: None,
            kind: None,
            level: None,
            parent: None,
            references: Vec::new(),
            prerequisites: Vec::new(),
            attachments: Vec::new(),
            complexity: None,
            key: Some("T-41".to_string()),
            link: None,
            assigned_to: None,
            labels: Vec::new(),
            colour: None,
            title: "Token check on every request".to_string(),
            description: String::new(),
            steps: Vec::new(),
            comments: Vec::new(),
            approve: false,
            review_of: None,
            worker: None,
            auto_fails: 0,
            mission: None,
            created_at: now,
            updated_at: now,
        },
    });
    fx.send(Message::AgentTypes {
        agent_types: vec![AgentTypeInfo {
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
        }],
    });
}

fn agent_workspace_scenes(fx: &mut Fx, ws: ProjectId, tag: &str) {
    let p = fx.project;
    update(fx, |s, _, cx| s.switch_workspace(p, cx));
    fx.mode(RailMode::AGENTS);
    let img = fx.shot(&format!("{tag}-ws-agents"));
    crop(&img, &format!("{tag}-ws-agents-sidebar"), 0, 0, 420, 500);

    // The New agent form with the Workspace dropdown open.
    update(fx, |s, window, cx| {
        s.open_new_agent(Default::default(), window, cx);
        s.set_new_agent_tab(NewAgentTab::Harness, window, cx);
        s.pick_new_agent_target(
            Target::Harness {
                agent_type: "claude-code".to_string(),
                account: None,
            },
            window,
            cx,
        );
        s.toggle_new_agent_list(OpenList::Workspace, window, cx);
    });
    fx.shot(&format!("{tag}-ws-agent-row"));

    // **New workspace…** chosen: the branch and base line.
    update(fx, |s, window, cx| {
        s.pick_new_agent_workspace(WorkspacePick::New, window, cx)
    });
    fx.shot(&format!("{tag}-ws-agent-new"));

    // Start, refused: the branch is checked out in `feat-auth`.
    let mut agent = None;
    update(fx, |s, _, cx| agent = s.start_new_agent(cx));
    fx.send(Message::WorkspaceError {
        project_id: p,
        agent_id: agent,
        error: WorkspaceRefusal::CheckedOutIn {
            branch: "kubiq/claude-code".to_string(),
            workspace: "feat-auth".to_string(),
            id: Some(ws),
        },
    });
    fx.shot(&format!("{tag}-ws-agent-refused"));
    update(fx, |s, _, cx| s.close_new_agent(cx));
}

fn workspace_rows(p: ProjectId, ws: ProjectId) -> Vec<WorkspaceRow> {
    vec![
        WorkspaceRow {
            id: Some(p),
            name: "kubiq".to_string(),
            path: "/tmp/kubiq".to_string(),
            branch: Some("main".to_string()),
            head: "9f3a10c".to_string(),
            main: true,
            changes: Some(4),
            ..Default::default()
        },
        WorkspaceRow {
            id: Some(ws),
            name: "feat-auth".to_string(),
            path: "/tmp/kubiq.worktrees/feat-auth".to_string(),
            branch: Some("feat/auth".to_string()),
            head: "4c8b221".to_string(),
            changes: Some(3),
            base: Some("main".to_string()),
            ahead_behind: Some((4, 1)),
            kubiq_changed: true,
            ..Default::default()
        },
        WorkspaceRow {
            id: None,
            name: "review".to_string(),
            path: "/tmp/kubiq.worktrees/review".to_string(),
            branch: Some("fix/terminal-refit".to_string()),
            head: "1aa5c62".to_string(),
            ..Default::default()
        },
    ]
}

/// The project's catalogue record with one linked workspace and its rows. Answers the
/// workspace's id.
fn seed_workspaces(fx: &mut Fx) -> ProjectId {
    let p = fx.project;
    let ws = ProjectId::generate();
    let mut snap = snapshot();
    snap.record.id = p;
    snap.record.workspaces = vec![WorkspaceRecord {
        id: ws,
        name: "feat-auth".to_string(),
        path: "/tmp/kubiq.worktrees/feat-auth".to_string(),
        branch: Some("feat/auth".to_string()),
        base: Some("main".to_string()),
        origin: WorkspaceOrigin::Created,
        binding: None,
        item: None,
    }];
    fx.send(Message::ProjectChanged { project: snap });
    fx.send(Message::Workspaces {
        project_id: p,
        rows: workspace_rows(p, ws),
    });
    ws
}

/// The linked root's own tree and Git state, as its host would send them once it opens.
fn seed_linked_root(fx: &mut Fx, ws: ProjectId) {
    use EntryKind::{Dir, File};
    fx.send(Message::ProjectTreeListing {
        project_id: ws,
        rel_path: String::new(),
        listings: vec![listing(
            "",
            vec![
                entry("", "crates", Dir),
                entry("", "docs", Dir),
                entry("", "Cargo.toml", File),
                entry("", "README.md", File),
            ],
        )],
    });
    let mut over = overview("feat/auth");
    over.upstream = None;
    over.ahead = Some(4);
    over.behind = Some(1);
    over.remotes = vec![kubiq_proto::git::GitRemote {
        name: "origin".into(),
        url: "git@github.com:acme/kubiq.git".into(),
        is_default: true,
    }];
    fx.send(Message::GitOverview {
        project_id: ws,
        repo: String::new(),
        overview: Some(over),
    });
    fx.send(Message::GitRefs {
        project_id: ws,
        repo: String::new(),
        refs: vec![
            gref("main", GitRefKind::Local, false),
            gref("feat/auth", GitRefKind::Local, true),
            gref("origin/main", GitRefKind::Remote, false),
        ],
    });
    fx.send(Message::GitLogPage {
        project_id: ws,
        repo: String::new(),
        cursor: None,
        commits: vec![
            commit(
                "77ab012",
                "Check the token on every request",
                Some("9f3a10c"),
                vec![kubiq_proto::git::GitDecoration {
                    name: "feat/auth".into(),
                    kind: kubiq_proto::git::GitDecorationKind::Local,
                }],
            ),
            commit(
                "9f3a10c",
                "Refit the terminal on resize",
                None,
                vec![kubiq_proto::git::GitDecoration {
                    name: "main".into(),
                    kind: kubiq_proto::git::GitDecorationKind::Current,
                }],
            ),
        ],
        next_cursor: None,
    });
    fx.send(Message::GitWorkingTree {
        project_id: ws,
        generation: 1,
        entries: vec![gentry(
            "crates/kubiq/src/auth.rs",
            None,
            Some(GitPathChange::Modified),
        )],
        rollups: Vec::new(),
        repos: Vec::new(),
        truncated: false,
    });
}

fn update(
    fx: &mut Fx,
    f: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>),
) {
    let state = fx.state.clone();
    fx.cx
        .update_window(fx.window, |_, window, cx| {
            state.update(cx, |state, cx| f(state, window, cx))
        })
        .unwrap();
    fx.cx.run_until_parked();
}

fn workspace_scenes(fx: &mut Fx, ws: ProjectId, tag: &str) {
    let p = fx.project;
    // Start every theme on the main workspace.
    update(fx, |s, _, cx| s.switch_workspace(p, cx));
    fx.mode(RailMode::IDE);

    // The explorer header's dropdown, open.
    update(fx, |s, _, cx| {
        s.open_workspace_menu(p, (64., 110.), false, cx)
    });
    fx.send(Message::Workspaces {
        project_id: p,
        rows: workspace_rows(p, ws),
    });
    let img = fx.shot(&format!("{tag}-ws-menu"));
    crop(&img, &format!("{tag}-ws-menu-crop"), 0, 0, 460, 320);
    update(fx, |s, _, cx| s.close_menu(cx));

    // The New workspace dialog, then the same with a `CheckedOutIn` refusal.
    update(fx, |s, window, cx| s.open_new_workspace(p, window, cx));
    fx.shot(&format!("{tag}-ws-new"));
    update(fx, |s, window, cx| {
        s.workspace_name_input
            .update(cx, |input, cx| input.set_value("main", window, cx));
        s.set_new_workspace_mode(kubiq::state::workspace::BranchMode::Detached, cx);
        s.set_new_workspace_mode(kubiq::state::workspace::BranchMode::Existing, cx);
        s.pick_new_workspace_branch("main".to_string(), cx);
        s.create_workspace(cx);
    });
    fx.send(Message::WorkspaceError {
        project_id: p,
        agent_id: None,
        error: WorkspaceRefusal::CheckedOutIn {
            branch: "main".to_string(),
            workspace: "kubiq".to_string(),
            id: Some(p),
        },
    });
    fx.shot(&format!("{tag}-ws-new-refused"));
    update(fx, |s, _, cx| s.close_new_workspace(cx));

    // The Remove dialog, with an `Uncommitted` refusal.
    update(fx, |s, _, cx| s.open_remove_workspace(p, ws, cx));
    fx.shot(&format!("{tag}-ws-remove"));
    update(fx, |s, _, cx| s.remove_workspace(false, cx));
    fx.send(Message::WorkspaceError {
        project_id: p,
        agent_id: None,
        error: WorkspaceRefusal::Uncommitted(3),
    });
    fx.shot(&format!("{tag}-ws-remove-refused"));
    update(fx, |s, _, cx| s.close_remove_workspace(cx));

    // On the linked workspace: the IDE, the status bar, the rail badge and the Git screen.
    update(fx, |s, _, cx| s.switch_workspace(ws, cx));
    seed_linked_root(fx, ws);
    fx.send(Message::Workspaces {
        project_id: p,
        rows: workspace_rows(p, ws),
    });
    fx.mode(RailMode::IDE);
    let img = fx.shot(&format!("{tag}-ws-linked-ide"));
    crop(&img, &format!("{tag}-ws-linked-header"), 0, 0, 460, 140);
    crop(
        &img,
        &format!("{tag}-ws-status"),
        W as u32 - 720,
        H as u32 - 40,
        720,
        40,
    );
    crop(&img, &format!("{tag}-ws-rail"), 0, H as u32 - 200, 120, 200);
    update(fx, |s, _, cx| {
        s.open_workspace_menu(p, (W - 420., H - 30.), true, cx)
    });
    let img = fx.shot(&format!("{tag}-ws-status-menu"));
    crop(
        &img,
        &format!("{tag}-ws-status-menu-crop"),
        W as u32 - 760,
        H as u32 - 300,
        760,
        300,
    );
    update(fx, |s, _, cx| s.close_menu(cx));
    fx.mode(RailMode::GIT);
    let img = fx.shot(&format!("{tag}-ws-git"));
    crop(&img, &format!("{tag}-ws-git-top"), 0, 0, W as u32, 260);
}

// ---- The runbook viewer, over a private sample the repository does not hold ----

const RUNBOOK_REL: &str = "docs/sample.runbook.md";

/// The sample's text: `KUBIQ_RUNBOOK_SAMPLE`, else `_data/docs/sample.runbook.md` beside the
/// workspace root. `None` skips the scenario. The file is private and never copied here.
fn runbook_sample() -> Option<String> {
    let path = std::env::var("KUBIQ_RUNBOOK_SAMPLE").unwrap_or_else(|_| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../_data/docs/sample.runbook.md"
        )
        .to_string()
    });
    let text = std::fs::read_to_string(&path).ok();
    if text.is_none() {
        println!("runbook shots: skipped, no sample at {path}");
    }
    text
}

/// The host's answer for a document: the states derived from the commands, the lints and one
/// attempt for each `output` block that names an attempt, as the evidence would hold them.
fn runbook_snapshot(text: &str) -> kubiq_proto::runbook::Snapshot {
    use kubiq_runbook::evidence::{Evidence, Finished, LOCAL_USER, Outcome, Record, Started};
    use kubiq_runbook::format::BlockKind;
    use kubiq_runbook::model::{OUTPUT, Runbook};
    use kubiq_runbook::{graph, lint, params, shell::Os};

    let book = Runbook::parse(text);
    let bindings = params::Bindings::defaults(&book);
    let commands = graph::commands_on(&book, &bindings, Os::current(), &|_| true);
    let lints = lint::lint(&book, Some(&bindings));
    let mut evidence = Evidence::default();
    for block in &book.source.blocks {
        let BlockKind::Fence(f) = &block.kind else {
            continue;
        };
        let Some(a) = f.attrs.as_ref().filter(|_| f.lang == OUTPUT) else {
            continue;
        };
        let (Some(cell), Some(id)) = (a.get("cell"), a.get("attempt").and_then(|v| v.parse().ok()))
        else {
            continue;
        };
        let Some(command) = commands.get(cell) else {
            continue;
        };
        let code = a.get("exit").and_then(|v| v.parse().ok());
        evidence.records.push(Record::Started(Started {
            attempt: id,
            cell: cell.to_string(),
            run: a.get("run").and_then(|v| v.parse().ok()).unwrap_or(1),
            prev: None,
            by: LOCAL_USER.into(),
            at: a.get("at").unwrap_or("2026-12-08T10:00:00Z").into(),
            shell: command.shell.clone(),
            target: None,
            command: command.display.clone(),
            hash: command.hash.clone(),
            of: None,
            prereqs: vec![],
            forced: false,
            request: None,
            log: String::new(),
        }));
        evidence.records.push(Record::Finished(Finished {
            attempt: id,
            at: a.get("at").unwrap_or("2026-12-08T10:00:01Z").into(),
            outcome: code.map_or(Outcome::Cancelled, |code| Outcome::Exit { code }),
            passed: code == Some(0),
            took_ms: 1000,
            lines: a.get("lines").and_then(|v| v.parse().ok()).unwrap_or(0),
            bytes: a.get("bytes").and_then(|v| v.parse().ok()).unwrap_or(0),
            truncated: false,
            excerpt: String::new(),
        }));
    }
    let attempts = evidence
        .attempts()
        .into_iter()
        .enumerate()
        .map(|(i, a)| {
            let f = a.finished.as_ref();
            kubiq_proto::runbook::AttemptView {
                attempt: a.id(),
                ordinal: i as u64 + 1,
                cell: a.started.cell.clone(),
                run: a.started.run,
                status: f
                    .map(|f| f.outcome.label())
                    .unwrap_or_else(|| "running".into()),
                passed: a.passed(),
                lines: f.map_or(0, |f| f.lines),
                bytes: f.map_or(0, |f| f.bytes),
                truncated: false,
                at: a.started.at.clone(),
                by: a.started.by.clone(),
            }
        })
        .collect();
    kubiq_proto::runbook::Snapshot {
        rev: params::short_hash(text.as_bytes()),
        states: graph::states(&book, &commands, &evidence, &lints),
        commands,
        lints,
        pending: vec![],
        status: Default::default(),
        params: vec![],
        attempts,
        env: String::new(),
        auto_notify: true,
        pending_notify: 0,
    }
}

fn scroll(fx: &mut Fx, dy: f32) {
    let window = fx.window;
    fx.cx
        .update_window(window, |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    source: Default::default(),
                    position: gpui::point(px(700.), px(450.)),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
                    modifiers: gpui::Modifiers::default(),
                    touch_phase: gpui::TouchPhase::Moved,
                }),
                cx,
            )
        })
        .unwrap();
    fx.cx.run_until_parked();
}

#[test]
#[ignore]
fn runbook_capture() {
    let Some(text) = runbook_sample() else { return };
    let mut fx = open();
    let p = fx.project;
    fx.send(Message::ProjectTreeListing {
        project_id: p,
        rel_path: String::new(),
        listings: vec![
            listing("", vec![entry("", "docs", EntryKind::Dir)]),
            listing(
                "docs",
                vec![entry("docs", "sample.runbook.md", EntryKind::File)],
            ),
        ],
    });
    fx.mode(RailMode::IDE);
    let state = fx.state.clone();
    state.update(&mut fx.cx, |s, cx| {
        s.select_file(RUNBOOK_REL.to_string(), cx)
    });
    fx.cx.run_until_parked();
    let len = text.len() as u64;
    fx.send(Message::ProjectFileContents {
        project_id: p,
        rel_path: RUNBOOK_REL.to_string(),
        contents: kubiq_proto::files::FileContents {
            bytes: text.as_bytes().to_vec(),
            len,
            truncated: false,
            is_binary: false,
            version: Some(kubiq_proto::files::FileVersion {
                len,
                modified: None,
            }),
        },
    });
    // The arrival is applied on a draw, and the draw opens the runbook's tab.
    fx.shot("runbook-warmup");
    fx.send(Message::RunbookEvent {
        project_id: p,
        rel: RUNBOOK_REL.to_string(),
        event: Box::new(kubiq_proto::runbook::RunbookEvent::State {
            snapshot: runbook_snapshot(&text),
            bound: None,
        }),
    });
    fx.shot("runbook-top");

    // Scroll down to the cells with runs.
    for _ in 0..4 {
        scroll(&mut fx, -400.);
    }
    fx.shot("runbook-cells");
    scroll(&mut fx, -900.);
    fx.shot("runbook-cells-later");

    // One cell shut: the first cell with a run.
    let key = (p, RUNBOOK_REL.to_string());
    let id = kubiq_runbook::model::Runbook::parse(&text)
        .cells
        .iter()
        .find(|c| c.id == "inventory-resources")
        .map(|c| c.id.clone())
        .or_else(|| {
            kubiq_runbook::model::Runbook::parse(&text)
                .cells
                .first()
                .map(|c| c.id.clone())
        })
        .expect("the sample has a cell");
    fx.cx.update(|cx| {
        if let Some(tab) = kubiq::state::runbook::runbooks(cx).tabs.get_mut(&key) {
            tab.shut.insert(id);
        }
    });
    fx.cx.run_until_parked();
    fx.shot("runbook-collapsed");
}

/// Crop in logical pixels from a window `w` logical pixels wide.
fn crop_w(img: &image::RgbaImage, w: f32, name: &str, x: u32, y: u32, cw: u32, ch: u32) {
    let s = img.width() / w as u32;
    let (x, y) = (x * s, y * s);
    let cw = (cw * s).min(img.width() - x);
    let ch = (ch * s).min(img.height() - y);
    let sub = image::imageops::crop_imm(img, x, y, cw, ch).to_image();
    let path = out_dir().join(format!("{name}.png"));
    sub.save(&path).unwrap();
    println!("wrote {}", path.display());
}

impl Fx {
    /// Open a strip-owned More panel, as a click on its button does.
    fn open_more(&mut self, id: &str) -> bool {
        let id = id.to_string();
        let opened = self
            .cx
            .update_window(self.window, |_, window, _| {
                kubiq::ui::kit::strip::open_more(window, &id)
            })
            .unwrap();
        self.cx.run_until_parked();
        opened
    }

    /// A left click at a logical point.
    fn click(&mut self, x: f32, y: f32) {
        use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point};
        let position = point(px(x), px(y));
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        ] {
            self.cx
                .update_window(self.window, |_, window, cx| {
                    window.dispatch_event(event, cx);
                })
                .unwrap();
            self.cx.run_until_parked();
        }
    }
}

/// The tool strips (`kit::ToolStrip`) at a wide and a narrow window: the titlebar, the explorer
/// header, the Git, Teams and Tasks toolbars, and the More panels. `KUBIQ_SHOTS` names the folder.
#[test]
#[ignore]
fn strips_capture() {
    for (w, tag) in [(1440., "wide"), (900., "mid"), (640., "narrow")] {
        let mut fx = open_sized(w, 700.);
        seed(&mut fx);
        let wl = w as u32;

        fx.mode(RailMode::IDE);
        let img = fx.shot(&format!("strip-{tag}-ide"));
        crop_w(&img, w, &format!("strip-{tag}-titlebar"), 0, 0, wl, 48);
        crop_w(
            &img,
            w,
            &format!("strip-{tag}-explorer"),
            0,
            0,
            420.min(wl),
            120,
        );
        if fx.open_more("explorer-actions") {
            let img = fx.shot(&format!("strip-{tag}-explorer-more"));
            crop_w(
                &img,
                w,
                &format!("strip-{tag}-explorer-more-crop"),
                0,
                0,
                520.min(wl),
                320,
            );
        }

        // The titlebar's own More panel, opened where its chevron is.
        let state = fx.state.clone();
        state.update(&mut fx.cx, |s, cx| s.open_overflow_menu((w - 4., 34.), cx));
        fx.cx.run_until_parked();
        fx.shot(&format!("strip-{tag}-titlebar-more"));
        if tag == "narrow" {
            // The first row is New terminal, a split button: its chevron at the row's right end
            // opens the new-pane list beside the row, and the panel closes.
            fx.click(624., 52.);
            fx.shot(&format!("strip-{tag}-titlebar-split-list"));
            // Escape peels the list.
            let window = fx.window;
            fx.cx
                .update_window(window, |_, w, cx| {
                    state.update(cx, |s, cx| {
                        s.cancel_dialog(&kubiq::app::DialogCancel, w, cx)
                    })
                })
                .unwrap();
            fx.cx.run_until_parked();
        }
        state.update(&mut fx.cx, |s, cx| s.close_menu(cx));
        fx.cx.run_until_parked();

        fx.mode(RailMode::GIT);
        let img = fx.shot(&format!("strip-{tag}-git"));
        crop_w(&img, w, &format!("strip-{tag}-git-toolbar"), 0, 0, wl, 110);

        fx.mode(RailMode::TEAMS);
        let img = fx.shot(&format!("strip-{tag}-teams"));
        crop_w(
            &img,
            w,
            &format!("strip-{tag}-teams-toolbar"),
            0,
            0,
            wl,
            110,
        );
        if fx.open_more("teams-actions") {
            fx.shot(&format!("strip-{tag}-teams-more"));
            // Escape closes a strip's own More panel too.
            let (state, window) = (fx.state.clone(), fx.window);
            let closed = fx
                .cx
                .update_window(window, |_, w, cx| {
                    state.update(cx, |s, cx| {
                        s.cancel_dialog(&kubiq::app::DialogCancel, w, cx)
                    });
                    !kubiq::ui::kit::strip::dismiss_open(w)
                })
                .unwrap();
            assert!(closed, "Escape left the Teams' More panel open");
            fx.cx.run_until_parked();
        }

        fx.mode(RailMode::TASKS);
        let img = fx.shot(&format!("strip-{tag}-tasks"));
        crop_w(
            &img,
            w,
            &format!("strip-{tag}-tasks-toolbar"),
            0,
            0,
            wl,
            130,
        );
        if fx.open_more("board-actions") {
            fx.shot(&format!("strip-{tag}-tasks-more"));
        }
    }
}

/// One Activity round for the capture: `n` sessions, one blocked, and counters at `at`.
fn activity_round(n: i32, at: f64) -> Box<kubiq_db::pg::activity::PgActivity> {
    use kubiq_db::pg::activity::{PgActivity, PgActivityStats, PgLock, PgSession};
    let sessions = (0..n)
        .map(|i| PgSession {
            pid: 4100 + i,
            user: Some(if i % 2 == 0 { "app" } else { "report" }.into()),
            application: "swingo-api".into(),
            database: Some("swingo".into()),
            state: Some(if i % 3 == 0 { "active" } else { "idle" }.into()),
            query: "SELECT o.id, o.total FROM orders o WHERE o.customer_id = $1".into(),
            query_secs: Some(2.5 + f64::from(i)),
            state_secs: Some(40.0 + f64::from(i)),
            blocked_by: if i == 3 { vec![4100] } else { Vec::new() },
            own: i == 1,
            ..PgSession::default()
        })
        .collect();
    Box::new(PgActivity {
        sessions,
        locks: vec![PgLock {
            pid: 4103,
            database: Some("swingo".into()),
            relation: Some("orders".into()),
            lock_type: "relation".into(),
            mode: "RowExclusiveLock".into(),
            granted: false,
            ..PgLock::default()
        }],
        stats: PgActivityStats {
            transactions: (at * 37.0 + (at * 1.3).sin() * 40.0) as i64,
            blocks_hit: 9_900 + (at as i64 % 7) * 10,
            blocks_read: 100,
            temp_files: 2,
            temp_bytes: 4_096 * (at as i64 % 5 + 1),
            sampled_at: at,
        },
        databases: vec!["postgres".into(), "swingo".into()],
        top: (0..8)
            .map(|i| kubiq_db::pg::activity::TopQuery {
                query: format!(
                    "SELECT o.id, o.total, c.name FROM dbo.orders o JOIN dbo.customers c \
                     ON c.id = o.customer_id WHERE o.created_at >= @p{i} ORDER BY o.total DESC"
                ),
                database: Some("swingo".into()),
                executions: 1_200 / (i + 1),
                cpu_us: 9_000_000 / (i + 1),
                duration_us: 14_000_000 / (i + 1),
                reads: 480_000 / (i + 1),
                last_run: Some("2026-12-17T10:42:07.513".into()),
                ..Default::default()
            })
            .collect(),
        ..PgActivity::default()
    })
}

/// The DB explorer: a table open on its folders, the object groups and a synonym.
#[test]
#[ignore = "a capture, not a check"]
fn db_explorer_capture() {
    use kubiq_proto::db::{
        ColumnMeta, ConnectionConfig, DbConnection, DbKeystore, DbKind, DbListing, DbNode,
        DbObject, ObjectKind, PartKind, PasswordState, TablePart, TableRef,
    };
    use kubiq_proto::ids::DbConnId;
    let mut fx = open_sized(1100., 2400.);
    let conn = DbConnId::generate();
    let mut config = ConnectionConfig::new(DbKind::MsSql);
    config.name = "helpdesk".to_string();
    fx.send(Message::DbConnectionsListed {
        project_id: fx.project,
        connections: vec![DbConnection {
            id: conn,
            config,
            password: PasswordState::default(),
            agent: Default::default(),
            ssh: None,
            advanced: false,
        }],
        keystore: DbKeystore::Ready,
    });
    let state = fx.state.clone();
    state.update(&mut fx.cx, |s, cx| s.toggle_mode(RailMode::DB, cx));
    fx.mode(RailMode::DB);
    let object = |kind: ObjectKind, name: &str, target: Option<TableRef>| DbObject {
        kind,
        name: name.into(),
        schema: Some("dbo".into()),
        database: Some("hd".into()),
        target,
        comment: None,
        approx_rows: None,
        args: None,
    };
    let to = |db: &str| Some(TableRef::new(Some(db), Some("dbo"), "HD_CONVERSATION"));
    let objects = vec![
        object(ObjectKind::Table, "ticket", None),
        object(ObjectKind::Synonym, "H1001_CONVERSATION", to("hd")),
        object(ObjectKind::Synonym, "H1001_REMOTE", to("hd_assistant")),
        object(ObjectKind::Sequence, "ticket_number", None),
        object(ObjectKind::Function, "open_tickets", None),
        object(ObjectKind::Procedure, "close_ticket", None),
        object(ObjectKind::Type, "email", None),
        object(ObjectKind::Event, "nightly", None),
    ];
    let mut id = ColumnMeta::new(DbKind::MsSql, "id", "int");
    id.is_pk = true;
    let part = |kind: PartKind, name: &str, detail: &str| TablePart {
        kind,
        name: name.into(),
        detail: detail.into(),
    };
    let table = DbListing::Table {
        columns: vec![id, ColumnMeta::new(DbKind::MsSql, "author", "int")],
        parts: vec![
            part(PartKind::PrimaryKey, "ticket_pk", "(id)"),
            part(
                PartKind::ForeignKey,
                "ticket_author",
                "(author) REFERENCES dbo.author(id)",
            ),
            part(PartKind::Check, "ticket_state", "([state]>(0))"),
            part(PartKind::UniqueIndex, "ticket_pk", "clustered (id)"),
            part(PartKind::Index, "ticket_by_author", "nonclustered (author)"),
            part(PartKind::Trigger, "ticket_touch", "after insert, update"),
        ],
    };
    for (node, listing) in [
        (DbNode::Databases, DbListing::Names(vec!["hd".into()])),
        (
            DbNode::Schemas {
                database: "hd".into(),
            },
            DbListing::Names(vec!["dbo".into()]),
        ),
        (
            DbNode::Objects {
                database: "hd".into(),
                schema: Some("dbo".into()),
            },
            DbListing::Objects(objects),
        ),
        (
            DbNode::Table {
                table: TableRef::new(Some("hd"), Some("dbo"), "ticket"),
            },
            table,
        ),
    ] {
        // Open every row there is, so the next listing has a row that waits for it.
        for _ in 0..3 {
            state.update(&mut fx.cx, |s, cx| {
                let tree = &mut s.db_mut(cx).expect("a project").tree;
                let shut: Vec<String> = tree
                    .rows()
                    .iter()
                    .filter(|row| !row.node.expanded && row.node.expandable())
                    .filter(|row| !row.node.label.starts_with("H1001"))
                    .map(|row| row.node.id.clone())
                    .collect();
                for id in shut {
                    tree.toggle(conn, &id, DbKind::MsSql);
                }
            });
        }
        fx.send(Message::DbTreeListing {
            project_id: fx.project,
            conn,
            node,
            result: Ok(listing),
            kept: Some(chrono::Utc::now()),
        });
    }
    state.update(&mut fx.cx, |s, cx| {
        let tree = &mut s.db_mut(cx).expect("a project").tree;
        let shut: Vec<String> = tree
            .rows()
            .iter()
            .filter(|row| matches!(row.node.kind, kubiq::state::db::tree::NodeKind::Folder(_)))
            .filter(|row| !row.node.expanded)
            .map(|row| row.node.id.clone())
            .collect();
        for id in shut {
            tree.toggle(conn, &id, DbKind::MsSql);
        }
        cx.notify();
    });
    fx.shot("db-explorer-structure");
}

/// A table tab with a duplicated row, an edit and its row menu up. `KUBIQ_SHOTS` names the folder.
#[test]
#[ignore]
fn db_table_capture() {
    use kubiq::state::db::pending::RowMark;
    use kubiq::state::db::table::RowMenu;
    use kubiq::ui::db::table::TableWidgets;
    use kubiq_proto::db::{
        ColumnMeta, ConnectionConfig, DbConnection, DbKeystore, DbKind, DbPage, PasswordState,
        ResultSet, TableRef, Value,
    };
    use kubiq_proto::ids::DbConnId;
    let mut fx = open_sized(1440., 700.);
    let conn = DbConnId::generate();
    let table = TableRef::new(Some("shop"), Some("public"), "person");
    let key = kubiq::state::db::db_table_key(conn, &table);
    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.name = "main".to_string();
    fx.send(Message::DbConnectionsListed {
        project_id: fx.project,
        connections: vec![DbConnection {
            id: conn,
            config,
            password: PasswordState::default(),
            agent: Default::default(),
            ssh: None,
            advanced: false,
        }],
        keystore: DbKeystore::Ready,
    });
    fx.mode(RailMode::DB);
    let state = fx.state.clone();
    state.update(&mut fx.cx, |s, cx| s.open_db_table(conn, table, cx));
    fx.cx.run_until_parked();
    let mut id = ColumnMeta::new(DbKind::Postgres, "id", "integer");
    id.is_pk = true;
    id.auto_increment = true;
    let columns = vec![
        id,
        ColumnMeta::new(DbKind::Postgres, "name", "text"),
        ColumnMeta::new(DbKind::Postgres, "city", "text"),
    ];
    let (session, query) = state.update(&mut fx.cx, |s, cx| {
        let tab = s.db_mut(cx).and_then(|db| db.table_tab_mut(&key));
        let tab = tab.expect("the table tab");
        (tab.session, tab.query.expect("a page was asked"))
    });
    let person = |id, name: &str, city: &str| {
        vec![
            Value::Int(id),
            Value::Text(name.into()),
            Value::Text(city.into()),
        ]
    };
    fx.send(Message::DbTablePageResult {
        project_id: fx.project,
        session,
        query,
        result: Ok(Box::new(DbPage {
            columns: columns.clone(),
            rows: ResultSet {
                columns,
                rows: vec![
                    person(1, "Ada", "London"),
                    person(2, "Grace", "New York"),
                    person(3, "Edsger", "Rotterdam"),
                ],
                truncated: false,
            },
            exact_count: Some(3),
        })),
        elapsed_ms: 4,
    });
    let grid = state.update(&mut fx.cx, |s, cx| {
        let tab = s.db_mut(cx).and_then(|db| db.table_tab_mut(&key));
        TableWidgets::of(tab.expect("the table tab"))
            .expect("its widgets")
            .grid
            .clone()
    });
    grid.update(&mut fx.cx, |grid, cx| {
        grid.duplicate_row(1, cx);
    });
    state.update(&mut fx.cx, |s, cx| {
        let db = s.db_mut(cx).expect("a project");
        let tab = db.table_tab_mut(&key).expect("the table tab");
        tab.pending_rows = 1;
        tab.show_sql = true;
        db.row_menu = Some(RowMenu {
            epoch: 1,
            key: key.clone(),
            x: 700.,
            y: 260.,
            mark: RowMark::Inserted,
            pending: 1,
        });
        s.workbench.open_menu = Some(kubiq::state::MenuId::DbRow);
        cx.notify();
    });
    fx.cx.run_until_parked();
    fx.shot("db-table-row-menu");
}

/// The Activity page of an advanced connection's admin tab, seeded with rounds, at a wide, a mid
/// and a narrow window, for PostgreSQL and SQL Server. `KUBIQ_SHOTS` names the folder.
#[test]
#[ignore]
fn db_activity_capture() {
    use kubiq_proto::db::{ConnectionConfig, DbConnection, DbKeystore, DbKind, PasswordState};
    use kubiq_proto::ids::{DbConnId, DbQueryId};
    for (kind, engine) in [(DbKind::Postgres, "pg"), (DbKind::MsSql, "ms")] {
        for (w, tag) in [(1440., "wide"), (900., "mid"), (640., "narrow")] {
            let mut fx = open_sized(w, 700.);
            let conn = DbConnId::generate();
            let mut config = ConnectionConfig::new(kind);
            config.name = "main".to_string();
            fx.send(Message::DbConnectionsListed {
                project_id: fx.project,
                connections: vec![DbConnection {
                    id: conn,
                    config,
                    password: PasswordState::default(),
                    agent: Default::default(),
                    ssh: None,
                    advanced: true,
                }],
                keystore: DbKeystore::Ready,
            });
            fx.mode(RailMode::DB);
            let state = fx.state.clone();
            state.update(&mut fx.cx, |s, cx| s.open_db_activity(conn, cx));
            fx.cx.run_until_parked();
            fx.shot(&format!("db-activity-{engine}-{tag}-open"));
            let key = kubiq::state::db::db_activity_key(conn);
            for round in 0..12 {
                state.update(&mut fx.cx, |s, cx| {
                    let tab = s
                        .db_mut(cx)
                        .and_then(|db| db.activity_tab_mut(&key))
                        .expect("the Activity page");
                    let request = DbQueryId::generate();
                    tab.asked(request, std::time::Instant::now());
                    tab.accept(
                        request,
                        Ok(activity_round(6, 1_000.0 + f64::from(round) * 2.0)),
                    );
                    tab.paused = true;
                    cx.notify();
                });
            }
            fx.cx.run_until_parked();
            fx.shot(&format!("db-activity-{engine}-{tag}"));
            if kind == DbKind::MsSql && tag != "mid" {
                state.update(&mut fx.cx, |s, cx| {
                    let tab = s
                        .db_mut(cx)
                        .and_then(|db| db.activity_tab_mut(&key))
                        .expect("the Activity page");
                    tab.view = kubiq::state::db::activity::ActivityView::Top;
                    cx.notify();
                });
                fx.cx.run_until_parked();
                fx.shot(&format!("db-activity-{engine}-{tag}-top"));
                let round = activity_round(6, 1.0);
                let q = round.top[0].clone();
                fx.cx.update(|cx| {
                    kubiq::ui::cells::zoom::open_text(
                        cx,
                        "Statement 1".into(),
                        format!("{} runs \u{b7} avg CPU 7.50 ms", q.executions),
                        q.query
                            .replace(" ON ", "\n  ON ")
                            .replace(" WHERE", "\nWHERE"),
                        Some("sql"),
                    )
                });
                fx.cx.run_until_parked();
                fx.shot(&format!("db-activity-{engine}-{tag}-query"));
                fx.cx.update(kubiq::ui::cells::zoom::close);
                fx.cx.run_until_parked();
            }
        }
    }
}

/// Find in a chat transcript (⌘F): a chat tab with a seeded transcript and the bar open on a
/// query with several hits, the current one marked. `KUBIQ_SHOTS` names the folder.
#[test]
#[ignore]
fn chat_find_capture() {
    use kubiq_proto::conversation::{ConvContent, ConvUpdate};
    let mut fx = open_sized(1200., 760.);
    let p = fx.project;
    let session = WorkSession {
        id: SessionId::generate(),
        name: "kubiq".to_string(),
        branch: "main".to_string(),
        worktree: false,
    };
    let a = agent(
        "planner",
        session.id,
        "main",
        Activity::Writing,
        "Claude Code",
    );
    let id = a.id;
    fx.send(Message::ConversationStarted {
        project_id: p,
        agent: Box::new(a.clone()),
        session: session.clone(),
        accepts_input: true,
    });
    fx.send(Message::WorkList {
        project_id: p,
        sessions: vec![session],
        agents: vec![a],
        tasks: Vec::new(),
    });
    let said: [(bool, &str); 4] = [
        (true, "Why does the parser drop the last line?"),
        (
            false,
            "The **parser** stops at the final newline. In `parser.rs` the loop exits before it \
             reads the tail.\n\n- Read the tail after the loop.\n- Add a test for the parser.",
        ),
        (true, "Fix the parser and run the tests."),
        (
            false,
            "Done. The parser now reads the last line, and the new test passes.",
        ),
    ];
    for (seq, (user, text)) in said.iter().enumerate() {
        let content = ConvContent::Text(text.to_string());
        let update = if *user {
            ConvUpdate::UserChunk {
                content,
                message_id: Some(format!("u{seq}")),
                at: None,
            }
        } else {
            ConvUpdate::AgentChunk {
                content,
                message_id: Some(format!("m{seq}")),
                subagent: None,
                at: None,
            }
        };
        fx.send(Message::ConversationUpdate {
            agent_id: id,
            seq: seq as u64 + 1,
            update: Box::new(update),
            raw: None,
        });
    }

    fx.mode(RailMode::IDE);
    let mut slot = 0;
    update(&mut fx, |s, _, cx| {
        if let Some(tab) = s.open_chat_tab_now(cx) {
            s.attach_chat(tab, Some(id), cx);
            slot = s
                .open_project(cx)
                .and_then(|o| o.chats.iter().find(|t| t.id == tab).map(|t| t.slot))
                .unwrap_or(0);
        }
    });
    fx.shot("chat-find-closed");
    update(&mut fx, |s, window, cx| {
        kubiq::ui::conversation::find::open(s, slot, window, cx);
        let input = s.transcript_scrolls[slot]
            .find
            .borrow()
            .input
            .clone()
            .unwrap();
        input.update(cx, |i, cx| i.set_value("parser", window, cx));
        s.transcript_scrolls[slot].find.borrow_mut().fresh = true;
        cx.notify();
    });
    fx.shot("chat-find-open");
    update(&mut fx, |s, _, cx| {
        kubiq::ui::conversation::find::step(s, slot, false, cx)
    });
    fx.shot("chat-find-prev");
}

/// Agents that work with other agents (`D326`): All Teams with the agent over every project on top,
/// the sidebar with its marks, and the chat of a background agent.
#[test]
#[ignore]
fn agent_family_capture() {
    use kubiq_proto::conversation::ConvContent;
    use kubiq_proto::messages::AgentReach;
    use kubiq_proto::work::{AgentLease, MAIL_PREFIX};
    let mut fx = open_sized(1500., 900.);
    let p = fx.project;
    let session = WorkSession {
        id: SessionId::generate(),
        name: "kubiq".to_string(),
        branch: "main".to_string(),
        worktree: false,
    };
    let make = |name: &str, activity| agent(name, session.id, "main", activity, "Claude Code");
    let mut boss = make("coordinator", Activity::Thinking);
    let mut parser = make("parser", Activity::Writing);
    let mut tests = make("tests", Activity::Writing);
    let peer = make("reviewer", Activity::Thinking);
    let alone = make("alone", Activity::Thinking);
    boss.control.reach = AgentReach::Kubiq;
    boss.control.leases = vec![AgentLease {
        what: "Messages from coordinator to reviewer".to_string(),
        to: Some(peer.id),
        until: Utc::now().timestamp_millis() + 3_600_000,
    }];
    for child in [&mut parser, &mut tests] {
        child.parent = Some(boss.id);
    }
    parser.control.background = true;
    parser.control.waiting = 2;
    let mut tasks = Vec::new();
    for (key, title, owner) in [
        ("K-1", "Fix the parser", &mut parser),
        ("K-2", "Cover it with tests", &mut tests),
    ] {
        let task = a_task(key, title, Status::InProgress);
        owner.task = Some(task.id);
        tasks.push(task);
    }
    let agents = vec![boss, parser.clone(), tests, peer, alone];
    for agent in &agents {
        fx.send(Message::ConversationStarted {
            project_id: p,
            agent: Box::new(agent.clone()),
            session: session.clone(),
            accepts_input: true,
        });
    }
    fx.send(Message::WorkList {
        project_id: p,
        sessions: vec![session],
        agents,
        tasks,
    });
    let head = "(project kubiq, the agent that you work for). This is not from the user.";
    for (seq, content) in [
        format!("{MAIL_PREFIX}coordinator\" {head}\n\nThe parser drops the last line. Fix it."),
        "The loop exits before it reads the tail. I will fix it.".to_string(),
    ]
    .into_iter()
    .enumerate()
    {
        let content = ConvContent::Text(content);
        let update = match seq {
            0 => ConvUpdate::UserChunk {
                content,
                message_id: Some("u".to_string()),
                at: None,
            },
            _ => ConvUpdate::AgentChunk {
                content,
                message_id: Some("m".to_string()),
                subagent: None,
                at: None,
            },
        };
        fx.send(Message::ConversationUpdate {
            agent_id: parser.id,
            seq: seq as u64 + 1,
            update: Box::new(update),
            raw: None,
        });
    }
    fx.mode(RailMode::TEAMS_ALL);
    fx.shot("family-all-teams");
    fx.mode(RailMode::AGENTS);
    update(&mut fx, |s, _, cx| s.go_to_agent(parser.id, cx));
    fx.shot("family-agents");
}

/// A window with one agent whose conversation is empty.
fn open_agent(w: f32, h: f32) -> (Fx, AgentId) {
    let mut fx = open_sized(w, h);
    let p = fx.project;
    let session = WorkSession {
        id: SessionId::generate(),
        name: "kubiq".to_string(),
        branch: "main".to_string(),
        worktree: false,
    };
    let a = agent(
        "planner",
        session.id,
        "main",
        Activity::Writing,
        "Claude Code",
    );
    let id = a.id;
    fx.send(Message::ConversationStarted {
        project_id: p,
        agent: Box::new(a.clone()),
        session: session.clone(),
        accepts_input: true,
    });
    fx.send(Message::WorkList {
        project_id: p,
        sessions: vec![session],
        agents: vec![a],
        tasks: Vec::new(),
    });
    (fx, id)
}

/// Draw frames until the pictures that render in the background have landed.
fn settle(fx: &mut Fx) {
    for _ in 0..30 {
        // New colours have to stand still on the clock of the test before a diagram is drawn.
        fx.cx.advance_clock(kubiq::state::diagrams::COLOURS_REST);
        fx.cx
            .update_window(fx.window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        fx.cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

/// The figures of the formats `blocks`, `excalidraw`, `drawio` and `archify`, drawn from the example
/// in the help of each: the cards, the dialog and the tab. Dark and light.
#[test]
#[ignore]
fn figure_formats_capture() {
    use kubiq::state::figures::Home;
    use kubiq_proto::conversation::ConvUpdate;
    use kubiq_proto::figure::{FigureBlock, FigureId, FigureRecord, FigureState, Format};
    use serde_json::json;

    let draw = |format, source: serde_json::Value| {
        kubiq_figure::draw(format, &source, &Default::default()).expect("the figure draws")
    };
    let example = |format| {
        let help = kubiq_figure::help(format);
        let (_, rest) = help.split_once("## Example").expect("an example");
        let (language, rest) = rest.split_once("```").unwrap().1.split_once('\n').unwrap();
        let source = rest.split("```").next().unwrap();
        draw(
            format,
            match language {
                "json" => serde_json::from_str(source).expect("the example is JSON"),
                _ => source.into(),
            },
        )
    };
    let rows: Vec<_> = (1..=24)
        .map(|n| json!({"name": format!("crates/part-{n}"), "lines": format!("{}", n * 317)}))
        .collect();
    let long = draw(
        Format::Blocks,
        json!({"components": [
            {"id": "root", "component": "Column", "children": ["cards", "list"]},
            {"id": "cards", "component": "Row", "children": ["a", "b"]},
            {"id": "a", "component": "Card", "child": "at", "weight": 1},
            {"id": "at", "component": "Text", "text": "**Before**\n\nThe host waits for each write."},
            {"id": "b", "component": "Card", "child": "bt", "weight": 1},
            {"id": "bt", "component": "Text", "text": "**After**\n\nThe host queues the writes, and one thread does them in order."},
            {"id": "list", "component": "List", "children": {"path": "/rows", "componentId": "row"}},
            {"id": "row", "component": "Row", "children": ["name", "lines"]},
            {"id": "name", "component": "Text", "text": {"path": "name"}, "weight": 3},
            {"id": "lines", "component": "Text", "text": {"path": "lines"}, "weight": 1}
        ], "dataModel": {"rows": rows}}),
    );
    let figure = |title: &str, drawn| FigureRecord {
        id: FigureId::generate(),
        title: title.to_string(),
        state: FigureState::Ready,
        revisions: vec![drawn],
        brief: None,
        model: None,
        dropped: 0,
        saves: 0,
    };
    let figures = [
        (
            "blocks",
            figure("Checks of the release", example(Format::Blocks)),
        ),
        ("blocks-long", figure("What changed", long)),
        ("excalidraw", figure("The bus", example(Format::Excalidraw))),
        ("drawio", figure("Two halves", example(Format::Drawio))),
        (
            "archify",
            figure("A cached report", example(Format::Archify)),
        ),
    ];

    let (mut fx, id) = open_agent(1100., 2150.);
    for (n, (_, record)) in figures.iter().enumerate() {
        fx.send(Message::ConversationUpdate {
            agent_id: id,
            seq: n as u64 + 1,
            update: Box::new(ConvUpdate::Figure(Box::new(FigureBlock {
                figure: record.clone(),
                tool_call: None,
                subagent: None,
            }))),
            raw: None,
        });
    }
    fx.mode(RailMode::AGENTS);
    update(&mut fx, |s, _, cx| s.reveal_agent(id, cx));
    for (theme, name) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        settle(&mut fx);
        fx.shot(&format!("formats-{name}"));
    }

    let (mut fx, id) = open_agent(1280., 800.);
    for (theme, name) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        for (format, record) in &figures {
            let record = record.clone();
            update(&mut fx, move |s, _, cx| {
                s.open_figure(Home::Agent(id), record, 0, None, cx)
            });
            fx.shot(&format!("formats-dialog-{format}-{name}"));
            update(&mut fx, |s, _, cx| s.close_image_zoom(cx));
        }
    }
    fx.mode(RailMode::IDE);
    for (format, record) in figures {
        fx.send(Message::FigureShow {
            project_id: fx.project,
            figure: Box::new(record),
        });
        fx.shot(&format!("formats-tab-{format}-light"));
    }
}

/// An `html` figure: the example of its help, a larger page and a page that is refused. The cards
/// and the dialog, dark and light.
#[test]
#[ignore]
fn html_figure_capture() {
    use kubiq::state::figures::Home;
    use kubiq_proto::conversation::ConvUpdate;
    use kubiq_proto::figure::{Drawn, FigureBlock, FigureId, FigureRecord, FigureState, Format};

    let help = kubiq_figure::help(Format::Html);
    let example = help.split("```html\n").nth(1).unwrap();
    let example = example.split("```").next().unwrap();
    let page = r#"<style>
h1{font-size:20px;margin:0 0 12px} .row{display:grid;grid-template-columns:repeat(3,1fr);gap:12px}
.card{background:var(--surface);border:1px solid var(--border);border-radius:10px;padding:14px;box-shadow:0 2px 8px rgba(0,0,0,.25)}
.k{color:var(--muted);font-size:12px} .v{font-size:26px;font-weight:700;color:var(--accent)}
.bar{height:8px;border-radius:4px;background:linear-gradient(90deg,var(--c1),var(--c2));margin-top:8px}
table{width:100%;border-collapse:collapse;margin-top:16px} th,td{text-align:left;padding:8px;border-bottom:1px solid var(--border)}
.ok{color:var(--success)} .no{color:var(--danger)} .tag{background:var(--accent-soft);border-radius:4px;padding:2px 6px}
</style><h1>Release <em>overview</em></h1>
<div class=row><div class=card><div class=k>Builds</div><div class=v>128</div><div class=bar style="width:80%"></div></div>
<div class=card><div class=k>Failures</div><div class=v>3</div><div class=bar style="width:12%"></div></div>
<div class=card><div class=k>Median</div><div class=v>6m 12s</div></div></div>
<table><tr><th>Crate<th>Tests<th>State</tr><tr><td><code>kubiq-proto</code><td>161<td class=ok>✓ pass</tr>
<tr><td><code>kubiq-host</code> <span class=tag>slow</span><td>1204<td class=no>✗ fail</tr></table>
<ul><li>First point → second<li>Second <b>point</b></ul>"#;
    let figure = |title: &str, source: &str| FigureRecord {
        id: FigureId::generate(),
        title: title.to_string(),
        state: FigureState::Ready,
        revisions: vec![Drawn::source_only(Format::Html, source.to_string())],
        brief: None,
        model: None,
        dropped: 0,
        saves: 0,
    };
    let main = figure("The release", page);
    let refused = "<p onclick=\"go()\">Go</p>";
    let (mut fx, id) = open_agent(1100., 1150.);
    for (n, record) in [
        figure("Two cards", example),
        main.clone(),
        figure("A page that acts", refused),
    ]
    .into_iter()
    .enumerate()
    {
        fx.send(Message::ConversationUpdate {
            agent_id: id,
            seq: n as u64 + 1,
            update: Box::new(ConvUpdate::Figure(Box::new(FigureBlock {
                figure: record,
                tool_call: None,
                subagent: None,
            }))),
            raw: None,
        });
    }
    fx.mode(RailMode::AGENTS);
    update(&mut fx, |s, _, cx| s.reveal_agent(id, cx));
    for (theme, name) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        settle(&mut fx);
        fx.shot(&format!("html-{name}"));
    }
    update(&mut fx, |s, _, cx| {
        s.open_figure(Home::Agent(id), main, 0, None, cx)
    });
    for (theme, name) in [(ThemeId::LIGHT, "light"), (ThemeId::DARK, "dark")] {
        fx.theme(theme);
        settle(&mut fx);
        fx.shot(&format!("html-dialog-{name}"));
    }
}

/// Agents' figures in a transcript: a Mermaid fence, a graph, a chart, an SVG, and the states with
/// no picture. Then the zoom dialog on the graph, with its steps. Dark and light.
#[test]
#[ignore]
fn figures_capture() {
    use kubiq::state::figures::{Home, Menu, MenuAct};
    use kubiq_proto::conversation::{ConvContent, ConvUpdate};
    use kubiq_proto::figure::{Drawn, FigureBlock, FigureId, FigureRecord, FigureState, Format};
    use serde_json::json;

    let draw = |format, source: serde_json::Value| {
        kubiq_figure::draw(format, &source, &Default::default()).expect("the figure draws")
    };
    let graph = |nodes: serde_json::Value| {
        draw(
            Format::Graph,
            json!({
                "nodes": nodes,
                "groups": {"Kubiq": ["ui", "bus", "host"]},
                "edges": ["ui -> bus: PromptAgent", "bus -> host", "host -> cli: stdin",
                    "cli -> host: stream-json", "host -> store: transcript"],
                "steps": [
                    {"show": ["ui -> bus"], "caption": "The composer sends the prompt to the bus."},
                    {"show": ["bus -> host", "host -> cli"],
                        "caption": "The coordinator writes the prompt to the harness."},
                    {"show": ["cli -> host", "host -> store"],
                        "caption": "The answer streams back, and the host keeps it."}
                ]
            }),
        )
    };
    let first = graph(json!({
        "ui": {"label": "Interface", "kind": "frontend", "path": "crates/kubiq"},
        "bus": {"label": "Bus", "kind": "messagebus"},
        "host": {"label": "Coordinator", "kind": "backend"},
        "cli": {"label": "Harness", "kind": "external"},
        "store": {"label": "Store", "kind": "database"}
    }));
    let second = graph(json!({
        "ui": {"label": "Interface", "sublabel": "GPUI window", "kind": "frontend", "path": "crates/kubiq"},
        "bus": {"label": "Bus", "sublabel": "flume channels", "kind": "messagebus",
            "note": "Every message goes through the bus."},
        "host": {"label": "Coordinator", "sublabel": "one run loop", "kind": "backend"},
        "cli": {"label": "Harness", "sublabel": "Claude Code", "kind": "external"},
        "store": {"label": "Store", "sublabel": "config root", "kind": "database"}
    }));
    let chart = draw(
        Format::Chart,
        json!({"type": "bar", "unit": "ms", "x": ["Cold", "Warm", "Hot"],
            "series": {"Before": [840, 310, 120], "After": [420, 95, 60]}}),
    );
    let svg = Drawn::source_only(
        Format::Svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 120">
<defs><marker id="tip" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0 L10 5 L0 10 z" fill="#4c8dff"/></marker></defs>
<rect x="10" y="35" width="120" height="50" rx="8" fill="none" stroke="#4c8dff" stroke-width="2"/>
<text x="70" y="65" text-anchor="middle" font-size="15" fill="currentColor">Write</text>
<path d="M132 60 L286 60" stroke="#4c8dff" stroke-width="2" marker-end="url(#tip)"/>
<rect x="290" y="35" width="120" height="50" rx="8" fill="none" stroke="#3fb68b" stroke-width="2"/>
<text x="350" y="65" text-anchor="middle" font-size="15" fill="currentColor">Read back</text>
</svg>"##
            .into(),
    );

    let (mut fx, id) = open_agent(1100., 1720.);
    let mut seq = 0;
    let mut say = |fx: &mut Fx, update: ConvUpdate| {
        seq += 1;
        fx.send(Message::ConversationUpdate {
            agent_id: id,
            seq,
            update: Box::new(update),
            raw: None,
        });
    };
    let prose = |n: usize, text: &str| ConvUpdate::AgentChunk {
        content: ConvContent::Text(text.to_string()),
        message_id: Some(format!("m{n}")),
        subagent: None,
        at: None,
    };
    let record = |title: &str, state: FigureState, revisions: Vec<Drawn>| FigureRecord {
        id: FigureId::generate(),
        title: title.to_string(),
        state,
        revisions,
        brief: None,
        model: None,
        dropped: 0,
        saves: 0,
    };
    let block = |figure: FigureRecord| {
        ConvUpdate::Figure(Box::new(FigureBlock {
            figure,
            tool_call: None,
            subagent: None,
        }))
    };
    say(
        &mut fx,
        ConvUpdate::UserChunk {
            content: ConvContent::Text("How does a prompt get to the harness?".into()),
            message_id: Some("u0".into()),
            at: None,
        },
    );
    say(
        &mut fx,
        prose(
            1,
            "A prompt takes three steps:\n\n```mermaid\nflowchart LR\n  A[Composer] --> B{Bus}\n  \
             B -->|local| C[Coordinator]\n  B -->|remote| D[Tunnel]\n  D --> C\n  C --> \
             E[(Harness)]\n```\n\nThe figure below has the parts.",
        ),
    );
    let main = record(
        "How a prompt gets to the harness",
        FigureState::Ready,
        vec![first, second],
    );
    say(&mut fx, block(main.clone()));
    say(&mut fx, prose(2, "The change halves the start time."));
    say(
        &mut fx,
        block(record("Start time", FigureState::Ready, vec![chart])),
    );
    say(
        &mut fx,
        block(record(
            "Write, then read back",
            FigureState::Ready,
            vec![svg],
        )),
    );
    let mut drawing = record("The order of a turn", FigureState::Drawing, Vec::new());
    drawing.brief = Some(
        "Draw the messages of one turn, from the prompt to the end of the turn, as a sequence."
            .into(),
    );
    drawing.model = Some("claude-haiku".into());
    say(&mut fx, block(drawing));
    let failed = FigureState::Failed {
        reason: "the agent gave no figure after 3 tries".into(),
    };
    say(
        &mut fx,
        block(record("The states of a pane", failed, Vec::new())),
    );
    let broken = Drawn::source_only(Format::Mermaid, "flowchart LR\n  A[Open --> B".into());
    say(
        &mut fx,
        block(record("A broken flow", FigureState::Ready, vec![broken])),
    );

    fx.mode(RailMode::AGENTS);
    update(&mut fx, |s, _, cx| s.reveal_agent(id, cx));
    for (theme, name) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        settle(&mut fx);
        fx.shot(&format!("figures-{name}"));
    }

    let (mut fx, id) = open_agent(1280., 800.);
    for (theme, name) in [(ThemeId::LIGHT, "light"), (ThemeId::DARK, "dark")] {
        fx.theme(theme);
        let main = main.clone();
        update(&mut fx, move |s, _, cx| {
            s.open_figure(Home::Agent(id), main, 1, None, cx)
        });
        fx.shot(&format!("figure-dialog-{name}"));
        update(&mut fx, |s, _, cx| {
            s.step_figure(true, cx);
            s.step_figure(true, cx);
        });
        fx.shot(&format!("figure-dialog-step-{name}"));
    }
    update(&mut fx, |s, _, cx| {
        let menu = Menu {
            act: MenuAct::Copy,
            at: (1120., 690.),
            title: main.title.clone(),
            home: Home::Agent(id),
            drawn: main.revisions[1].clone().into(),
            pictured: true,
        };
        s.open_figure_menu(menu, cx)
    });
    fx.shot("figure-dialog-menu-dark");

    // A tall figure in a chat beside the editor, and the tab of a terminal agent's figure.
    update(&mut fx, |s, _, cx| {
        s.close_menu(cx);
        s.close_image_zoom(cx);
    });
    let steps = ["Read", "Plan", "Edit", "Build", "Test", "Review", "Commit"];
    let edges: Vec<String> = steps.windows(2).map(|w| w.join(" -> ")).collect();
    let nodes: serde_json::Map<String, serde_json::Value> = steps
        .iter()
        .map(|name| (name.to_string(), json!({"label": name})))
        .collect();
    let tall = draw(
        Format::Graph,
        json!({"direction": "down", "nodes": nodes, "edges": edges}),
    );
    fx.mode(RailMode::IDE);
    fx.send(Message::ConversationUpdate {
        agent_id: id,
        seq: 1,
        update: Box::new(block(record("One change", FigureState::Ready, vec![tall]))),
        raw: None,
    });
    update(&mut fx, |s, _, cx| {
        if let Some(tab) = s.open_chat_tab_now(cx) {
            s.attach_chat(tab, Some(id), cx);
        }
    });
    fx.send(Message::FigureShow {
        project_id: fx.project,
        figure: Box::new(main),
    });
    fx.shot("figure-tab-dark");
}

/// Agents' canvases: the card in each state, the tab in each of its states with its toolbar and
/// prompt line, the toolbar in a narrow tab, and the settings row. Dark and light.
#[test]
#[ignore]
fn canvas_capture() {
    use kubiq::state::canvas::panel_key;
    use kubiq::web_export::bridge::FromCanvas;
    use kubiq_proto::canvas::{
        CanvasDoc, CanvasEvent, CanvasId, CanvasRecord, CanvasState, Pack, RevisionInfo,
    };
    use kubiq_proto::conversation::ConvUpdate;

    let record = |title: &str, state, status: &str, revisions: u64, waiting| CanvasRecord {
        id: CanvasId::generate(),
        title: title.into(),
        state,
        status: status.into(),
        revisions: (1..=revisions)
            .map(|number| RevisionInfo {
                number,
                at: 0,
                note: String::new(),
            })
            .collect(),
        current: revisions.min(2),
        packs: Vec::new(),
        waiting,
        model: None,
        saves: 1,
    };
    let reason = "The account has no credit left for this model.".to_string();
    let records = [
        record("How the bus works", CanvasState::Working, "", 0, 0),
        record(
            "Traffic of the last hour",
            CanvasState::Working,
            "I add a filter for each host",
            3,
            2,
        ),
        record(
            "The three layers of a request, from the window to the harness and back again",
            CanvasState::Idle,
            "The page is complete",
            4,
            0,
        ),
        record(
            "Release plan",
            CanvasState::Failed { reason },
            "I move the dates",
            1,
            1,
        ),
        record(
            "An old draft",
            CanvasState::Closed,
            "The page is complete",
            2,
            0,
        ),
    ];
    let update_of = |record: &CanvasRecord, seq, agent_id| Message::ConversationUpdate {
        agent_id,
        seq,
        update: Box::new(ConvUpdate::Canvas(Box::new(record.clone()))),
        raw: None,
    };
    let themes = [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")];

    let (mut fx, id) = open_agent(1000., 900.);
    for (n, record) in records.iter().enumerate() {
        fx.send(update_of(record, n as u64 + 1, id));
    }
    fx.mode(RailMode::AGENTS);
    update(&mut fx, |s, _, cx| s.reveal_agent(id, cx));
    for (theme, name) in themes {
        fx.theme(theme);
        fx.shot(&format!("canvas-cards-{name}"));
    }

    let archive = out_dir().join("canvas-pack.bin");
    let mut bytes = b"[]".to_vec();
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(b"KUBQBND1");
    std::fs::write(&archive, bytes).unwrap();
    let open = |w: f32, h: f32, record: &CanvasRecord| {
        let (mut fx, id) = open_agent(w, h);
        fx.send(update_of(record, 1, id));
        fx.mode(RailMode::IDE);
        let canvas = record.id.clone();
        update(&mut fx, |s, _, cx| s.open_canvas(id, &canvas, cx));
        (fx, id)
    };
    let doc = |fx: &mut Fx, agent_id, record: &CanvasRecord| {
        fx.send(Message::CanvasEvent {
            agent_id,
            canvas_id: record.id.clone(),
            event: Box::new(CanvasEvent::Doc(Box::new(CanvasDoc {
                revision: 2,
                files: [("index.html".into(), "<p>page</p>".into())].into(),
                ..CanvasDoc::default()
            }))),
        });
    };
    let packed = |fx: &mut Fx| {
        fx.send(Message::WebBundleReady {
            app: Pack::Core.app().into(),
            version: "1".into(),
            path: archive.display().to_string(),
        });
    };
    let both = |fx: &mut Fx, name: &str| {
        for (theme, tone) in themes {
            fx.theme(theme);
            fx.shot(&format!("canvas-tab-{name}-{tone}"));
        }
    };

    // No page yet, then the packs on their way, then a pack that failed.
    let (mut fx, id) = open(1280., 800., &records[0]);
    both(&mut fx, "writes");
    let (mut fx, id2) = open(1280., 800., &records[1]);
    doc(&mut fx, id2, &records[1]);
    fx.send(Message::WebBundlePending {
        app: Pack::Core.app().into(),
        done: 2,
        total: 5,
        file: "npm/d3@7/dist/d3.min.js".into(),
    });
    both(&mut fx, "fetches");
    fx.send(Message::WebBundleFailed {
        app: Pack::Core.app().into(),
        error: "The download failed. Check the network.".into(),
    });
    both(&mut fx, "no-pack");
    let _ = id;

    // The page is open: every button works, and the question before a close.
    let (mut fx, id) = open(1280., 800., &records[1]);
    doc(&mut fx, id, &records[1]);
    packed(&mut fx);
    let key = panel_key(id, &records[1].id);
    let of = key.clone();
    update(&mut fx, |s, _, cx| {
        s.canvas_frame(&of, FromCanvas::Ready, cx)
    });
    both(&mut fx, "live");
    let of = key.clone();
    update(&mut fx, |s, window, cx| {
        let message = "TypeError: rows is undefined (app.js:12)".into();
        s.canvas_frame(
            &of,
            FromCanvas::Error {
                message,
                page: true,
            },
            cx,
        );
        s.canvas_frame(&of, FromCanvas::Hung, cx);
        s.canvas_frame(&of, FromCanvas::CommentMode { on: true }, cx);
        s.confirm_close_canvas(&of, true, cx);
        let input = s.canvases.tabs[&of].prompt.as_ref().unwrap().input.clone();
        input.update(cx, |input, cx| {
            input.set_value("Show the errors in red", window, cx)
        });
    });
    both(&mut fx, "trouble");

    for (record, name) in [(&records[3], "failed"), (&records[4], "closed")] {
        let (mut fx, id) = open(1280., 800., record);
        doc(&mut fx, id, record);
        packed(&mut fx);
        both(&mut fx, name);
    }

    // A narrow tab hides a part of the toolbar behind More.
    let (mut fx, id) = open(980., 700., &records[1]);
    doc(&mut fx, id, &records[1]);
    packed(&mut fx);
    let of = panel_key(id, &records[1].id);
    update(&mut fx, |s, _, cx| {
        s.canvases.menu = Some((of, (540., 80.)));
        s.open_menu(kubiq::state::MenuId::Canvas, cx);
    });
    both(&mut fx, "narrow");

    let mut fx = open_sized(1280., 1000.);
    update(&mut fx, |s, _, cx| {
        s.toggle_settings(cx);
        s.set_settings_nav(
            kubiq::state::settings::SettingsSection(kubiq::ext::ids::EDITOR),
            cx,
        );
    });
    for (theme, name) in themes {
        fx.theme(theme);
        fx.shot(&format!("canvas-settings-{name}"));
    }
}

/// API mode: the source tree, an open request with its variables, a JSON answer and the other
/// states of the tab, in a dark and a light theme. `KUBIQ_SHOTS` names the folder.
#[test]
#[ignore]
fn api_capture() {
    use kubiq::state::api::tab::{Answer, Facet, Pane};
    use kubiq::state::api::{Node, api_key};
    use kubiq_proto::api::{
        ApiEnvironment, ApiEvent, ApiFile, ApiFound, ApiNode, ApiRequest, ApiSource, ApiTree,
        CollectionPlace, Exchange, HistoryOutcome, HistoryRow, ItemKind, Layer, OpenedFile, Pair,
        ResponseView, SendFailure, SentView, VariableView,
    };
    use kubiq_proto::bus::FromClient;
    use kubiq_proto::ids::{ApiHistoryId, ApiSourceId};

    const REQUEST: &str = r#"info:
  name: Create an order
  type: http
http:
  method: POST
  url: "{{base_url}}/v1/orders"
  headers:
    - name: Accept
      value: application/json
    - name: X-Trace
      value: "{{$guid}}"
      disabled: true
  params:
    - name: expand
      value: customer
      type: query
    - name: dry_run
      value: "1"
      type: query
      disabled: true
  body:
    type: json
    data: |-
      {
        "customer": "{{customer}}",
        "lines": [{ "sku": "KB-1", "quantity": 2 }]
      }
  auth:
    type: bearer
    token: "{{token}}"
examples:
  - name: empty order
    request:
      body: { type: json, data: '{ "lines": [] }' }
  - name: unknown customer
    request:
      url: "{{base_url}}/v1/orders"
docs: Makes an order for a customer.
"#;
    const ENVIRONMENT: &str = "name: staging\nvariables:\n  - name: base_url\n    value: https://staging.shop.test\n  - name: customer\n    value: \"\"\n  - secret: true\n    name: token\n  - secret: true\n    name: admin_token\n";
    const ANSWER: &str = r#"{"id":"ord_48213","status":"pending","total":129.5,"paid":false,"customer":{"id":"cus_77","name":"Ada Lovelace","email":"ada@shop.test"},"lines":[{"sku":"KB-1","quantity":2,"price":49.75},{"sku":"SHIP","quantity":1,"price":30}],"note":null}"#;

    let mut fx = open();
    let project = fx.project;
    let event = |fx: &mut Fx, event: ApiEvent| {
        fx.send(Message::ApiEvent {
            project_id: project,
            event: Box::new(event),
        })
    };
    let node = |path: &str, name: &str, method: Option<&str>, children: Vec<ApiNode>| ApiNode {
        path: path.to_string(),
        name: name.to_string(),
        kind: match method {
            Some(_) => ItemKind::Http,
            None => ItemKind::Folder,
        },
        method: method.map(str::to_string),
        problem: None,
        children,
    };
    let environment = |name: &str, protected: bool, secrets: Vec<(&str, bool)>| ApiEnvironment {
        name: name.to_string(),
        path: format!("environments/{name}.yml"),
        protected,
        verify_off: false,
        ca_file: None,
        secrets: secrets
            .into_iter()
            .map(|(name, saved)| (name.to_string(), saved))
            .collect(),
        problem: None,
    };

    fx.state
        .clone()
        .update(&mut fx.cx, |s, cx| s.toggle_mode(RailMode::API, cx));
    fx.mode(RailMode::API);
    event(&mut fx, ApiEvent::Sources(Vec::new()));
    event(
        &mut fx,
        ApiEvent::Found(vec![ApiFound {
            name: "Shop API".to_string(),
            path: "api/shop".to_string(),
        }]),
    );
    fx.shot("api-empty");

    let source = ApiSource {
        id: ApiSourceId::generate(),
        name: "Shop API".to_string(),
        collection: CollectionPlace::Folder {
            path: "api/shop".to_string(),
        },
    };
    let source_id = source.id;
    event(&mut fx, ApiEvent::Sources(vec![source]));
    let mut broken = node("orders/refund.yml", "refund.yml", Some("POST"), Vec::new());
    broken.method = None;
    broken.problem = Some("Line 4: the mapping has no value.".to_string());
    event(
        &mut fx,
        ApiEvent::Tree(ApiTree {
            source: source_id,
            items: vec![
                node(
                    "orders",
                    "Orders",
                    None,
                    vec![
                        node("orders/list.yml", "List orders", Some("GET"), Vec::new()),
                        node(
                            "orders/create.yml",
                            "Create an order",
                            Some("POST"),
                            Vec::new(),
                        ),
                        node(
                            "orders/replace.yml",
                            "Replace an order",
                            Some("PUT"),
                            Vec::new(),
                        ),
                        node(
                            "orders/change.yml",
                            "Change an order",
                            Some("PATCH"),
                            Vec::new(),
                        ),
                        node(
                            "orders/delete.yml",
                            "Delete an order",
                            Some("DELETE"),
                            Vec::new(),
                        ),
                        broken,
                    ],
                ),
                node("customers", "Customers", None, Vec::new()),
                node("health.yml", "Health", Some("HEAD"), Vec::new()),
            ],
            environments: vec![
                environment(
                    "staging",
                    false,
                    vec![("token", true), ("admin_token", false)],
                ),
                environment("production", true, vec![("token", true)]),
            ],
            problem: None,
        }),
    );

    let file = ApiFile {
        source: source_id,
        path: "orders/create.yml".to_string(),
    };
    let key = api_key(&file);
    let state = fx.state.clone();
    let open_file = file.clone();
    state.update(&mut fx.cx, |s, cx| {
        s.choose_api_environment(Some("staging".to_string()), cx);
        s.toggle_api_node(Node::Environments(source_id), cx);
        s.open_api_file(open_file, cx);
    });
    fx.cx.run_until_parked();
    event(
        &mut fx,
        ApiEvent::Opened {
            file: file.clone(),
            result: Ok(OpenedFile {
                text: REQUEST.to_string(),
                revision: "1".to_string(),
            }),
        },
    );
    let variable = |name: &str, layer, secret, value: Option<&str>| VariableView {
        name: name.to_string(),
        layer,
        secret,
        value: value.map(str::to_string),
    };
    let k = key.clone();
    state.update(&mut fx.cx, |s, cx| {
        let tab = s.api_mut(cx).and_then(|api| api.tab_mut(&k)).expect("tab");
        tab.variables = vec![
            variable(
                "base_url",
                Some(Layer::Environment),
                false,
                Some("https://staging.shop.test"),
            ),
            variable("customer", None, false, None),
            variable("token", Some(Layer::Secret), true, None),
        ];
        cx.notify();
    });

    // One send, answered the way the host answers it.
    let send = |fx: &mut Fx| {
        while fx
            .host
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_ok()
        {}
        let k = key.clone();
        fx.state
            .clone()
            .update(&mut fx.cx, |s, cx| s.send_api(&k, cx));
        fx.cx.run_until_parked();
        loop {
            let said = fx
                .host
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("the send leaves");
            if let FromClient::Said {
                message: Message::Api { request, .. },
                ..
            } = said
                && let ApiRequest::Send { id, .. } = *request
            {
                return id;
            }
        }
    };
    let id = send(&mut fx);
    fx.shot("api-sending");
    event(
        &mut fx,
        ApiEvent::Done {
            id,
            result: Err(SendFailure::NeedsOrigin {
                origin: "https://staging.shop.test".to_string(),
                secrets: vec!["token".to_string()],
            }),
        },
    );
    fx.shot("api-origin");
    state.update(&mut fx.cx, |s, cx| s.close_api_dialog(cx));
    fx.cx.run_until_parked();
    fx.shot("api-origin-refused");

    let id = send(&mut fx);
    event(
        &mut fx,
        ApiEvent::Done {
            id,
            result: Ok(Box::new(Exchange {
                sent: SentView {
                    method: "POST".to_string(),
                    url: "https://staging.shop.test/v1/orders?expand=customer".to_string(),
                    headers: vec![
                        Pair::new("Accept", "application/json"),
                        Pair::new("Authorization", "Bearer \u{2022}\u{2022}\u{2022}"),
                    ],
                    body: "{\n  \"customer\": \"cus_77\"\n}".to_string(),
                },
                response: ResponseView {
                    status: 201,
                    status_text: "Created".to_string(),
                    headers: vec![
                        Pair::new("content-type", "application/json; charset=utf-8"),
                        Pair::new("location", "/v1/orders/ord_48213"),
                    ],
                    body: ANSWER.as_bytes().to_vec(),
                    size: ANSWER.len() as u64,
                    truncated: false,
                    elapsed_ms: 184,
                    redirects: Vec::new(),
                },
            })),
        },
    );
    fx.shot("api-dark");
    fx.theme(ThemeId::LIGHT);
    fx.shot("api-light");
    fx.theme(ThemeId::DARK);

    for (pane, name) in [
        (Pane::Headers, "headers"),
        (Pane::Body, "body"),
        (Pane::Auth, "auth"),
        (Pane::Docs, "docs"),
    ] {
        let k = key.clone();
        state.update(&mut fx.cx, |s, cx| s.show_api_pane(&k, pane, cx));
        fx.cx.run_until_parked();
        fx.shot(&format!("api-pane-{name}"));
    }
    // The pickers, each under its button.
    use kubiq::state::api::MenuOwner;
    for (pane, owner, x, name) in [
        (
            Pane::Body,
            MenuOwner::Example(key.clone()),
            1050.,
            "example",
        ),
        (Pane::Body, MenuOwner::Body(key.clone()), 1100., "body"),
    ] {
        let k = key.clone();
        state.update(&mut fx.cx, |s, cx| {
            s.show_api_pane(&k, pane, cx);
            s.open_api_menu(owner, (x, 150.), cx);
        });
        fx.cx.run_until_parked();
        fx.shot(&format!("api-menu-{name}"));
        state.update(&mut fx.cx, |s, cx| s.close_menu(cx));
    }
    let k = key.clone();
    state.update(&mut fx.cx, |s, cx| {
        s.show_api_raw(&k, true, cx);
        s.pick_api_example(&k, Some(0), cx);
        s.show_api_pane(&k, Pane::Body, cx);
    });
    fx.cx.run_until_parked();
    fx.shot("api-raw-example");
    let k = key.clone();
    state.update(&mut fx.cx, |s, cx| s.show_api_answer(&k, Answer::Sent, cx));
    fx.cx.run_until_parked();
    fx.shot("api-sent");
    let k = key.clone();
    state.update(&mut fx.cx, |s, cx| {
        s.show_api_answer(&k, Answer::History, cx)
    });
    let past = |at: i64, status: Option<u16>| HistoryRow {
        id: ApiHistoryId::generate(),
        at,
        environment: Some("staging".to_string()),
        example: None,
        method: "POST".to_string(),
        url: "https://staging.shop.test/v1/orders?expand=customer".to_string(),
        outcome: match status {
            Some(status) => HistoryOutcome::Answered {
                status,
                elapsed_ms: 184,
            },
            None => HistoryOutcome::Failed("The connection was refused.".to_string()),
        },
    };
    event(
        &mut fx,
        ApiEvent::History {
            file: file.clone(),
            rows: vec![
                past(1_797_000_000_000, Some(201)),
                past(1_796_999_000_000, Some(422)),
                past(1_796_998_000_000, None),
            ],
        },
    );
    fx.shot("api-history");
    let k = key.clone();
    state.update(&mut fx.cx, |s, cx| {
        s.pick_api_example(&k, None, cx);
        s.show_api_facet(&k, Facet::Yaml, cx)
    });
    fx.cx.run_until_parked();
    fx.shot("api-yaml");

    let environment = ApiFile {
        source: source_id,
        path: "environments/staging.yml".to_string(),
    };
    let open_file = environment.clone();
    state.update(&mut fx.cx, |s, cx| s.open_api_file(open_file, cx));
    fx.cx.run_until_parked();
    event(
        &mut fx,
        ApiEvent::Opened {
            file: environment,
            result: Ok(OpenedFile {
                text: ENVIRONMENT.to_string(),
                revision: "1".to_string(),
            }),
        },
    );
    fx.shot("api-environment");
}

// ---- Settings › Harnesses: the list, the add form and an entry's page ----

/// Three harnesses, one of them not installed, with default and named entries in every state.
fn seed_harnesses(fx: &mut Fx) {
    use kubiq_proto::messages::{AccountInfo, LoginStatus};
    use kubiq_proto::quota::{QuotaGauge, QuotaReading, QuotaSnapshot, QuotaSource};

    let info = |id: &str, label: &str, available: bool| AgentTypeInfo {
        id: id.to_string(),
        label: label.to_string(),
        command: id.to_string(),
        available,
        chat: true,
        acp: id.ends_with("-acp"),
        modes: Vec::new(),
        unattended_mode: None,
        keeps_sessions: true,
        quota: if matches!(id, "claude-code" | "codex" | "copilot") {
            QuotaSource::Probe
        } else {
            QuotaSource::None
        },
        shares_home: true,
        steers: false,
        device_login: id == "codex",
        native_logout: id == "claude-code" || id == "codex",
        system_prompt: Default::default(),
    };
    fx.send(Message::AgentTypes {
        agent_types: vec![
            info("claude-code", "Claude Code", true),
            info("claude-code-acp", "Claude Code (ACP)", true),
            info("codex", "Codex", true),
            info("copilot", "GitHub Copilot CLI", true),
            info("opencode", "OpenCode", true),
            info("grok", "Grok", false),
        ],
    });
    let account = |id: &str, signed: &[&str], all: &[&str]| AccountInfo {
        id: id.to_string(),
        logged_in: signed.iter().map(|it| it.to_string()).collect(),
        harnesses: all.iter().map(|it| it.to_string()).collect(),
    };
    fx.send(Message::Accounts {
        accounts: vec![
            account("client-a", &["claude-code"], &["claude-code", "codex"]),
            account("work", &["claude-code"], &["claude-code"]),
        ],
    });
    let now = Utc::now().timestamp();
    let day_ms = 86_400_000;
    let expires = |days: i64| now * 1000 + days * day_ms;
    for (harness, account, status) in [
        ("claude-code", "", LoginStatus::Unread),
        (
            "claude-code",
            "client-a",
            LoginStatus::Expired {
                expires_at_ms: expires(-2),
            },
        ),
        (
            "claude-code",
            "work",
            LoginStatus::Valid {
                expires_at_ms: expires(12),
            },
        ),
        ("codex", "", LoginStatus::Unknown),
        ("codex", "client-a", LoginStatus::Missing),
        ("copilot", "", LoginStatus::Unknown),
        ("opencode", "", LoginStatus::Unknown),
    ] {
        fx.send(Message::HarnessLoginStatus {
            agent_type: harness.to_string(),
            account: account.to_string(),
            status,
        });
    }
    for (harness, error) in [
        (
            "grok",
            "`grok --version` failed (exit status: 127): env: node: No such file or directory",
        ),
        (
            "opencode",
            "Model list not read: `opencode models` failed (exit status: 1): config is not valid JSON",
        ),
    ] {
        fx.send(Message::HarnessCatalogue {
            agent_type: harness.to_string(),
            account: None,
            models: Vec::new(),
            last_model: String::new(),
            last_thinking: String::new(),
            error: Some(error.to_string()),
        });
    }
    fx.send(Message::QuotaRead {
        account: String::new(),
        harness: "copilot".to_string(),
        snapshot: Some(QuotaSnapshot {
            account: String::new(),
            harness: "copilot".to_string(),
            plan: None,
            email: None,
            gauges: vec![QuotaGauge {
                label: "Premium interactions".to_string(),
                reading: QuotaReading::Count {
                    used: 75,
                    limit: Some(300),
                },
                resets_at: Some(now + 9 * 86_400),
                window_secs: None,
                detail: None,
            }],
            as_of: now - 60,
        }),
        error: None,
    });
    let gauge = |label: &str, used_pct: u8, hours: i64, window: u64| QuotaGauge {
        label: label.to_string(),
        reading: QuotaReading::Window { used_pct },
        resets_at: Some(now + hours * 3600),
        window_secs: Some(window),
        detail: None,
    };
    for (harness, account, plan) in [("claude-code", "work", "max"), ("codex", "", "plus")] {
        fx.send(Message::QuotaRead {
            account: account.to_string(),
            harness: harness.to_string(),
            snapshot: Some(QuotaSnapshot {
                account: account.to_string(),
                harness: harness.to_string(),
                plan: Some(plan.to_string()),
                email: (harness == "codex").then(|| "dev@example.com".to_string()),
                gauges: vec![
                    gauge("5 hours", 42, 3, 18_000),
                    gauge("Week", 81, 60, 604_800),
                ],
                as_of: now - 240,
            }),
            error: None,
        });
    }
}

fn harness_scenes(fx: &mut Fx, tag: &str) {
    fx.mode(RailMode::CONTROL);
    fx.shot(&format!("{tag}-dashboard-limits"));
    fx.mode(RailMode::EXPLORER);

    use kubiq::state::settings::{HarnessTab, SettingsSection};

    update(fx, |s, _, cx| {
        s.toggle_settings(cx);
        s.set_settings_nav(SettingsSection(kubiq::ext::ids::HARNESSES), cx);
        s.set_harness_tab(HarnessTab::Configured, cx);
        s.toggle_harness_hidden("opencode".to_string(), String::new(), cx);
    });
    fx.shot(&format!("{tag}-harnesses"));

    // "Unload after" stands under the list.
    for _ in 0..4 {
        scroll(fx, -400.);
    }
    fx.shot(&format!("{tag}-harnesses-idle"));
    scroll(fx, 4000.);

    update(fx, |s, _, cx| {
        s.ask_row_delete("app-settings-harness-signout-codex-".to_string(), cx)
    });
    fx.shot(&format!("{tag}-harnesses-sign-out"));

    update(fx, |s, window, cx| {
        s.keep_row(cx);
        s.open_harness_add(window, cx);
        s.pick_login_harness("claude-code".to_string(), window, cx);
        s.login_account_input
            .update(cx, |field, cx| field.set_value("client-b", window, cx));
    });
    fx.shot(&format!("{tag}-harnesses-add-named"));
    update(fx, |s, window, cx| {
        s.pick_login_harness("grok".to_string(), window, cx)
    });
    fx.shot(&format!("{tag}-harnesses-add-default"));
    update(fx, |s, window, cx| {
        s.close_harness_login(cx);
        s.open_harness_entry("codex".to_string(), "client-a".to_string(), window, cx);
    });
    fx.shot(&format!("{tag}-harnesses-edit-named"));
    update(fx, |s, window, cx| {
        s.open_harness_entry("claude-code".to_string(), String::new(), window, cx);
    });
    fx.shot(&format!("{tag}-harnesses-edit-default"));
    update(fx, |s, window, cx| {
        s.close_harness_login(cx);
        s.close_settings(cx);
        s.open_new_agent(Default::default(), window, cx);
        s.set_new_agent_tab(NewAgentTab::Harness, window, cx);
        s.toggle_new_agent_list(OpenList::Target, window, cx);
    });
    fx.shot(&format!("{tag}-harnesses-new-agent"));
    update(fx, |s, window, cx| {
        let target = Target::Harness {
            agent_type: "opencode".to_string(),
            account: None,
        };
        s.pick_new_agent_target(target, window, cx);
    });
    fx.send(Message::HarnessCatalogue {
        agent_type: "opencode".to_string(),
        account: None,
        models: Vec::new(),
        last_model: String::new(),
        last_thinking: String::new(),
        error: Some("Model list not read: `opencode models` failed (exit status: 1): config is not valid JSON".to_string()),
    });
    fx.shot(&format!("{tag}-harnesses-new-agent-error"));
    // The next pass starts from the same state.
    update(fx, |s, _, cx| {
        s.close_new_agent(cx);
        s.toggle_harness_hidden("opencode".to_string(), String::new(), cx);
    });

    // Copilot's plan and the harnesses that cannot be read, on a list short enough to show them.
    let mut all = Vec::new();
    update(fx, |s, _, cx| {
        all = s.workbench.agent_types.clone();
        s.workbench
            .agent_types
            .retain(|it| matches!(it.id.as_str(), "copilot" | "opencode" | "grok"));
        for it in &mut s.workbench.agent_types {
            it.available = true;
        }
        s.toggle_settings(cx);
    });
    fx.shot(&format!("{tag}-harnesses-errors"));
    update(fx, |s, _, cx| {
        s.close_settings(cx);
        s.workbench.agent_types = all;
    });
}

#[test]
#[ignore]
fn harnesses_capture() {
    for (w, h, size) in [(W, H, "wide"), (1024., 640., "small")] {
        let mut fx = open_sized(w, h);
        seed_harnesses(&mut fx);
        for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
            fx.theme(theme);
            harness_scenes(&mut fx, &format!("{size}-{tag}"));
        }
    }
}

fn kubiq_definition() -> kubiq_proto::messages::AgentDefinition {
    kubiq_proto::messages::AgentDefinition {
        id: kubiq_proto::messages::KUBIQ_DEFINITION.to_string(),
        description: Some("Coordinates the agents of every open project.".to_string()),
        agent_type: "claude-code".to_string(),
        account: None,
        model: None,
        mode: None,
        thinking: None,
        max_subagents: None,
        prompt: Some("You are the Kubiq agent. Be brief.".to_string()),
        mcps: vec!["kubiq-agents".to_string(), "kubiq-projects".to_string()],
        skills: Vec::new(),
        mission_assistant: None,
        tags: Vec::new(),
        disabled: false,
        project: None,
        grants: Vec::new(),
        policies: Vec::new(),
        local: None,
        may_create_workspace: false,
        reach: kubiq_proto::messages::AgentReach::Kubiq,
        delegates: Vec::new(),
        token_budget: None,
        override_system_prompt: false,
    }
}

/// The Kubiq agent in its side panel (`D345`) and on its settings page, first in the explorer of a project, and over every project
/// in All Teams and All Agents (`D342`), with its menu and its row in the New Agent dialog.
#[test]
#[ignore]
fn kubiq_agent_capture() {
    let mut fx = open();
    seed(&mut fx);
    seed_dashboard(&mut fx);
    fx.theme(ThemeId::DARK);
    fx.mode(RailMode::AGENTS);
    fx.shot("kubiq-agent-explorer-start");
    update(&mut fx, |s, _, cx| s.show_kubiq_agent(cx));

    let mut project = snapshot();
    project.record.id = ProjectId::generate();
    project.record.name = "Kubiq".to_string();
    project.record.system = true;
    let system = project.record.id;
    fx.send(Message::ProjectAdded { project });
    let answer = || Message::KubiqAgent {
        project_id: Some(system),
        error: None,
    };
    fx.send(answer());
    fx.shot("kubiq-agent-panel-start");

    update(&mut fx, |s, _, cx| s.start_kubiq_agent(cx));
    let mut found = None;
    let state = fx.state.clone();
    state.read_with(&fx.cx, |s, cx| {
        let work = s.work(cx).expect("seeded");
        found = Some((work.sessions[0].clone(), work.agents[0].clone()));
    });
    let (mut session, mut agent) = found.expect("seeded");
    session.id = SessionId::generate();
    agent.id = AgentId::generate();
    agent.session = session.id;
    agent.parent = None;
    agent.name = "Kubiq".to_string();
    agent.title = None;
    agent.definition = Some(kubiq_proto::messages::KUBIQ_DEFINITION.to_string());
    fx.send(Message::ConversationStarted {
        project_id: system,
        agent: Box::new(agent),
        session,
        accepts_input: true,
    });
    fx.send(answer());
    fx.shot("kubiq-agent-panel");
    fx.mode(RailMode::IDE);
    update(&mut fx, |s, _, cx| s.show_kubiq_agent(cx));
    fx.shot("kubiq-agent-panel-ide");

    for (mode, name) in [
        (RailMode::AGENTS, "explorer"),
        (RailMode::TEAMS_ALL, "all-teams"),
        (RailMode::AGENTS_ALL, "all-agents"),
    ] {
        fx.mode(mode);
        fx.shot(&format!("kubiq-agent-{name}"));
    }
    fx.mode(RailMode::CONTROL);
    update(&mut fx, |s, window, cx| {
        s.open_new_agent(Default::default(), window, cx);
        s.toggle_new_agent_list(kubiq::state::new_agent::OpenList::Project, window, cx);
    });
    fx.shot("kubiq-agent-new-agent");

    update(&mut fx, |s, _, cx| {
        s.close_new_agent(cx);
        s.open_kubiq_settings(cx);
    });
    fx.send(Message::AgentDefinitions {
        definitions: vec![kubiq_definition()],
    });
    fx.shot("kubiq-agent-settings");
    update(&mut fx, |s, _, cx| s.detail_ask_delete(cx));
    fx.shot("kubiq-agent-settings-reset");
}
