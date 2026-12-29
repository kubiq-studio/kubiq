//! Switching rail modes restores that mode's arrangement.
//!
//! Each mode keeps its own record of which regions were on screen and its own dock blob. Coming
//! back to a mode must put the side panels back where they were, whatever non-IDE mode the window
//! sat in meanwhile. That is hiding-not-removing: a non-IDE mode leaves the IDE's explorer — and
//! any chat tab that has claimed the right region — in the tree, shut, and returning to IDE opens
//! them again. A project with nothing attached has no chat panel to hide: the IDE mints none, so
//! the explorer is the side panel this fixture has.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use gpui_component::dock::InsertTarget;
use kubiq::app::{AppState, BusHub};
use kubiq::ext::SlotId;
use kubiq::ext::panel;
use kubiq::state::RailMode;
use kubiq::state::WindowRegistry;
use kubiq::state::dock::{PanelKind, Region};
use kubiq::state::editor::ViewLayout;
use kubiq::state::prefs;
use kubiq::ui::dock::WorkbenchPanel;
use kubiq::ui::dock::placement_of;
use kubiq_proto::bus;
use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot, Scope};

/// A window on one project, with a bus nobody answers on. Mirrors `panel_reentrancy`'s fixture.
struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    project: ProjectId,
    host: bus::HostEnd,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        Self::start(true, cx)
    }

    /// A window pointed at nothing — the state Kubiq opens in before a project is picked, and the
    /// one the log console, help and the rail are all usable in.
    fn open_without_project(cx: &mut TestAppContext) -> Self {
        Self::start(false, cx)
    }

    fn start(pointed: bool, cx: &mut TestAppContext) -> Self {
        register_panels();
        let snapshot = a_project();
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
        let pointed_at = pointed.then_some(project);
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(pointed_at, 'A', window, cx));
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
            project,
            host,
        }
    }

    /// Do something to the state that needs a window — every gesture the titlebar makes does.
    fn gesture(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>),
    ) {
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| act(state, window, cx));
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    /// A click on one of the titlebar's region switches.
    fn toggle_region(&self, region: Region, cx: &mut TestAppContext) {
        self.gesture(cx, |state, window, cx| {
            state.toggle_region(region, window, cx)
        });
    }

    fn reveal_console(&self, cx: &mut TestAppContext) {
        self.gesture(cx, |state, window, cx| state.reveal_console(window, cx));
    }

    fn reveal_search(&self, cx: &mut TestAppContext) {
        self.gesture(cx, |state, window, cx| state.reveal_search(window, cx));
    }

    fn reveal_help(&self, cx: &mut TestAppContext) {
        self.gesture(cx, |state, window, cx| state.reveal_help(window, cx));
    }

    /// Drag the one panel a region holds into the tab group another region already has — the
    /// mouse gesture, made through the same tree edit the drop performs.
    fn drag_panel(&self, from: Region, to: Region, cx: &mut TestAppContext) {
        self.gesture(cx, move |state, window, cx| {
            state.dock().clone().update(cx, |dock, cx| {
                let panel = dock
                    .layout(placement_of(from))
                    .and_then(|tree| tree.panels().next())
                    .expect("the region dragged from holds a panel");
                let node = dock
                    .layout(placement_of(to))
                    .and_then(|tree| {
                        let target = tree.panels().next()?;
                        tree.find_panel_node(target)
                    })
                    .expect("the region dropped into has a group to join");
                dock.move_panel(
                    panel,
                    InsertTarget::Tabs {
                        node,
                        ix: None,
                        activate: true,
                    },
                    window,
                    cx,
                );
            });
        });
    }

    /// Put a second project in this window's hands, the way `clipboard`'s fixture does.
    fn also_holding(&self, cx: &mut TestAppContext) -> ProjectId {
        let snapshot = a_project();
        let id = snapshot.record.id;
        cx.update(|cx| {
            cx.global_mut::<WindowRegistry>().apply(snapshot);
        });
        self.gesture(cx, move |state, _, cx| state.take_project(id, cx));
        id
    }

    /// Point the window at a project it already holds.
    fn activate(&self, project: ProjectId, cx: &mut TestAppContext) {
        self.gesture(cx, move |state, _, cx| state.activate_project(project, cx));
    }

    /// Every leaf panel in the tree, by permanent name.
    fn panels(&self, cx: &mut TestAppContext) -> Vec<String> {
        names(&self.dump(cx))
    }

    /// The chat tabs the project on screen holds, by id — `OpenProject::chats`, which is a tab's
    /// own source of truth and the thing a mode switch must not edit.
    fn chat_tabs(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.state.read_with(cx, |state, cx| {
            state
                .open_project(cx)
                .map(|open| open.chats.iter().map(|tab| tab.id.to_string()).collect())
                .unwrap_or_default()
        })
    }

    fn holds(&self, name: &str, cx: &mut TestAppContext) -> bool {
        self.panels(cx).iter().any(|leaf| leaf == name)
    }

    /// Say something to every window, the way the host does.
    fn deliver(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(bus::To::Everyone, message);
        cx.run_until_parked();
    }

    fn switch_to(&self, mode: RailMode, cx: &mut TestAppContext) {
        let state = self.state.clone();
        state.update(cx, |state, cx| state.set_rail_mode(mode, cx));
        cx.run_until_parked();
    }

    /// Open an edition's panel, the way its own gesture does.
    fn open_ext(&self, key: &str, cx: &mut TestAppContext) {
        let key = key.to_string();
        self.gesture(cx, move |state, _, cx| state.open_ext_panel(key, cx));
    }

    /// Whether the user can see a panel of this kind.
    fn sees(&self, kind: &PanelKind, cx: &mut TestAppContext) -> bool {
        self.state
            .read_with(cx, |state, cx| state.kind_on_screen(kind, cx))
    }

    /// The panel of one kind, where the tree holds it.
    fn panel(&self, kind: &PanelKind, cx: &mut TestAppContext) -> Option<Entity<WorkbenchPanel>> {
        self.state.read_with(cx, |state, cx| {
            let dock = state.dock().read(cx);
            [Region::Centre, Region::Left, Region::Right, Region::Bottom]
                .into_iter()
                .filter_map(|region| dock.layout(placement_of(region)))
                .flat_map(|tree| tree.panels())
                .filter_map(|id| dock.panel(id)?.view().downcast::<WorkbenchPanel>().ok())
                .find(|panel| panel.read(cx).kind() == kind)
        })
    }

    /// Click a tab: its group displays it.
    fn click_tab(&self, kind: &PanelKind, cx: &mut TestAppContext) {
        let id = self
            .panel(kind, cx)
            .expect("the tab is in the tree")
            .entity_id();
        self.gesture(cx, move |state, window, cx| {
            state.dock().clone().update(cx, |dock, cx| {
                dock.select_panel(id.into(), window, cx);
            });
        });
    }

    /// Click a tab's close.
    fn close_tab(&self, kind: &PanelKind, cx: &mut TestAppContext) {
        let panel = self.panel(kind, cx).expect("the tab is in the tree");
        self.window
            .update(cx, |_, window, cx| {
                kubiq::ui::dock::close_panel(&panel, window, cx);
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    /// The layout of one mode in the last preferences the window wrote since the last call.
    fn saved(&self, mode: RailMode) -> Option<prefs::ModeLayout> {
        let mut last = None;
        while let Ok(event) = self.host.recv_timeout(std::time::Duration::from_millis(50)) {
            if let bus::FromClient::Said {
                message:
                    Message::SetPreferences {
                        scope: Scope::Project(_),
                        value,
                    },
                ..
            } = event
            {
                last = prefs::decode::<prefs::ViewPrefs>(&value);
            }
        }
        last?.modes.get(&mode.layout_slot()).cloned()
    }

    /// A file open in the centre with its text in an editor.
    fn open_text(&self, path: &str, cx: &mut TestAppContext) {
        self.open_file(path, cx);
        let bytes = b"one\ntwo\nthree\n".to_vec();
        let project = self.state.read_with(cx, |state, cx| state.project(cx));
        self.deliver(
            Message::ProjectFileContents {
                project_id: project.expect("a project is on screen"),
                rel_path: path.to_string(),
                contents: kubiq_proto::files::FileContents {
                    len: bytes.len() as u64,
                    version: Some(kubiq_proto::files::FileVersion {
                        len: bytes.len() as u64,
                        modified: None,
                    }),
                    bytes,
                    truncated: false,
                    is_binary: false,
                },
            },
            cx,
        );
    }

    /// A browser tab in the centre. The test window has no native handle, so it has no webview.
    fn open_page(&self, url: &str, cx: &mut TestAppContext) -> PanelKind {
        let mut key = None;
        self.gesture(cx, |state, _, cx| key = state.open_browser(url, true, cx));
        PanelKind::Browser(key.expect("a tab opened"))
    }

    /// An agent opens a page in a new tab of a project.
    fn agent_opens_page(&self, project: ProjectId, url: &str, cx: &mut TestAppContext) {
        self.deliver(
            Message::BrowserCommand {
                project_id: project,
                req_id: kubiq_proto::ids::BrowserReqId::generate(),
                cmd: kubiq_proto::browser::BrowserCmd::Open {
                    url: url.to_string(),
                    new_tab: true,
                },
                space: None,
            },
            cx,
        );
    }

    /// A space sends a command, with the tabs that it may use. The answer of the window comes back.
    fn space_says(
        &self,
        cmd: kubiq_proto::browser::BrowserCmd,
        tabs: &[&str],
        cx: &mut TestAppContext,
    ) -> Result<serde_json::Value, String> {
        let req_id = kubiq_proto::ids::BrowserReqId::generate();
        let space = kubiq_proto::browser::SpaceReach {
            name: "Board".to_string(),
            tabs: tabs.iter().map(|tab| tab.to_string()).collect(),
            sites: vec!["https://a.test".to_string()],
        };
        self.deliver(
            Message::BrowserCommand {
                project_id: self.project,
                req_id,
                cmd,
                space: Some(Box::new(space)),
            },
            cx,
        );
        while let Ok(event) = self
            .host
            .recv_timeout(std::time::Duration::from_millis(500))
        {
            if let bus::FromClient::Said {
                message:
                    Message::BrowserReply {
                        req_id: of, result, ..
                    },
                ..
            } = event
                && of == req_id
            {
                return result.map(|text| serde_json::from_str(&text).expect("JSON"));
            }
        }
        panic!("the window gave no answer");
    }

    /// Long enough for a full screen state to count as settled.
    fn settle_screen(&self, cx: &mut TestAppContext) {
        for _ in 0..8 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(250));
            cx.run_until_parked();
        }
    }

    fn present(&self, key: &str, cx: &mut TestAppContext) {
        self.gesture(cx, |state, window, cx| {
            state.toggle_presentation(key, window, cx)
        });
    }

    fn presented(&self, cx: &mut TestAppContext) -> Option<String> {
        self.state
            .read_with(cx, |state, _| state.presented().map(str::to_string))
    }

    fn full_screen(&self, cx: &mut TestAppContext) -> bool {
        self.window
            .update(cx, |_, window, _| window.is_fullscreen())
            .expect("the window is open")
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window.into(), keys);
        cx.run_until_parked();
    }

    /// The panel that has the keyboard.
    fn keyboard(&self, cx: &mut TestAppContext) -> Option<PanelKind> {
        self.window
            .update(cx, |_, window, cx| {
                let focused = window.focused(cx)?;
                let dock = self.state.read(cx).dock().read(cx);
                [Region::Centre, Region::Left, Region::Right, Region::Bottom]
                    .into_iter()
                    .filter_map(|region| dock.layout(placement_of(region)))
                    .flat_map(|tree| tree.panels())
                    .filter_map(|id| dock.panel(id)?.view().downcast::<WorkbenchPanel>().ok())
                    .map(|panel| panel.read(cx))
                    .find(|panel| {
                        gpui::Focusable::focus_handle(*panel, cx).contains(&focused, window)
                    })
                    .map(|panel| panel.kind().clone())
            })
            .expect("the window is open")
    }

    fn mode(&self, cx: &mut TestAppContext) -> RailMode {
        self.state
            .read_with(cx, |state, _| state.workbench.rail_mode)
    }

    fn regions_open(&self, cx: &mut TestAppContext) -> (bool, bool, bool) {
        self.state.read_with(cx, |state, cx| state.regions_open(cx))
    }

    /// The full dump of the window's arrangement, as `remember_view` would write it.
    fn dump(&self, cx: &mut TestAppContext) -> String {
        self.state.read_with(cx, |state, cx| {
            serde_json::to_string(&state.dock().read(cx).dump(cx)).unwrap_or_default()
        })
    }

    /// The gesture that opens a file in the centre, and the frame that puts its panel in the dock —
    /// mirrors `panel_reentrancy`'s fixture.
    fn open_file(&self, path: &str, cx: &mut TestAppContext) {
        let path = path.to_string();
        self.state
            .update(cx, |state, cx| state.select_file(path, cx));
        cx.run_until_parked();
    }

    /// Which tab the editor says is active, for the project on screen.
    fn active_file(&self, cx: &mut TestAppContext) -> Option<String> {
        self.state.read_with(cx, |state, cx| {
            state
                .editor(cx)
                .and_then(|editor| editor.active_file())
                .map(|file| file.key())
        })
    }

    /// The layout a given open file's viewer is currently in.
    fn file_layout(&self, key: &str, cx: &mut TestAppContext) -> Option<ViewLayout> {
        self.state
            .read_with(cx, |state, cx| state.file(key, cx).map(|file| file.layout))
    }

    /// Put a file's viewer into a layout, the way its toggle does.
    fn set_layout(&self, key: &str, layout: ViewLayout, cx: &mut TestAppContext) {
        let key = key.to_string();
        self.gesture(cx, move |state, _, cx| {
            state.set_view_layout(&key, layout, cx)
        });
    }
}

