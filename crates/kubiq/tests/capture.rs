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
//! To photograph another state: send the host messages that build it in `seed`, switch with
//! `Fx::mode`, and call `Fx::shot` and `crop` (crop rectangles are in logical pixels).

use std::sync::Arc;

use chrono::Utc;
use gpui::{AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, px, size};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::{RailMode, WindowRegistry};
use kubiq::theme::ThemeId;
use kubiq_proto::bus::{self, To};
use kubiq_proto::files::{DirEntry, DirListing, EntryKind};
use kubiq_proto::git::{
    GitCommit, GitCounts, GitEntry, GitHead, GitNested, GitPathChange, GitRef, GitRefKind, GitWho,
    RepoOverview,
};
use kubiq_proto::ids::{ProjectId, SessionId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};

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
            created_at: Utc::now(),
            last_opened_at: None,
            search_excludes: Vec::new(),
            index: None,
            mission_term: None,
            tools: Vec::new(),
            managed_repos: vec!["vendor/gpui-terminal".to_string()],
            lanes: Vec::new(),
            runs_on: None,
            initials: String::new(),
            definitions_use_global: true,
            definitions_allowed: Vec::new(),
            harness_agents: Default::default(),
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

fn commit(short: &str, summary: &str, parent: Option<&str>, refs: Vec<String>) -> GitCommit {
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
        .open_window(size(px(W), px(H)), move |window, cx| {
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
                vec!["main".into()],
            ),
            commit(
                "4c8b221",
                "Add the session store",
                Some("1aa5c62"),
                Vec::new(),
            ),
            commit("1aa5c62", "Cut 0.3.0", None, vec!["v0.3.0".into()]),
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

        fx.mode(RailMode::AGENTS);
        let img = fx.shot(&format!("{tag}-agents"));
        crop(&img, &format!("{tag}-agents-sidebar"), 0, 0, 420, 700);
    }
}
