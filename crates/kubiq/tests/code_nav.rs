//! The `secondary` gestures of a code buffer, made with the pointer and the modifier key alone.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::editor::NavList;
use kubiq::state::{RailMode, WindowRegistry};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::files::{FileContents, FileVersion};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};

const PATH: &str = "src/area.rs";
const SRC: &str = "fn area(width: u32) -> u32 {
    let dx = width;
    dx * dx
}

fn main() {
    area(2);
}
";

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

struct Fixture {
    state: Entity<AppState>,
    host: bus::HostEnd,
    cx: VisualTestContext,
}

impl Fixture {
    /// A window on a project, with [`SRC`] in the editor.
    fn open(cx: &mut TestAppContext) -> Self {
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
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held.borrow_mut().take().expect("the window built it");
        let mut fixture = Self {
            state,
            host,
            cx: VisualTestContext::from_window(window.into(), cx),
        };
        fixture.state.update(&mut fixture.cx, |state, cx| {
            state.set_rail_mode(RailMode::IDE, cx);
            state.select_file(PATH.to_string(), cx);
        });
        fixture.cx.run_until_parked();
        let len = SRC.len() as u64;
        fixture.host.send(
            To::Everyone,
            Message::ProjectFileContents {
                project_id: project,
                rel_path: PATH.to_string(),
                contents: FileContents {
                    bytes: SRC.as_bytes().to_vec(),
                    len,
                    truncated: false,
                    is_binary: false,
                    version: Some(FileVersion {
                        len,
                        modified: None,
                    }),
                },
            },
        );
        for _ in 0..3 {
            fixture.draw();
        }
        fixture
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
        self.cx.run_until_parked();
    }

    /// Rest the pointer on the text at `at`, then press `secondary` and click without moving.
    fn press_and_click(&mut self, at: usize) {
        let point = self
            .state
            .read_with(&self.cx, |state, cx| {
                let file = state.editor(cx)?.active_file()?;
                let buffer = file.buffer()?.read(cx);
                buffer.range_to_bounds(&(at..at + 1)).map(|b| b.center())
            })
            .expect("the text is on screen");
        self.cx
            .simulate_mouse_move(point, None::<MouseButton>, Modifiers::none());
        self.draw();
        let secondary = self.cx.update(|_, cx| Modifiers::secondary_key(cx));
        self.cx.simulate_modifiers_change(secondary);
        self.draw();
        self.cx.simulate_click(point, secondary);
        self.draw();
    }

    fn selection(&self) -> std::ops::Range<usize> {
        self.state.read_with(&self.cx, |state, cx| {
            let file = state.editor(cx).unwrap().active_file().unwrap();
            file.buffer().unwrap().read(cx).selected_range()
        })
    }

    /// The names the window asked the project's references of.
    fn asked(&self) -> Vec<String> {
        let mut asked = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(200)) {
            if let FromClient::Said {
                message: Message::FindReferences { name, .. },
                ..
            } = event
            {
                asked.push(name);
            }
        }
        asked
    }
}

/// The pointer never moves after the key goes down, so only the key can have made the link.
#[gpui::test]
fn a_reference_goes_to_its_definition(cx: &mut TestAppContext) {
    let mut fixture = Fixture::open(cx);
    fixture.press_and_click(SRC.find("area(2)").unwrap() + 1);
    let definition = SRC.find("area").unwrap();
    assert_eq!(fixture.selection(), definition..definition + 4);
    fixture.state.read_with(&fixture.cx, |state, _| {
        assert!(state.code_nav.is_none(), "a jump opens no menu")
    });
}

#[gpui::test]
fn a_definition_opens_the_project_s_references(cx: &mut TestAppContext) {
    let mut fixture = Fixture::open(cx);
    fixture.press_and_click(SRC.find("area").unwrap() + 1);
    fixture.state.read_with(&fixture.cx, |state, _| {
        let nav = state.code_nav.as_ref().expect("the menu is up");
        assert!(matches!(nav.list, NavList::Occurrences(_)));
    });
    assert_eq!(fixture.asked(), ["area"]);
}

/// No other file can name a local, so the file answers and the host is not asked.
#[gpui::test]
fn a_local_definition_opens_the_file_s_references(cx: &mut TestAppContext) {
    let mut fixture = Fixture::open(cx);
    fixture.press_and_click(SRC.find("dx").unwrap() + 1);
    fixture.state.read_with(&fixture.cx, |state, _| {
        let nav = state.code_nav.as_ref().expect("the menu is up");
        let NavList::Local(rows) = &nav.list else {
            panic!("the file answers");
        };
        assert_eq!(rows.len(), 3);
    });
    assert!(fixture.asked().is_empty());
}

/// A click after the key is up again is a plain click.
#[gpui::test]
fn the_link_goes_when_the_key_is_released(cx: &mut TestAppContext) {
    let mut fixture = Fixture::open(cx);
    let at = SRC.find("area(2)").unwrap() + 1;
    let point = fixture
        .state
        .read_with(&fixture.cx, |state, cx| {
            let file = state.editor(cx)?.active_file()?;
            let buffer = file.buffer()?.read(cx);
            buffer.range_to_bounds(&(at..at + 1)).map(|b| b.center())
        })
        .expect("the text is on screen");
    fixture
        .cx
        .simulate_mouse_move(point, None::<MouseButton>, Modifiers::none());
    fixture.draw();
    let secondary = fixture.cx.update(|_, cx| Modifiers::secondary_key(cx));
    fixture.cx.simulate_modifiers_change(secondary);
    fixture.draw();
    fixture.cx.simulate_modifiers_change(Modifiers::none());
    fixture.draw();
    fixture.cx.simulate_click(point, Modifiers::none());
    fixture.draw();
    let caret = fixture.selection();
    assert!(caret.is_empty() && caret.start >= at, "{caret:?}");
}