/// An edition's two panels, one per home: the centre and the bottom dock. Once per process,
/// before any window resolves the registry.
fn register_panels() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut reg = panel::base_registry();
        for (id, home) in [
            (CENTRE_EXT, Region::Centre),
            (BOTTOM_EXT, Region::Bottom),
            (COUNTED_EXT, Region::Centre),
        ] {
            panel::register(
                &mut reg,
                panel::ExtPanelSpec {
                    id: SlotId(id),
                    title: |_, key, _| key.to_string().into(),
                    render: |_, _, _, _| gpui::IntoElement::into_any_element(gpui::div()),
                    closed: (id == COUNTED_EXT).then_some(|_, _, _| {
                        CLOSED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }),
                    home,
                },
            );
        }
        panel::install(reg);
    });
}

const CENTRE_EXT: &str = "test.centre";
const BOTTOM_EXT: &str = "test.bottom";
/// The panel that counts how often its spec was told of a close. One test uses it.
const COUNTED_EXT: &str = "test.counted";
static CLOSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn ext(key: &str) -> PanelKind {
    PanelKind::Extension(key.to_string())
}

fn a_project() -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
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
            workspaces: Vec::new(),
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}

/// Every leaf panel's permanent name, in the order it appears in a dump.
fn names(blob: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect_names(&serde_json::from_str(blob).unwrap_or_default(), &mut out);
    out
}

fn collect_names(value: &serde_json::Value, into: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(name) = map.get("panel_name").and_then(|n| n.as_str()) {
                into.push(name.to_string());
            }
            for child in map.values() {
                collect_names(child, into);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_names(item, into);
            }
        }
        _ => {}
    }
}

/// Leaving IDE for another mode hides its side panels — they stay in the tree, shut — and coming
/// back restores whatever regions IDE was left with. That is the invariant behind the restore, and
/// it must hold for any non-IDE mode: a project mode (Tasks) and a non-project one (Control) both
/// hide, neither removes.
///
/// **The round trip has to have something to lose, or it is satisfied by a restore that restores
/// nothing** (`G223`). The IDE's own left region is open from the start — the explorer is how the
/// files are reached and is never closable (P4) — and the console is revealed into the bottom
/// here so two of the three regions, and a panel that is the window's rather than the mode's, are
/// on the line. The console is swept on the way out (`D156`) and comes back only because the IDE's
/// blob named it, which is the contract this fixture is worth testing at all.
#[gpui::test]
fn returning_from_any_non_ide_mode_restores_the_side_panels(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    assert_eq!(
        fixture.mode(cx),
        RailMode::EXPLORER,
        "a new project opens on the Explorer lens"
    );
    assert_eq!(
        fixture.regions_open(cx),
        (true, false, false),
        "a first visit to the IDE with no blob opens the explorer's left region (P4)"
    );
    assert!(
        fixture.holds("kubiq.explorer", cx),
        "and puts the explorer in it: {:?}",
        fixture.panels(cx)
    );

    fixture.reveal_console(cx);
    assert_eq!(
        fixture.regions_open(cx),
        (true, true, false),
        "the console's reveal is what opens the bottom"
    );

    for mode in [RailMode::TASKS, RailMode::CONTROL] {
        // Leave IDE: the side panels go, but nothing is removed from the arrangement.
        let before = fixture.dump(cx);
        let regions_before = fixture.regions_open(cx);
        assert_eq!(
            regions_before,
            (true, true, false),
            "the IDE is left with two regions on screen, so the round trip has something to lose"
        );
        fixture.switch_to(mode, cx);
        assert_eq!(fixture.mode(cx), mode);
        let in_non_ide = names(&fixture.dump(cx));
        assert!(
            in_non_ide.contains(&"kubiq.explorer".to_string()),
            "{mode:?} hides the side panels in place, it does not remove them: {in_non_ide:?}"
        );
        assert!(
            !in_non_ide.contains(&"kubiq.chat".to_string()),
            "an agent panel attached to nothing is never in the tree: {in_non_ide:?}"
        );
        assert!(
            !in_non_ide.contains(&"kubiq.logs".to_string()),
            "the console is the window's furniture and does not follow the switch into {mode:?} \
             (D156): {in_non_ide:?}"
        );

        // Back to IDE: the arrangement is restored whole, side panels and the three regions.
        fixture.switch_to(RailMode::IDE, cx);
        assert_eq!(fixture.mode(cx), RailMode::IDE);
        let after = fixture.dump(cx);
        assert_eq!(
            names(&after),
            names(&before),
            "coming back from {mode:?} restores the arrangement left behind — the console \
             included, because the IDE's own blob named it"
        );
        assert_eq!(
            fixture.regions_open(cx),
            regions_before,
            "coming back from {mode:?} restores the regions IDE was left with"
        );
        assert_eq!(
            fixture.state.read_with(cx, |state, cx| state.project(cx)),
            Some(fixture.project),
            "the window is still pointed at the project it opened on"
        );
    }
}

/// **Search and the log are asked for, never inherited** (`D156`). Both are opened by a gesture,
/// for one project on one screen; a panel that followed the switch would be one the next thing the
/// dock says writes down as the mode being entered. The mode they were open in named them in its
/// own blob, and that restore is the only way either comes back.
#[gpui::test]
fn search_and_the_log_do_not_follow_a_mode_switch(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.reveal_search(cx);
    fixture.reveal_console(cx);
    assert!(fixture.holds("kubiq.search", cx));
    assert!(fixture.holds("kubiq.logs", cx));

    fixture.switch_to(RailMode::TASKS, cx);
    let in_tasks = fixture.panels(cx);
    assert!(
        !in_tasks.contains(&"kubiq.search".to_string()),
        "search does not follow the mode switch: {in_tasks:?}"
    );
    assert!(
        !in_tasks.contains(&"kubiq.logs".to_string()),
        "neither does the log: {in_tasks:?}"
    );

    // And the blob the IDE was left in is what brings them both back.
    fixture.switch_to(RailMode::IDE, cx);
    let home = fixture.panels(cx);
    assert!(
        home.contains(&"kubiq.search".to_string()),
        "the IDE's own blob named search, so returning restores it: {home:?}"
    );
    assert!(
        home.contains(&"kubiq.logs".to_string()),
        "and the log with it: {home:?}"
    );
}

/// Help is the one piece of window furniture that travels, and only in follow mode — the panel
/// whose whole contract is to keep up with where the reader is standing (`D156`). With follow off
/// it is swept like search and the log.
///
/// **Asserted on the regions, not on the leaf names** (`G223`). A panel is in the tree whether or
/// not anything draws it, so `holds` passes for help that followed the switch into a region the
/// incoming arrangement has shut — which is help off screen, and is what follow mode is for. The
/// knowledge base is the mode this goes through because its right region is shut both times: on
/// the first visit by its defaults, and on the second by the blob the first left behind.
#[gpui::test]
fn help_follows_a_mode_switch_only_when_it_is_asked_to(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);

    // Follow off, which is how the panel opens.
    fixture.reveal_help(cx);
    assert!(fixture.holds("kubiq.help", cx));
    assert!(
        fixture.regions_open(cx).2,
        "revealing help is what opens the right region"
    );

    fixture.switch_to(RailMode::KB, cx);
    assert!(
        !fixture.holds("kubiq.help", cx),
        "with follow off, help is the mode's and stays behind: {:?}",
        fixture.panels(cx)
    );
    assert!(
        !fixture.regions_open(cx).2,
        "the knowledge base wears its own right region, which is shut"
    );

    // Follow on, and the same switch carries it — on screen, which is the whole of the contract.
    fixture.switch_to(RailMode::IDE, cx);
    fixture.reveal_help(cx);
    fixture
        .state
        .update(cx, |state, cx| state.toggle_help_follow(cx));
    cx.run_until_parked();
    assert!(fixture.holds("kubiq.help", cx));
    assert!(fixture.regions_open(cx).2);

    fixture.switch_to(RailMode::KB, cx);
    assert!(
        fixture.holds("kubiq.help", cx),
        "following the reader is what follow mode means: {:?}",
        fixture.panels(cx)
    );
    assert!(
        fixture.regions_open(cx).2,
        "and following means on screen: the knowledge base's own blob has this region shut, so \
         help carried into it as a leftover would be in the tree and invisible: {:?}",
        fixture.panels(cx)
    );
}

/// **A window pointed at no project sweeps nothing** (`D156`). The sweep's whole justification is
/// that the mode being left named its furniture in its own blob and the restore puts it back —
/// and with no project there is no blob, nothing is written down, and nothing is restored. The
/// rail still draws every mode and the log console is still usable, so a switch that took the
/// console away would take it away for good.
#[gpui::test]
fn a_projectless_window_keeps_its_furniture_across_a_mode_switch(cx: &mut TestAppContext) {
    let fixture = Fixture::open_without_project(cx);
    assert_eq!(
        fixture.state.read_with(cx, |state, cx| state.project(cx)),
        None,
        "this window is pointed at nothing"
    );

    fixture.reveal_console(cx);
    fixture.reveal_help(cx);
    assert!(fixture.holds("kubiq.logs", cx));
    assert!(fixture.holds("kubiq.help", cx));
    let (_, bottom, right) = fixture.regions_open(cx);
    assert!(bottom && right, "both were revealed onto their own edges");

    for mode in [RailMode::CONTROL, RailMode::SINK, RailMode::IDE] {
        fixture.switch_to(mode, cx);
        assert!(
            fixture.holds("kubiq.logs", cx),
            "the console survives the switch into {mode:?}, because nothing could put it back: \
             {:?}",
            fixture.panels(cx)
        );
        assert!(
            fixture.holds("kubiq.help", cx),
            "and so does help, follow mode or not: {:?}",
            fixture.panels(cx)
        );
        assert_eq!(
            (fixture.regions_open(cx).1, fixture.regions_open(cx).2),
            (true, true),
            "and both stay on screen in {mode:?}"
        );
    }
}

/// **A chat tab is placed by the user, never by a mode switch** (`D156`) — the rule search and the
/// log answer to, one kind along. A conversation is drawn in every mode about a project, so a tab
/// open in the IDE is a leftover in Git; adding it there would put a chat beside the changes panel
/// that nobody opened, and the dock's own `LayoutChanged` would write it into Git's blob.
///
/// The IDE's own blob is what brings it back, and the panel is kept for exactly that: a chat id is
/// minted fresh every process, so a tab whose panel this window has dropped can never be rebuilt
/// from a saved leaf.
#[gpui::test]
fn a_mode_switch_places_no_chat_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    // Git has to have a blob of its own, or the switch keeps the tree rather than restoring one
    // and there is no leftover loop to get wrong.
    fixture.switch_to(RailMode::GIT, cx);
    fixture.switch_to(RailMode::IDE, cx);

    // The user's own click on the right switch is what opens a chat tab there.
    fixture.toggle_region(Region::Right, cx);
    assert!(
        fixture.holds("kubiq.chat", cx),
        "the switch opens the right region onto a fresh chat tab: {:?}",
        fixture.panels(cx)
    );

    fixture.switch_to(RailMode::GIT, cx);
    let in_git = fixture.panels(cx);
    assert!(
        !in_git.contains(&"kubiq.chat".to_string()),
        "the chat the user opened in the IDE is not placed in Git: {in_git:?}"
    );
    assert!(
        in_git.contains(&"kubiq.git.changes".to_string()),
        "Git's own right-hand panel is what is there instead: {in_git:?}"
    );

    fixture.switch_to(RailMode::IDE, cx);
    assert!(
        fixture.holds("kubiq.chat", cx),
        "and the IDE's blob is what brings it back where the user left it: {:?}",
        fixture.panels(cx)
    );
    assert!(
        fixture.regions_open(cx).2,
        "in the region the IDE was left with on screen"
    );
}

/// A mission panel is the chat tab's rule one kind along (`T-256`).
///
/// Both its shapes are opened by a gesture and both are `Free`, so one left open in one mode was a
/// leftover in every other — and the leftover loop was adding it to the incoming mode's right or
/// centre group, where `dock::add` makes it the displayed tab and covers whatever the user had
/// left there. The mode that was arranged to hold it names it in its own blob, and that is the
/// only way it comes back.
#[gpui::test]
fn a_mode_switch_places_no_mission_panel(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    // Git has to have a blob of its own, or the switch keeps the tree rather than restoring one
    // and there is no leftover loop to get wrong.
    fixture.switch_to(RailMode::GIT, cx);
    fixture.switch_to(RailMode::IDE, cx);

    // The user's own gesture, in the IDE: the side panel on the right, the full view in the centre.
    let task = TaskId::generate();
    let state = fixture.state.clone();
    state.update(cx, |state, cx| {
        state.open_mission_panel(task, cx);
        state.open_mission_tab(task, cx);
    });
    cx.run_until_parked();
    assert!(
        fixture.holds("kubiq.mission", cx) && fixture.holds("kubiq.mission.view", cx),
        "both shapes are on screen where they were asked for: {:?}",
        fixture.panels(cx)
    );

    fixture.switch_to(RailMode::GIT, cx);
    let in_git = fixture.panels(cx);
    assert!(
        !in_git.contains(&"kubiq.mission".to_string())
            && !in_git.contains(&"kubiq.mission.view".to_string()),
        "the mission the user opened in the IDE is not placed in Git: {in_git:?}"
    );
    assert!(
        in_git.contains(&"kubiq.git.changes".to_string()),
        "Git's own right-hand panel is what is there instead: {in_git:?}"
    );

    fixture.switch_to(RailMode::IDE, cx);
    assert!(
        fixture.holds("kubiq.mission", cx) && fixture.holds("kubiq.mission.view", cx),
        "and the IDE's blob is what brings both back where the user left them: {:?}",
        fixture.panels(cx)
    );
}

/// A region switch fills an empty edge with the mode's own furniture — **unless that furniture is
/// already on screen somewhere else**. The explorer dragged to the right is where it was put, and
/// `settle_panels` skips a kind the tree already holds, so asking for it would leave an open left
/// bar with nothing in it that the dock writes down as the user's own arrangement.
#[gpui::test]
fn the_left_switch_opens_no_empty_bar_when_the_explorer_is_elsewhere(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    assert_eq!(fixture.regions_open(cx), (true, false, false));

    // Somewhere to drag it to: the right switch opens its region onto a fresh chat tab.
    fixture.toggle_region(Region::Right, cx);
    fixture.drag_panel(Region::Left, Region::Right, cx);
    assert_eq!(
        fixture.regions_open(cx),
        (false, false, true),
        "the left region is emptied by the drag and put away"
    );
    assert!(fixture.holds("kubiq.explorer", cx));

    fixture.toggle_region(Region::Left, cx);
    assert!(
        !fixture.regions_open(cx).0,
        "the explorer is on the other edge, so the left switch has nothing to show and leaves \
         the arrangement as it found it: {:?}",
        fixture.panels(cx)
    );
    assert!(
        fixture.holds("kubiq.explorer", cx),
        "and where the user dragged it is where it stays: {:?}",
        fixture.panels(cx)
    );
}

/// A region the user put away in a mode is still away when that mode comes back. The mode's own
/// blob is what says so, and nothing on the way in overrules it with the mode's defaults.
#[gpui::test]
fn a_region_closed_in_a_mode_is_still_closed_on_the_way_back(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    assert_eq!(fixture.regions_open(cx), (true, false, false));

    fixture.toggle_region(Region::Left, cx);
    assert_eq!(
        fixture.regions_open(cx),
        (false, false, false),
        "the switch puts the explorer's region away"
    );

    fixture.switch_to(RailMode::TASKS, cx);
    fixture.switch_to(RailMode::IDE, cx);
    assert_eq!(
        fixture.regions_open(cx),
        (false, false, false),
        "the IDE comes back as it was left, not as its defaults would have opened it"
    );
}

/// **An open, empty side region is closed rather than filled** (`D156`). The window used to top one
/// up with whatever furniture the mode had; now only the region switch does that, because a click
/// on it is a user gesture and a mode switch is not.
///
/// Control is the mode with no side furniture at all, so its left region opened is an empty one,
/// and what it is written down wearing is what makes the return trip say something.
#[gpui::test]
fn an_open_and_empty_side_region_is_closed_rather_than_filled(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::CONTROL, cx);
    assert_eq!(fixture.regions_open(cx), (false, false, false));

    fixture.toggle_region(Region::Left, cx);
    assert!(
        fixture.regions_open(cx).0,
        "the user's own click opens the edge, whatever is or is not in it"
    );

    fixture.switch_to(RailMode::IDE, cx);
    fixture.switch_to(RailMode::CONTROL, cx);
    assert!(
        !fixture.regions_open(cx).0,
        "coming back, the empty edge is put away rather than topped up with furniture"
    );
}

/// **A project switch opens no region** (`D156`). The incoming project wears its own mode's
/// arrangement and nothing else: neither the regions the project just left had open, nor an edge
/// made by putting a leftover panel back — a leftover is added, never revealed.
#[gpui::test]
fn a_project_switch_opens_no_region(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.reveal_search(cx);
    assert_eq!(
        fixture.regions_open(cx),
        (true, true, false),
        "the first project is left with its explorer and the search panel on screen"
    );

    let second = fixture.also_holding(cx);
    fixture.activate(second, cx);

    assert_eq!(
        fixture.regions_open(cx),
        (true, false, false),
        "the incoming project wears its own mode's regions — the IDE's explorer, and nothing the \
         project just left had open"
    );
    assert!(
        !fixture.holds("kubiq.search", cx),
        "search is one project's on one screen and does not follow the switch: {:?}",
        fixture.panels(cx)
    );
}

/// Git's first visit opens the left and right regions onto the refs explorer and the changes
/// panel. They are the screen, not furniture: a mode's edges are its own, and a return to IDE
/// restores whatever that mode was left with — here its explorer's left region and nothing else.
#[gpui::test]
fn git_opens_with_its_side_panels(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    assert_eq!(fixture.regions_open(cx), (true, false, false));

    fixture.switch_to(RailMode::GIT, cx);
    assert_eq!(fixture.mode(cx), RailMode::GIT);
    assert_eq!(
        fixture.regions_open(cx),
        (true, false, true),
        "Git's refs and changes open with the mode"
    );
    let in_git = names(&fixture.dump(cx));
    assert!(
        in_git.contains(&"kubiq.git.refs".to_string()),
        "the refs explorer is in the left region: {in_git:?}"
    );
    assert!(
        in_git.contains(&"kubiq.git.changes".to_string()),
        "the changes panel is in the right region: {in_git:?}"
    );
    assert!(
        in_git.contains(&"kubiq.git.history".to_string()),
        "the commit list is the centre: {in_git:?}"
    );

    fixture.switch_to(RailMode::IDE, cx);
    assert_eq!(
        fixture.regions_open(cx),
        (true, false, false),
        "coming back to IDE restores the regions it was left with"
    );
}

/// A project whose stored view says Git opens on Git's own screen, side panels and all.
///
/// The window opens on the IDE's default tree and learns which mode the project was left in only
/// when the host answers with its blob — so the answer has to apply that mode's defaults the way
/// a switch does, or a start in Git would wear the IDE's regions and none of Git's panels.
#[gpui::test]
fn a_project_stored_in_git_starts_with_its_side_panels(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    assert_eq!(
        fixture.mode(cx),
        RailMode::EXPLORER,
        "a new project opens on the Explorer lens"
    );

    let view = prefs::ViewPrefs {
        rail_mode: RailMode::GIT,
        ..prefs::ViewPrefs::default()
    };
    fixture.deliver(
        Message::Preferences {
            scope: Scope::Project(fixture.project),
            value: Some(prefs::encode(&view)),
        },
        cx,
    );

    assert_eq!(fixture.mode(cx), RailMode::GIT);
    assert_eq!(
        fixture.regions_open(cx),
        (true, false, true),
        "Git's refs and changes are on screen, the pane region shut"
    );
    let on_screen = names(&fixture.dump(cx));
    for panel in ["kubiq.git.refs", "kubiq.git.changes", "kubiq.git.history"] {
        assert!(
            on_screen.contains(&panel.to_string()),
            "{panel} is in the tree a start in Git opens on: {on_screen:?}"
        );
    }
}

/// Hiding a mode takes it off the rail; hiding the mode the window is in moves the window on, and
/// the last visible mode cannot be hidden at all.
#[gpui::test]
fn hiding_modes_never_empties_the_rail(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let state = fixture.state.clone();

    state.update(cx, |state, cx| {
        assert!(state.mode_enabled(RailMode::GIT, cx));
        state.toggle_mode(RailMode::GIT, cx);
        assert!(!state.mode_enabled(RailMode::GIT, cx));

        // The window is in IDE: hiding it has to leave the window somewhere else.
        state.toggle_mode(RailMode::IDE, cx);
        assert!(!state.mode_enabled(RailMode::IDE, cx));
        assert!(state.mode_enabled(state.workbench.rail_mode, cx));

        // Everything but the last one goes; the last one stays whatever is asked.
        for mode in RailMode::every() {
            if state.mode_enabled(mode, cx) {
                state.toggle_mode(mode, cx);
            }
        }
        let left: Vec<_> = RailMode::every()
            .filter(|mode| state.mode_enabled(*mode, cx))
            .collect();
        assert_eq!(left.len(), 1, "one mode always survives: {left:?}");
    });
    cx.run_until_parked();
}

/// T-353: an APP-group mode is stored app-wide, a PROJECT-group one in the open project's own
/// prefs and never in the app-wide list.
#[gpui::test]
fn mode_visibility_is_stored_by_group(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let state = fixture.state.clone();

    state.update(cx, |state, cx| {
        state.toggle_mode(RailMode::GIT, cx);
        assert!(!state.mode_enabled(RailMode::GIT, cx));
        assert!(
            !state
                .workbench
                .settings
                .ui
                .hidden_modes
                .contains(&RailMode::GIT)
        );

        state.toggle_mode(RailMode::CONTROL, cx);
        assert!(!state.mode_enabled(RailMode::CONTROL, cx));
        assert!(
            state
                .workbench
                .settings
                .ui
                .hidden_modes
                .contains(&RailMode::CONTROL)
        );
    });
    cx.run_until_parked();
}

/// T-353: the last enabled `Always` app-group mode cannot be hidden even after every project mode
/// is gone, because the app-group modes are the only ones every project shows.
#[gpui::test]
fn the_last_app_mode_survives_hiding_every_project_mode(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let state = fixture.state.clone();

    state.update(cx, |state, cx| {
        for mode in RailMode::every().filter(|m| !m.is_app()) {
            if state.mode_enabled(mode, cx) {
                state.toggle_mode(mode, cx);
            }
        }
        for mode in RailMode::every().filter(|m| m.is_app()) {
            if state.mode_enabled(mode, cx) {
                state.toggle_mode(mode, cx);
            }
        }
        let left: Vec<_> = RailMode::every()
            .filter(|m| m.is_app() && state.mode_enabled(*m, cx))
            .collect();
        assert_eq!(left.len(), 1, "one app mode always survives: {left:?}");
    });
    cx.run_until_parked();
}

/// The Experimental section's switches: the sink is on the rail only while `Enable dev settings`
/// is, and switching it off with the window in the sink moves the window rather than leaving it in
/// a mode the rail no longer draws. Remote hosts follow `Enable experimental settings` the same way.
#[gpui::test]
fn the_tier_switches_gate_the_sink_and_remote_hosts(cx: &mut TestAppContext) {
    let fixture = Fixture::open_without_project(cx);
    let state = fixture.state.clone();

    state.update(cx, |state, cx| {
        assert!(
            !state.mode_enabled(RailMode::SINK, cx),
            "dev settings default off"
        );
        state.toggle_dev_settings(cx);
        assert!(state.workbench.settings.ui.dev_settings);
        assert!(state.mode_enabled(RailMode::SINK, cx));
        state.set_rail_mode(RailMode::SINK, cx);
        assert_eq!(state.workbench.rail_mode, RailMode::SINK);
        state.toggle_dev_settings(cx);
        assert!(!state.mode_enabled(RailMode::SINK, cx));
        assert_ne!(state.workbench.rail_mode, RailMode::SINK);

        // Remote hosts: no manager while experimental settings are off.
        state.open_remote_manager(cx);
        assert!(!state.workbench.remote_manager.open);
        state.toggle_experimental(cx);
        state.open_remote_manager(cx);
        assert!(state.workbench.remote_manager.open);
    });
    cx.run_until_parked();
}

/// T-353: an app-group mode that is `When`-available is still stored app-wide, and with no
/// project open.
#[gpui::test]
fn a_when_mode_in_the_app_group_is_stored_app_wide(cx: &mut TestAppContext) {
    let fixture = Fixture::open_without_project(cx);
    let state = fixture.state.clone();
    let demo = RailMode(kubiq::ext::ids::EXT_DEMO_RAIL);

    state.update(cx, |state, cx| {
        state.sink.ext_demo_on = true;
        // The demo is dev furniture: it also needs `Enable dev settings`.
        assert!(!state.mode_enabled(demo, cx));
        state.workbench.settings.ui.dev_settings = true;
        assert!(state.mode_enabled(demo, cx));
        state.toggle_mode(demo, cx);
        assert!(!state.mode_enabled(demo, cx));
        assert!(state.workbench.settings.ui.hidden_modes.contains(&demo));
        state.toggle_mode(demo, cx);
        assert!(state.mode_enabled(demo, cx));
        assert!(!state.workbench.settings.ui.hidden_modes.contains(&demo));
    });
    cx.run_until_parked();
}

/// DB is the base's one opt-in mode: no project draws it until it is ticked, and ticking it is the
/// allow-list, not the deny-list the others are.
#[gpui::test]
fn the_db_mode_is_off_until_a_project_opts_in(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let state = fixture.state.clone();

    state.update(cx, |state, cx| {
        assert!(!state.mode_enabled(RailMode::DB, cx), "off by default");
        state.toggle_mode(RailMode::DB, cx);
        assert!(state.mode_enabled(RailMode::DB, cx), "ticked in");
        state.toggle_mode(RailMode::DB, cx);
        assert!(!state.mode_enabled(RailMode::DB, cx), "and off again");
    });
    cx.run_until_parked();
}

/// A section of the Explorer lens is a switch of its own: it shows while its mode is off, it asks for
/// what it lists, and it is kept with the project.
#[gpui::test]
fn an_explorer_section_shows_while_its_mode_is_off(cx: &mut TestAppContext) {
    use kubiq::state::node::RootKind;
    use kubiq::ui::explorer::roots;
    let fixture = Fixture::open(cx);
    let state = fixture.state.clone();
    let said = |fixture: &Fixture| {
        let mut said = Vec::new();
        let wait = std::time::Duration::from_millis(50);
        while let Ok(event) = fixture.host.recv_timeout(wait) {
            if let bus::FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    };
    state.update(cx, |state, cx| {
        state.set_rail_mode(RailMode::EXPLORER, cx);
        assert_eq!(roots(state, cx), [RootKind::Files, RootKind::Kb]);
        // The mode goes and the section stays.
        state.toggle_mode(RailMode::KB, cx);
        assert!(!state.mode_enabled(RailMode::KB, cx));
        assert!(roots(state, cx).contains(&RootKind::Kb));
    });
    cx.run_until_parked();
    said(&fixture);

    state.update(cx, |state, cx| {
        for root in [RootKind::Data, RootKind::Storage, RootKind::Apis] {
            state.toggle_section(root, cx);
        }
        assert_eq!(
            roots(state, cx),
            [
                RootKind::Files,
                RootKind::Kb,
                RootKind::Data,
                RootKind::Storage,
                RootKind::Apis
            ]
        );
        for mode in [RailMode::DB, RailMode::STORAGE, RailMode::API] {
            assert!(!state.mode_enabled(mode, cx), "the modes stay off");
        }
    });
    cx.run_until_parked();
    let asked = said(&fixture);
    assert!(
        asked
            .iter()
            .any(|one| matches!(one, Message::DbConnections { .. }))
    );
    assert!(
        asked
            .iter()
            .any(|one| matches!(one, Message::StoreConnections { .. }))
    );

    state.update(cx, |state, cx| {
        for root in RootKind::ALL {
            if state.section_on(root, cx) {
                state.toggle_section(root, cx);
            }
        }
        assert_eq!(roots(state, cx), [RootKind::Apis], "the last one stays on");
        // Another lens keeps its own sections.
        state.set_rail_mode(RailMode::IDE, cx);
        assert_eq!(roots(state, cx), [RootKind::Files]);
    });
}

/// T-196: a document open in the IDE — which file is active and what layout its viewer is in — is
/// exactly the kind of state a mode switch must not disturb.
///
/// This is not new machinery, and since T-202 it is not the blob's doing either: `OpenFile` lives
/// on the project (`OpenProject::editor`), not on the mode, so it is never rebuilt by a rail-mode
/// switch — only the dock's *tree* is, and `file_payload` writes the tab's key and nothing else.
/// The view mode survives because the `OpenFile` holding it survives, in memory, and
/// `settle_visibility` pushes it back onto whichever panel the rebuilt tree put the tab in. This
/// fixture is the round trip for the document half: open two files, put one in `Source`, leave IDE
/// for another mode entirely and come back, and both which file was in front and which layout it
/// was left in must still be true.
///
/// The restart case is the opposite and deliberately so — see `ViewLayout`'s own doc comment.
#[gpui::test]
fn a_document_and_its_view_mode_survive_a_trip_away_from_ide(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    assert_eq!(
        fixture.mode(cx),
        RailMode::EXPLORER,
        "a new project opens on the Explorer lens"
    );

    fixture.open_file("README.md", cx);
    fixture.open_file("notes.md", cx);
    let active = fixture
        .active_file(cx)
        .expect("the most recently opened file is in front");
    assert!(
        active.ends_with("notes.md"),
        "the second file opened is the one in front: {active}"
    );

    // Put the front file's viewer into `Preview` — a real toggle, not a default: the markdown
    // default here is `Preview` already (see `ViewLayout::default`), so prove the round trip on
    // `Source` instead, which nothing defaults to.
    fixture.set_layout(&active, ViewLayout::Source, cx);
    assert_eq!(fixture.file_layout(&active, cx), Some(ViewLayout::Source));

    // Leave the IDE for a mode with nothing to do with files, and come back.
    fixture.switch_to(RailMode::AGENTS, cx);
    assert_ne!(fixture.mode(cx), RailMode::IDE);
    fixture.switch_to(RailMode::IDE, cx);
    assert_eq!(fixture.mode(cx), RailMode::IDE);

    assert_eq!(
        fixture.active_file(cx).as_deref(),
        Some(active.as_str()),
        "the file that was in front is still in front"
    );
    assert_eq!(
        fixture.file_layout(&active, cx),
        Some(ViewLayout::Source),
        "the layout the viewer was left in is still the one it is in"
    );
}

/// **Coming back to a mode restores the chat tab the mode was left with** (`T-52`).
///
/// The round trip is the whole test, twice, because the first one used to pass by accident: the
/// mode-switch sweep drops a chat tab's *placement* and keeps the entity (`D156`), and the library
/// reports that removal exactly as it reports the user clicking the tab's ×. `on_removed` told the
/// two apart by the panel being put back in the same edit — which this sweep deliberately does not
/// do — so it read the sweep as a close: `closed_chat_tab` took the tab out of `OpenProject::chats`
/// and the panel out of `AppState::panels`, and the IDE's own blob was then naming a leaf nothing
/// could rebuild. The right region came back empty, was collapsed, and the collapsed arrangement
/// was written over the blob. The first return still *looked* right, because the project's seeded
/// idle tab filled the emptied region with a different, empty chat; the second had nothing left.
///
/// Tasks is visited once before the chat is opened so that it has a blob of its own — a mode with
/// none keeps the tree it arrived on, and there is no sweep to get wrong.
#[gpui::test]
fn a_mode_round_trip_brings_the_chat_tab_back(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::TASKS, cx);
    fixture.switch_to(RailMode::IDE, cx);

    // The user's own click on the right switch is what opens the region onto a chat tab.
    fixture.toggle_region(Region::Right, cx);
    assert!(
        fixture.holds("kubiq.chat", cx),
        "the switch opens the right region onto a chat tab: {:?}",
        fixture.panels(cx)
    );
    let opened = fixture.chat_tabs(cx);

    for round in 0..2 {
        fixture.switch_to(RailMode::TASKS, cx);
        let in_tasks = fixture.panels(cx);
        assert!(
            !in_tasks.contains(&"kubiq.chat".to_string()),
            "round {round}: the chat is not placed in Tasks: {in_tasks:?}"
        );
        assert_eq!(
            fixture.chat_tabs(cx),
            opened,
            "round {round}: and dropping its placement is not closing its tab"
        );

        fixture.switch_to(RailMode::IDE, cx);
        assert!(
            fixture.holds("kubiq.chat", cx),
            "round {round}: the IDE's blob puts the chat back: {:?}",
            fixture.panels(cx)
        );
        assert!(
            fixture.regions_open(cx).2,
            "round {round}: in the region the IDE was left with on screen"
        );
        assert_eq!(
            fixture.chat_tabs(cx),
            opened,
            "round {round}: and it is the same tab, not a fresh one filling an emptied region"
        );
    }
}

/// The other half of `D156`, kept across the same round trip: **search, the log and help are asked
/// for, never inherited**, and a switch re-reveals none of them.
///
/// This is the shape the card was filed about — panels appearing in modes nobody opened them in,
/// opening a region as they landed — so it is asserted on the regions as well as the leaves, and
/// on the way back as well as the way out.
#[gpui::test]
fn a_mode_switch_re_reveals_no_window_furniture(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.reveal_search(cx);
    fixture.reveal_console(cx);
    // Follow off, which is how help opens: with it on, help travelling is the one exception.
    fixture.reveal_help(cx);
    for name in ["kubiq.search", "kubiq.logs", "kubiq.help"] {
        assert!(fixture.holds(name, cx), "{name} is what the gesture opened");
    }

    for round in 0..2 {
        fixture.switch_to(RailMode::TASKS, cx);
        let in_tasks = fixture.panels(cx);
        for name in ["kubiq.search", "kubiq.logs", "kubiq.help"] {
            assert!(
                !in_tasks.contains(&name.to_string()),
                "round {round}: {name} does not follow the switch: {in_tasks:?}"
            );
        }
        assert!(
            !fixture.regions_open(cx).1,
            "round {round}: and nothing opened Tasks' bottom region on the way in"
        );

        // The IDE's own blob is the only thing that brings them back, and it brings back all three.
        fixture.switch_to(RailMode::IDE, cx);
        for name in ["kubiq.search", "kubiq.logs", "kubiq.help"] {
            assert!(
                fixture.holds(name, cx),
                "round {round}: the IDE named {name} in its own blob: {:?}",
                fixture.panels(cx)
            );
        }
    }
}

/// A tab opened from outside the lens on screen opens in its home lens (`inbox-unified-explorer`
/// §8.2): a document in KB, a project file in IDE. DB is opt-in, so a query file falls back to the
/// first enabled lens that admits it, which is All.
#[gpui::test]
fn a_hidden_tab_opens_in_its_home_lens(cx: &mut TestAppContext) {
    use kubiq::state::dock::PanelKind;
    let fixture = Fixture::open(cx);
    let source = kubiq_proto::ids::KbSourceId::generate();
    let doc = PanelKind::item(kubiq::state::kb::kb_tab_key(source, "notes.md"));
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.home_lens(&doc, cx), RailMode::KB);
        assert_eq!(
            state.home_lens(&PanelKind::item("src/main.rs"), cx),
            RailMode::IDE
        );
        assert_eq!(
            state.home_lens(&PanelKind::item("q/report.sql"), cx),
            RailMode::EXPLORER
        );
    });
    fixture
        .state
        .update(cx, |state, cx| state.toggle_mode(RailMode::DB, cx));
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(
            state.home_lens(&PanelKind::item("q/report.sql"), cx),
            RailMode::DB
        );
    });
}

/// A link and Reveal in Explorer pick a file's lens by one rule (`inbox-unified-explorer` §8.2):
/// the named lens if it shows the file, else the current lens if it shows it, else the home lens,
/// else All. From a full mode the current lens is skipped.
#[gpui::test]
fn a_file_opens_in_the_first_lens_that_shows_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let lens = |fixture: &Fixture,
                path: &str,
                is_dir: bool,
                named: Option<&str>,
                cx: &mut TestAppContext| {
        fixture
            .state
            .read_with(cx, |state, cx| state.lens_for_file(path, is_dir, named, cx))
    };
    fixture.switch_to(RailMode::EXPLORER, cx);
    // All shows every file. DB is opt-in and off, so naming it changes nothing.
    assert_eq!(
        lens(&fixture, "src/main.rs", false, None, cx),
        RailMode::EXPLORER
    );
    assert_eq!(
        lens(&fixture, "src/main.rs", false, Some("db"), cx),
        RailMode::EXPLORER
    );
    assert_eq!(
        lens(&fixture, "src/main.rs", false, Some("ide"), cx),
        RailMode::IDE
    );
    assert_eq!(
        lens(&fixture, "src/main.rs", false, Some("nope"), cx),
        RailMode::EXPLORER
    );
    // The KB lens holds no KB folder here, so it shows no project file: the home lens wins.
    fixture.switch_to(RailMode::KB, cx);
    assert_eq!(lens(&fixture, "notes/a.md", false, None, cx), RailMode::IDE);
    // From a full mode the home lens wins.
    fixture.switch_to(RailMode::GIT, cx);
    assert_eq!(
        lens(&fixture, "src/main.rs", false, None, cx),
        RailMode::IDE
    );
    assert_eq!(
        lens(&fixture, "q/report.sql", false, None, cx),
        RailMode::IDE
    );
    fixture
        .state
        .update(cx, |state, cx| state.toggle_mode(RailMode::DB, cx));
    assert_eq!(
        lens(&fixture, "q/report.sql", false, None, cx),
        RailMode::DB
    );
    assert_eq!(
        lens(&fixture, "q/report.sql", false, Some("explorer"), cx),
        RailMode::EXPLORER
    );
    // The DB lens shows folders and query files, and no other file.
    fixture.switch_to(RailMode::DB, cx);
    assert_eq!(lens(&fixture, "src", true, None, cx), RailMode::DB);
    assert_eq!(
        lens(&fixture, "src/main.rs", false, Some("db"), cx),
        RailMode::IDE
    );

    // Reveal in Explorer moves to that lens and unfolds the project files section.
    fixture.state.update(cx, |state, cx| {
        state.workbench.explorer_sections.toggle_fold(
            kubiq::state::explorer::sections::lens_key(RailMode::IDE),
            kubiq::state::node::RootKind::Files,
        );
        let dest = kubiq::state::nav::Destination::new(
            fixture.project,
            kubiq::state::nav::View::Explorer {
                path: "src/main.rs".into(),
            },
        );
        state.navigate(dest, cx);
    });
    cx.run_until_parked();
    assert_eq!(fixture.mode(cx), RailMode::IDE);
    fixture.state.read_with(cx, |state, _| {
        assert!(!state.workbench.explorer_sections.is_folded(
            kubiq::state::explorer::sections::lens_key(RailMode::IDE),
            kubiq::state::node::RootKind::Files
        ));
    });
}

/// An extension panel shows where it was opened and nowhere else: not in another mode, with or
/// without a saved layout, and not in another lens of the shared arrangement. It comes back where
/// it was opened, and the switch is not a close.
#[gpui::test]
fn an_extension_panel_stays_in_its_mode(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    for key in [CENTRE_EXT, BOTTOM_EXT] {
        fixture.open_ext(key, cx);
        assert!(fixture.sees(&ext(key), cx), "{key} opens on its gesture");
    }

    // Git has no saved layout on the first visit, and has one on the second.
    for round in 0..2 {
        fixture.switch_to(RailMode::GIT, cx);
        assert!(
            !fixture.holds("kubiq.ext", cx),
            "round {round}: not in Git's tree: {:?}",
            fixture.panels(cx)
        );
        // Make Git write its own arrangement down.
        fixture.toggle_region(Region::Left, cx);
        let blob = format!("{:?}", fixture.saved(RailMode::GIT));
        assert!(!blob.contains("kubiq.ext"), "round {round}: {blob}");

        fixture.switch_to(RailMode::IDE, cx);
        for key in [CENTRE_EXT, BOTTOM_EXT] {
            assert!(
                fixture.panel(&ext(key), cx).is_some(),
                "round {round}: {key} is back where it was opened: {:?}",
                fixture.panels(cx)
            );
        }
        assert!(fixture.sees(&ext(BOTTOM_EXT), cx), "round {round}");
    }

    fixture.switch_to(RailMode::KB, cx);
    for key in [CENTRE_EXT, BOTTOM_EXT] {
        assert!(!fixture.sees(&ext(key), cx), "{key} is hidden in KB");
    }
    fixture.switch_to(RailMode::IDE, cx);
    assert!(fixture.sees(&ext(BOTTOM_EXT), cx));
}

/// A close is for every place. A layout that still names the panel does not bring it back, and a
/// new open in one mode does not bring it back in the other.
#[gpui::test]
fn a_closed_extension_panel_stays_closed(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let key = ext(CENTRE_EXT);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    fixture.switch_to(RailMode::GIT, cx);
    // The window kept the panel out of the tree. The gesture must still put it in this one.
    fixture.open_ext(CENTRE_EXT, cx);
    assert!(fixture.sees(&key, cx), "a second mode shows it when asked");

    fixture.close_tab(&key, cx);
    assert!(fixture.panel(&key, cx).is_none());
    fixture.switch_to(RailMode::IDE, cx);
    assert!(
        fixture.panel(&key, cx).is_none(),
        "the IDE's layout named it, and it was closed: {:?}",
        fixture.panels(cx)
    );

    fixture.switch_to(RailMode::GIT, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    fixture.switch_to(RailMode::IDE, cx);
    assert!(fixture.panel(&key, cx).is_none());
    fixture.switch_to(RailMode::GIT, cx);
    assert!(fixture.sees(&key, cx));
}

/// A layout on disk that names an extension panel opens none after a start.
#[gpui::test]
fn a_saved_layout_opens_no_extension_panel(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    fixture.open_ext(BOTTOM_EXT, cx);
    // Before D344 each developer tool of a space had a panel of its own.
    fixture.open_ext("kubiq.space-tool/Console", cx);
    fixture.switch_to(RailMode::GIT, cx);
    let infected = fixture
        .saved(RailMode::IDE)
        .expect("the IDE wrote its layout");
    assert!(format!("{infected:?}").contains("kubiq.ext"));
    assert!(format!("{infected:?}").contains("space-tool/Console"));

    let second = fixture.also_holding(cx);
    let mut view = prefs::ViewPrefs {
        rail_mode: RailMode::IDE,
        ..prefs::ViewPrefs::default()
    };
    for mode in [RailMode::IDE, RailMode::TASKS] {
        view.modes.insert(mode, infected.clone());
    }
    fixture.deliver(
        Message::Preferences {
            scope: Scope::Project(second),
            value: Some(prefs::encode(&view)),
        },
        cx,
    );
    fixture.activate(second, cx);
    for mode in [RailMode::IDE, RailMode::TASKS, RailMode::IDE] {
        fixture.switch_to(mode, cx);
        assert!(
            !fixture.holds("kubiq.ext", cx),
            "{mode:?}: {:?}",
            fixture.panels(cx)
        );
    }
}

/// The same key opened from two projects shows in both, and a project that did not open it does
/// not show it.
#[gpui::test]
fn an_extension_panel_belongs_to_the_projects_that_opened_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    let key = ext(CENTRE_EXT);

    fixture.activate(first, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    fixture.activate(second, cx);
    assert!(fixture.panel(&key, cx).is_none());
    fixture.activate(first, cx);
    assert!(fixture.sees(&key, cx), "back where it was opened");

    fixture.activate(second, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    assert!(fixture.sees(&key, cx), "the second project's own gesture");
    fixture.activate(first, cx);
    assert!(fixture.sees(&key, cx));
}

/// The lenses share one arrangement. Each lens displays the tab it displayed before, whatever tab
/// the user picked in the lens between, and the switch is not written down as a rearrangement.
#[gpui::test]
fn a_lens_displays_its_tab_again(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    for path in ["src/a.rs", "src/b.rs"] {
        fixture.open_file(path, cx);
    }
    let (a, b) = (PanelKind::item("src/a.rs"), PanelKind::item("src/b.rs"));
    fixture.click_tab(&a, cx);

    fixture.switch_to(RailMode::EXPLORER, cx);
    fixture.click_tab(&b, cx);
    fixture.switch_to(RailMode::IDE, cx);
    assert!(fixture.sees(&a, cx), "the IDE's own tab");
    fixture.switch_to(RailMode::EXPLORER, cx);
    assert!(fixture.sees(&b, cx), "the Explorer's own tab");

    // A tab that no lens governs is remembered too: an extension panel in front of the files.
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    fixture.switch_to(RailMode::EXPLORER, cx);
    assert!(fixture.sees(&b, cx));
    fixture.switch_to(RailMode::IDE, cx);
    assert!(fixture.sees(&ext(CENTRE_EXT), cx));

    // Closed while the user was away: the group's own choice stands.
    fixture.click_tab(&a, cx);
    fixture.switch_to(RailMode::EXPLORER, cx);
    fixture.close_tab(&a, cx);
    fixture.switch_to(RailMode::IDE, cx);
    assert!(fixture.sees(&b, cx) || fixture.sees(&ext(CENTRE_EXT), cx));
}

/// A gesture that moves the window and opens a file shows that file, not the remembered tab.
#[gpui::test]
fn an_explicit_open_wins_over_the_remembered_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    for path in ["src/a.rs", "src/b.rs"] {
        fixture.open_file(path, cx);
    }
    let (a, b) = (PanelKind::item("src/a.rs"), PanelKind::item("src/b.rs"));
    fixture.switch_to(RailMode::GIT, cx);

    // One already open, then one that is new.
    let revealed = a.clone();
    fixture.gesture(cx, move |state, _, cx| {
        state.open_in_home_lens(revealed, cx)
    });
    assert_eq!(fixture.mode(cx), RailMode::IDE);
    assert!(fixture.sees(&a, cx) && !fixture.sees(&b, cx));

    fixture.switch_to(RailMode::GIT, cx);
    fixture.gesture(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::IDE, cx);
        state.select_file("src/c.rs".to_string(), cx);
    });
    assert!(fixture.sees(&PanelKind::item("src/c.rs"), cx));
}

/// The keyboard goes back to the panel that had it, across a mode, a lens and a project, and not
/// to the file the dock displays beside it.
#[gpui::test]
fn the_keyboard_comes_back_with_the_place(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(first, cx);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_text("src/a.rs", cx);
    let a = PanelKind::item("src/a.rs");
    assert_eq!(fixture.keyboard(cx), Some(a.clone()), "the editor has it");
    let round_trips = |cx: &mut TestAppContext, want: &PanelKind| {
        for mode in [RailMode::GIT, RailMode::EXPLORER] {
            fixture.switch_to(mode, cx);
            // The click on the rail takes the focus out of every panel first.
            fixture.gesture(cx, |state, window, cx| {
                state.workbench_focus.focus(window, cx)
            });
            fixture.switch_to(RailMode::IDE, cx);
            assert_eq!(fixture.keyboard(cx).as_ref(), Some(want), "after {mode:?}");
        }
        fixture.activate(second, cx);
        fixture.activate(first, cx);
        assert_eq!(fixture.keyboard(cx).as_ref(), Some(want), "after a project");
        assert!(fixture.sees(&a, cx));
    };
    let cursor = |cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            let file = state.file("src/a.rs", cx).expect("the file is open");
            file.buffer().expect("it has a buffer").read(cx).cursor()
        })
    };
    fixture.gesture(cx, |state, window, cx| {
        let buffer = state.file("src/a.rs", cx).and_then(|file| file.buffer());
        let buffer = buffer.expect("it has a buffer").clone();
        buffer.update(cx, |buffer, cx| {
            buffer.set_cursor_position(gpui_component::input::Position::new(2, 3), window, cx)
        });
    });
    let at = cursor(cx);
    assert_ne!(at, 0);
    round_trips(cx, &a);
    assert_eq!(cursor(cx), at, "the caret did not move");

    fixture.gesture(cx, |state, window, cx| {
        state.reveal_explorer_filter(window, cx)
    });
    round_trips(cx, &PanelKind::Explorer);
}

/// A dialog that is up over the switch keeps the keyboard.
#[gpui::test]
fn a_return_takes_no_keyboard_from_a_dialog(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_text("src/a.rs", cx);
    fixture.switch_to(RailMode::GIT, cx);
    fixture.gesture(cx, |state, window, cx| {
        state.workbench_focus.focus(window, cx);
        state.workbench.file_dialog = Some(kubiq::state::workbench::FileDialog::PasteImage);
        state.set_rail_mode(RailMode::IDE, cx);
    });
    assert_eq!(fixture.keyboard(cx), None);
}

/// A browser tab keeps its place in the strip, and a displayed one is displayed again. It is never
/// in another project's window arrangement.
#[gpui::test]
fn a_browser_tab_comes_back_where_it_was(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(first, cx);
    fixture.switch_to(RailMode::IDE, cx);
    let one = fixture.open_page("http://one.test/", cx);
    fixture.open_file("src/a.rs", cx);
    let two = fixture.open_page("http://two.test/", cx);
    fixture.open_file("src/b.rs", cx);
    fixture.click_tab(&one, cx);
    let before = fixture.panels(cx);

    fixture.switch_to(RailMode::GIT, cx);
    fixture.switch_to(RailMode::IDE, cx);
    assert!(fixture.sees(&one, cx), "after a mode");
    assert_eq!(fixture.panels(cx), before, "in the same order");

    fixture.activate(second, cx);
    assert!(
        !fixture.holds("kubiq.browser", cx),
        "{:?}",
        fixture.panels(cx)
    );
    fixture.activate(first, cx);
    assert!(fixture.sees(&one, cx), "after a project");
    assert!(fixture.panel(&two, cx).is_some());
}

/// An agent can open a page in a project the window holds in the background. The project on screen
/// does not change, and the tab is there when the user goes to its project, behind the tab on
/// display.
#[gpui::test]
fn a_page_opened_in_the_background_waits_for_its_project(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(second, cx);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_file("src/z.rs", cx);
    fixture.activate(first, cx);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_file("src/a.rs", cx);
    let before = fixture.dump(cx);

    fixture.agent_opens_page(second, "http://agent.test/", cx);
    assert_eq!(fixture.dump(cx), before);
    assert!(fixture.sees(&PanelKind::item("src/a.rs"), cx));

    fixture.activate(second, cx);
    assert!(
        fixture.holds("kubiq.browser", cx),
        "{:?}",
        fixture.panels(cx)
    );
    assert!(fixture.sees(&PanelKind::item("src/z.rs"), cx));
    fixture.activate(first, cx);
    assert!(!fixture.holds("kubiq.browser", cx));
}

/// A space reaches the tabs of its list and no other tab of the user, whatever it asks for.
#[gpui::test]
fn a_space_uses_only_the_tabs_of_its_list(cx: &mut TestAppContext) {
    use kubiq_proto::browser::{BrowserCmd, BrowserContentFormat, NEEDS_TAB, SPACE_TABS_MAX};
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    let bank = fixture.open_page("https://bank.test/account", cx);
    let bank = bank.browser_key().unwrap().to_string();
    let every = |tab: Option<String>| {
        vec![
            BrowserCmd::Navigate {
                tab: tab.clone(),
                url: "https://a.test/".to_string(),
            },
            BrowserCmd::Back { tab: tab.clone() },
            BrowserCmd::Forward { tab: tab.clone() },
            BrowserCmd::Reload { tab: tab.clone() },
            BrowserCmd::Stop { tab: tab.clone() },
            BrowserCmd::Close { tab: tab.clone() },
            BrowserCmd::GetContent {
                tab: tab.clone(),
                format: BrowserContentFormat::Html,
            },
            BrowserCmd::Eval {
                tab: tab.clone(),
                script: "1".to_string(),
            },
            BrowserCmd::Info { tab: tab.clone() },
            BrowserCmd::Screenshot {
                tab: tab.clone(),
                max_dimension: 100,
            },
            BrowserCmd::SetViewport {
                tab,
                width: Some(400),
            },
        ]
    };
    for cmd in every(Some(bank.clone())) {
        let name = cmd.name();
        let why = fixture.space_says(cmd, &[], cx).expect_err(name);
        assert!(!why.contains("bank"), "{name}: {why}");
    }
    // The tab on screen is one of the user, so a command that names none does not take it.
    for cmd in every(None) {
        let name = cmd.name();
        let said = fixture.space_says(cmd, &["browser:gone"], cx);
        assert_eq!(said, Ok(serde_json::json!({ NEEDS_TAB: true })), "{name}");
    }
    let tabs = |cx: &mut TestAppContext| {
        fixture
            .state
            .read_with(cx, |state, cx| state.browser_tabs(cx))
    };
    let now = tabs(cx);
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].url, "https://bank.test/account");

    let open = |url: &str| BrowserCmd::Open {
        url: url.to_string(),
        new_tab: false,
    };
    for url in ["file:///etc/passwd", "javascript:alert(1)", "words"] {
        assert!(fixture.space_says(open(url), &[], cx).is_err(), "{url}");
    }
    // A space opens a tab of its own also without `new_tab`.
    let said = fixture.space_says(open("https://a.test/x"), &[], cx);
    let own = said.unwrap()["tab"].as_str().unwrap().to_string();
    assert_ne!(own, bank);
    let all = tabs(cx);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].url, "https://bank.test/account");

    let listed = fixture.space_says(BrowserCmd::ListTabs, &[&own], cx);
    let listed = listed.unwrap();
    assert_eq!(listed["tabs"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains("test"), "{listed}");
    // While a page loads, the address is not known, so nobody hears one.
    let info = fixture.space_says(BrowserCmd::Info { tab: None }, &[&own], cx);
    let info = info.unwrap();
    assert_eq!(info["loading"], true);
    assert!(!info.to_string().contains("a.test"), "{info}");
    let eval = BrowserCmd::Eval {
        tab: None,
        script: "1".to_string(),
    };
    assert!(fixture.space_says(eval, &[&own], cx).is_err());

    let mut mine = vec![own];
    while mine.len() < SPACE_TABS_MAX {
        let tabs: Vec<&str> = mine.iter().map(String::as_str).collect();
        let said = fixture.space_says(open("https://a.test/"), &tabs, cx);
        mine.push(said.unwrap()["tab"].as_str().unwrap().to_string());
    }
    let tabs: Vec<&str> = mine.iter().map(String::as_str).collect();
    let why = fixture.space_says(open("https://a.test/"), &tabs, cx);
    assert!(why.unwrap_err().contains("browser_close"));
}

/// A mode with no saved layout has nothing that names the tab, and the tab still comes back.
#[gpui::test]
fn a_browser_tab_comes_back_to_a_mode_with_no_layout(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(first, cx);
    fixture.switch_to(RailMode::IDE, cx);
    let page = fixture.open_page("http://one.test/", cx);
    fixture.switch_to(RailMode::TEAMS, cx);
    assert!(fixture.panel(&page, cx).is_some());

    fixture.activate(second, cx);
    assert!(fixture.panel(&page, cx).is_none());
    fixture.activate(first, cx);
    assert_eq!(fixture.mode(cx), RailMode::TEAMS);
    assert!(
        fixture.panel(&page, cx).is_some(),
        "{:?}",
        fixture.panels(cx)
    );
}

/// A project that leaves the window takes its extension panels with it, and the spec is told once.
/// A panel that another project also opened stays there.
#[gpui::test]
fn a_closed_project_closes_its_extension_panels(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(second, cx);
    fixture.open_ext(CENTRE_EXT, cx);
    fixture.activate(first, cx);
    for key in [CENTRE_EXT, COUNTED_EXT] {
        fixture.open_ext(key, cx);
    }
    assert!(fixture.sees(&ext(COUNTED_EXT), cx));
    assert_eq!(CLOSED.load(SeqCst), 0);

    fixture.gesture(cx, move |state, _, cx| state.close_project(first, true, cx));
    assert_eq!(CLOSED.load(SeqCst), 1);
    assert!(fixture.panel(&ext(COUNTED_EXT), cx).is_none());
    assert!(fixture.panel(&ext(CENTRE_EXT), cx).is_some());

    fixture.gesture(cx, move |state, _, cx| state.take_project(first, cx));
    fixture.activate(first, cx);
    assert!(!fixture.holds("kubiq.ext", cx), "{:?}", fixture.panels(cx));
    assert_eq!(CLOSED.load(SeqCst), 1);
}

/// The user accepted the proposal of an agent: the project opens behind the one on screen, and the
/// host hears that it is held before it hears the answer (`D328`).
#[gpui::test]
fn a_project_opens_behind_the_one_on_screen(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.gesture(cx, move |state, _, cx| state.close_project(second, true, cx));
    fixture.activate(first, cx);
    let said = |fixture: &Fixture| -> Vec<Message> {
        std::iter::from_fn(|| {
            let wait = std::time::Duration::from_millis(50);
            fixture.host.recv_timeout(wait).ok()
        })
        .filter_map(|event| match event {
            bus::FromClient::Said { message, .. } => Some(message),
            _ => None,
        })
        .collect()
    };
    said(&fixture);
    fixture.deliver(Message::OpenProjectBehind { project_id: second }, cx);
    let heard = said(&fixture);
    let held = heard.iter().position(|it| {
        matches!(it, Message::ProjectsHeld { projects, .. } if *projects == [first, second])
    });
    let answered = heard.iter().position(|it| {
        matches!(it, Message::ProjectOpenedBehind { project_id, error: None } if *project_id == second)
    });
    assert!(held.is_some() && held < answered, "{heard:?}");
    assert!(
        !heard.iter().any(|it| matches!(it, Message::OpenedProject { .. })),
        "the window still shows the first project"
    );

    let unknown = ProjectId::generate();
    fixture.deliver(Message::OpenProjectBehind { project_id: unknown }, cx);
    assert!(said(&fixture).iter().any(|it| matches!(
        it,
        Message::ProjectOpenedBehind { project_id, error: Some(_) } if *project_id == unknown
    )));
}

/// One that runs on another machine is connected to it at once, although it stays behind (`D332`).
/// This build has no such carrier, and the row says so.
#[gpui::test]
fn a_project_on_another_machine_is_connected_behind(cx: &mut TestAppContext) {
    use kubiq_proto::projects::{DroneOrigin, OriginVia};
    use kubiq_proto::settings::DronePreset;
    let fixture = Fixture::open(cx);
    let mut far = a_project();
    let id = far.record.id;
    far.record.runs_on = Some(DroneOrigin {
        profile: None,
        root: "/srv/far".to_string(),
        preset: DronePreset::Attached,
        linger_secs: None,
        via: Some(OriginVia {
            kind: "nowhere".to_string(),
            target: "box".to_string(),
        }),
    });
    cx.update(|cx| cx.global_mut::<WindowRegistry>().apply(far));
    fixture.deliver(Message::OpenProjectBehind { project_id: id }, cx);
    let health = cx.update(|cx| WindowRegistry::read(cx).project(id).unwrap().health.clone());
    assert!(format!("{health:?}").contains("`nowhere` carrier"), "{health:?}");
}

/// The host hears which projects the window holds, and not only the one on screen: an agent that
/// coordinates several projects sees the open ones and no other (`D325`).
#[gpui::test]
fn the_host_hears_the_projects_a_window_holds(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let last = |fixture: &Fixture| {
        let mut last = None;
        while let Ok(event) = fixture
            .host
            .recv_timeout(std::time::Duration::from_millis(50))
        {
            if let bus::FromClient::Said {
                message: Message::ProjectsHeld { projects, .. },
                ..
            } = event
            {
                last = Some(projects);
            }
        }
        last
    };
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(second, cx);
    assert_eq!(last(&fixture), Some(vec![first, second]));
    fixture.activate(first, cx);
    assert_eq!(last(&fixture), None, "a switch closes nothing");
    fixture.gesture(cx, move |state, _, cx| state.close_project(first, true, cx));
    assert_eq!(last(&fixture), Some(vec![second]));
}

/// The page fills a full screen window, and the dock does not change. A double Escape puts the
/// window back.
#[gpui::test]
fn a_presented_page_changes_no_arrangement(cx: &mut TestAppContext) {
    cx.update(|cx| cx.bind_keys(kubiq::ui::browser::key_bindings()));
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    fixture.open_file("src/a.rs", cx);
    let page = fixture.open_page("http://one.test/", cx);
    let key = page.browser_key().unwrap().to_string();
    let layout = fixture.dump(cx);
    let _ = fixture.saved(RailMode::IDE);

    fixture.present(&key, cx);
    assert_eq!(fixture.presented(cx), Some(key.clone()));
    assert!(fixture.full_screen(cx));
    assert_eq!(fixture.dump(cx), layout);
    assert!(
        fixture.saved(RailMode::IDE).is_none(),
        "nothing is written down"
    );

    // One Escape is the page's. A second that comes late is a first one again.
    fixture.keys("escape", cx);
    assert_eq!(fixture.presented(cx), Some(key.clone()));
    fixture.keys("escape", cx);
    assert_eq!(fixture.presented(cx), None);
    assert!(!fixture.full_screen(cx));
    assert_eq!(fixture.dump(cx), layout);
    assert!(fixture.sees(&page, cx));

    // The shortcut leaves as well as enters, and a window that was full screen stays so. Only a
    // platform with a web view has the shortcut (`web_view::SUPPORTED`).
    if !kubiq::ui::web_view::SUPPORTED {
        return;
    }
    fixture.settle_screen(cx);
    fixture.gesture(cx, |_, window, _| window.toggle_fullscreen());
    fixture.present(&key, cx);
    fixture.keys("alt-shift-f", cx);
    assert_eq!(fixture.presented(cx), None);
    fixture.settle_screen(cx);
    assert!(fixture.full_screen(cx));
}

/// Holding the shortcut toggles once.
#[gpui::test]
fn a_held_shortcut_toggles_once(cx: &mut TestAppContext) {
    // The shortcut exists only where a web view does (`web_view::SUPPORTED`).
    if !kubiq::ui::web_view::SUPPORTED {
        return;
    }
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    let page = fixture.open_page("http://one.test/", cx);
    let key = page.browser_key().unwrap().to_string();
    let press = |is_held: bool, cx: &mut TestAppContext| {
        // The bare handle: the event reaches views that a lease on the root would block.
        cx.update_window(fixture.window.into(), |_, window, cx| {
            let event = gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("alt-shift-f").unwrap(),
                is_held,
                prefer_character_input: false,
            };
            window.dispatch_event(gpui::PlatformInput::KeyDown(event), cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
        fixture.presented(cx).is_some()
    };
    fixture.present(&key, cx);
    assert!(press(true, cx), "a repeat");
    assert!(press(true, cx), "a repeat");
    assert!(!press(false, cx), "a press");
}

/// The page hides every panel, so one the user opens ends the presentation. An agent's does not.
#[gpui::test]
fn a_presentation_gives_way_to_what_the_user_opens(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    let page = fixture.open_page("http://one.test/", cx);
    let key = page.browser_key().unwrap().to_string();

    fixture.present(&key, cx);
    fixture.agent_opens_page(fixture.project, "http://agent.test/", cx);
    assert_eq!(fixture.presented(cx), Some(key.clone()), "an agent's tab");

    let linked = fixture.open_page("http://two.test/", cx);
    assert_eq!(fixture.presented(cx), None, "a link in a new tab");
    assert!(!fixture.full_screen(cx));
    assert!(fixture.sees(&linked, cx));

    fixture.present(&key, cx);
    fixture.open_file("src/a.rs", cx);
    assert_eq!(fixture.presented(cx), None, "a file");
    assert!(fixture.sees(&PanelKind::item("src/a.rs"), cx));

    fixture.present(&key, cx);
    fixture.reveal_console(cx);
    assert_eq!(fixture.presented(cx), None, "a panel past the queue");
}

#[gpui::test]
fn only_a_quick_second_escape_with_nothing_over_the_page_ends_it(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::IDE, cx);
    let page = fixture.open_page("http://one.test/", cx);
    let key = page.browser_key().unwrap().to_string();
    fixture.present(&key, cx);
    let start = Instant::now();
    let press = |after: u64, cx: &mut TestAppContext| {
        fixture.gesture(cx, |state, window, cx| {
            state.escape_presentation(start + Duration::from_millis(after), window, cx)
        });
        fixture.presented(cx).is_some()
    };
    assert!(press(0, cx));
    assert!(press(700, cx), "too late");

    fixture.gesture(cx, |state, _, _| {
        state.workbench.file_dialog = Some(kubiq::state::workbench::FileDialog::PasteImage)
    });
    assert!(press(800, cx), "the dialog's own Escape");
    fixture.gesture(cx, |state, _, _| state.workbench.file_dialog = None);
    assert!(press(900, cx), "a first one again");
    assert!(!press(1300, cx));
}

/// The presentation belongs to its tab, its place and the full screen window.
#[gpui::test]
fn a_presentation_ends_with_what_it_shows(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let first = fixture.project;
    let second = fixture.also_holding(cx);
    fixture.activate(first, cx);
    fixture.switch_to(RailMode::IDE, cx);
    let page = fixture.open_page("http://one.test/", cx);
    let key = page.browser_key().unwrap().to_string();
    let ended = |why: &str, cx: &mut TestAppContext| {
        assert_eq!(fixture.presented(cx), None, "{why}");
        assert!(!fixture.full_screen(cx), "{why}");
    };

    fixture.present(&key, cx);
    fixture.switch_to(RailMode::GIT, cx);
    ended("a mode switch", cx);
    fixture.switch_to(RailMode::IDE, cx);

    fixture.present(&key, cx);
    fixture.activate(second, cx);
    ended("a project switch", cx);
    fixture.activate(first, cx);

    // The user leaves full screen with the system's own control.
    fixture.present(&key, cx);
    fixture.settle_screen(cx);
    assert!(fixture.presented(cx).is_some());
    fixture.gesture(cx, |_, window, _| window.toggle_fullscreen());
    fixture.settle_screen(cx);
    ended("the system", cx);

    fixture.present(&key, cx);
    fixture.close_tab(&page, cx);
    ended("the tab closed", cx);
}

/// Agents and Teams are two tabs of one rail entry (`D316`). The list of agents belongs to the
/// first and a chat at the right to the second: each goes with its tab and comes back with it.
#[gpui::test]
fn the_agents_tabs_each_keep_their_own_side_panel(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.switch_to(RailMode::AGENTS, cx);
    assert!(fixture.sees(&PanelKind::AgentsExplorer, cx));

    // The first visit to Teams, and then each switch between two saved arrangements.
    for round in 0..3 {
        fixture.switch_to(RailMode::TEAMS, cx);
        assert!(
            !fixture.regions_open(cx).0 && !fixture.sees(&PanelKind::AgentsExplorer, cx),
            "round {round}: Teams hides the list of agents"
        );
        if round == 0 {
            fixture.gesture(cx, |state, _, cx| state.open_teams_new_agent_panel(cx));
        }
        assert!(
            fixture.regions_open(cx).2 && fixture.holds("kubiq.chat", cx),
            "round {round}: Teams has its chat"
        );

        fixture.switch_to(RailMode::AGENTS, cx);
        assert!(
            fixture.regions_open(cx).0 && fixture.sees(&PanelKind::AgentsExplorer, cx),
            "round {round}: Agents shows the list again"
        );
        assert!(
            !fixture.regions_open(cx).2,
            "round {round}: Agents closes the chat at the right"
        );
    }
}

/// The two tabs stand in the dock's own strip, side by side, and a click on the other changes mode.
#[gpui::test]
fn the_agents_tabs_are_tabs_of_the_dock(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let tabs = |cx: &mut TestAppContext| {
        let centre = fixture.panel(&PanelKind::Centre, cx).expect("the centre");
        cx.read(|cx| centre.read(cx).tab(cx).mode_tabs)
    };
    let both = vec![RailMode::AGENTS, RailMode::TEAMS];

    fixture.switch_to(RailMode::AGENTS, cx);
    assert_eq!(tabs(cx), Some((RailMode::AGENTS, both.clone())));

    let mut window = gpui::VisualTestContext::from_window(fixture.window.into(), cx);
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    let teams = window
        .update(|window, _| kubiq::ui::ident::recorded(window))
        .into_iter()
        .find(|mark| mark.id == kubiq::state::ui_id::rail_mode(RailMode::TEAMS))
        .expect("the strip draws the Teams tab")
        .rect;
    window.simulate_click(
        gpui::point(
            gpui::px(teams.x + teams.width / 2.),
            gpui::px(teams.y + teams.height / 2.),
        ),
        gpui::Modifiers::none(),
    );
    window.run_until_parked();
    assert_eq!(fixture.mode(cx), RailMode::TEAMS);
    assert_eq!(tabs(cx), Some((RailMode::TEAMS, both)));
    assert!(fixture.sees(&PanelKind::Centre, cx));

    // A mode that shares its entry with no other keeps its one tab.
    fixture.switch_to(RailMode::TASKS, cx);
    let alone = fixture
        .state
        .read_with(cx, |state, cx| state.rail_tabs(RailMode::TASKS, cx).len());
    assert_eq!(alone, 1);
}

/// The rail entry opens the tab it was left on, and its digit goes to the next tab.
#[gpui::test]
fn the_agents_entry_remembers_its_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let open = |cx: &mut TestAppContext| {
        fixture.gesture(cx, |state, _, cx| {
            state.open_rail_entry(RailMode::AGENTS, cx)
        })
    };
    open(cx);
    assert_eq!(fixture.mode(cx), RailMode::AGENTS, "the first tab");
    fixture.switch_to(RailMode::TEAMS, cx);
    open(cx);
    assert_eq!(fixture.mode(cx), RailMode::TEAMS, "already in the entry");
    fixture.switch_to(RailMode::IDE, cx);
    open(cx);
    assert_eq!(fixture.mode(cx), RailMode::TEAMS, "the tab it was left on");

    let digit = fixture.state.read_with(cx, |state, cx| {
        RailMode::project_modes()
            .filter(|mode| state.on_rail(*mode, cx))
            .position(|mode| mode == RailMode::AGENTS)
            .expect("Agents is on the rail") as u8
            + 1
    });
    for expected in [RailMode::AGENTS, RailMode::TEAMS] {
        fixture.gesture(cx, move |state, _, cx| {
            state.activate_rail_mode_slot(digit, cx)
        });
        assert_eq!(fixture.mode(cx), expected);
    }

    // Teams has no switch of its own: it is there whenever Agents is (`D342`).
    fixture.gesture(cx, |state, _, cx| {
        state.toggle_mode(RailMode::TEAMS, cx);
        assert!(!state.on_rail(RailMode::AGENTS, cx));
        state.toggle_mode(RailMode::AGENTS, cx);
        assert!(state.on_rail(RailMode::AGENTS, cx));
        assert_eq!(
            state.rail_tabs(RailMode::AGENTS, cx),
            [RailMode::AGENTS, RailMode::TEAMS]
        );
    });
}
