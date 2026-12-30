//! Project search's trigger side: what a submitted query puts on the bus, and what the window
//! refuses to draw.
//!
//! The results are the host's; what is Kubiq's here is that a query becomes exactly one
//! `SearchProject` carrying the options as set, that an empty one is not a search, that a second
//! one cancels the first, and that a reply naming a search this window is not holding is dropped.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, WindowHandle};
use gpui_component::Root;
use gpui_component::dock::{DockArea, DockPlacement, InsertTarget};
use gpui_component::input::InputEvent;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq::state::dock::PanelKind;
use kubiq::state::editor::ViewLayout;
use kubiq::state::settings::MarkdownOpen;
use kubiq::ui::dock::WorkbenchPanel;
use kubiq::ui::search::hit_dest;
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::files::{FileContents, FileVersion};
use kubiq_proto::ids::{ProjectId, SearchId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::search::{Batch, FileHit, LineHit, Query};

/// Long enough for a message to cross a channel in the same process.
const PATIENCE: Duration = Duration::from_millis(500);

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    project: ProjectId,
}

impl Fixture {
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

    /// Type into the query field and submit, which is what the field's Enter subscription does.
    fn search(&self, text: &str, cx: &mut TestAppContext) {
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| {
                    let input = state.search_query.clone();
                    input.update(cx, |field, cx| {
                        field.set_value(text, window, cx);
                        cx.emit(InputEvent::PressEnter {
                            shift: false,
                            secondary: false,
                        });
                    });
                });
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    /// Everything the window has said so far, in order.
    fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(PATIENCE) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }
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

fn searches(said: Vec<Message>) -> Vec<(SearchId, Query)> {
    said.into_iter()
        .filter_map(|message| match message {
            Message::SearchProject {
                search_id, query, ..
            } => Some((search_id, query)),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn submitting_a_query_asks_the_host_to_search(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture.search("  needle  ", cx);

    let asked = searches(fixture.said());
    assert_eq!(asked.len(), 1, "one submit is one search");
    assert_eq!(asked[0].1.text, "needle", "the query is trimmed");
    assert!(!asked[0].1.case_sensitive);
    assert!(!asked[0].1.whole_word);
    assert!(!asked[0].1.regex);
    assert_eq!(
        fixture.state.read_with(cx, |state, cx| state
            .search_state(cx)
            .and_then(|s| s.active.as_ref())
            .map(|a| a.search_id)),
        Some(asked[0].0),
        "the window holds the id it minted"
    );
}

#[gpui::test]
fn an_empty_query_is_not_a_search(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture.search("   ", cx);

    assert!(
        searches(fixture.said()).is_empty(),
        "whitespace is not a query"
    );
    assert!(
        fixture.state.read_with(cx, |state, cx| state
            .search_state(cx)
            .is_some_and(|s| s.active.is_none())),
        "and nothing is in flight"
    );
}

#[gpui::test]
fn a_second_search_cancels_the_first(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture.search("first", cx);
    let first = searches(fixture.said())[0].0;

    fixture.search("second", cx);
    let said = fixture.said();

    let cancelled = said
        .iter()
        .position(|m| matches!(m, Message::CancelSearch { search_id, .. } if *search_id == first));
    let started = said
        .iter()
        .position(|m| matches!(m, Message::SearchProject { .. }));
    assert!(
        cancelled < started,
        "the old search is cancelled before the new one starts: {said:?}"
    );
}

#[gpui::test]
fn the_options_travel_with_the_next_query(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture
        .window
        .update(cx, |_, _, cx| {
            fixture.state.update(cx, |state, cx| {
                state.toggle_search_case(cx);
                state.toggle_search_regex(cx);
            });
        })
        .expect("the window is open");
    fixture.search("ne+dle", cx);

    let query = &searches(fixture.said())[0].1;
    assert!(query.case_sensitive);
    assert!(!query.whole_word);
    assert!(query.regex);
}

#[gpui::test]
fn a_reply_naming_another_search_is_discarded(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();
    fixture.search("needle", cx);

    fixture.host.send(
        To::Everyone,
        Message::SearchMatches {
            project_id: fixture.project,
            search_id: SearchId::generate(),
            batch: Batch::Files(vec![FileHit {
                rel_path: "src/main.rs".to_string(),
                lines: vec![LineHit {
                    line: 1,
                    text: "needle".to_string(),
                    ranges: vec![(0, 6)],
                }],
                truncated: false,
            }]),
        },
    );
    cx.run_until_parked();

    assert!(
        fixture.state.read_with(cx, |state, cx| state
            .search_state(cx)
            .is_some_and(|s| s.results.is_empty())),
        "a batch the window is not holding draws nothing"
    );
}

/// Enter twice, because the field's first Enter raises the navigator rather than searching.
///
/// The list opens on its own search row — what was typed, offered as a content search — so the
/// second Enter presses that row and the search runs. One Enter is deliberately not enough: the
/// field answers files, links and tasks as well, and a search that fired before the user could see
/// those would make the other answers unreachable.
#[gpui::test]
fn the_header_field_starts_a_search_and_switches_to_the_ide(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    let press = |cx: &mut TestAppContext| {
        fixture
            .window
            .update(cx, |_, _, cx| {
                fixture.state.update(cx, |state, cx| {
                    state.command_input.clone().update(cx, |_, cx| {
                        cx.emit(InputEvent::PressEnter {
                            shift: false,
                            secondary: false,
                        });
                    });
                });
            })
            .expect("the window is open");
        cx.run_until_parked();
    };

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture.state.update(cx, |state, cx| {
                state.set_rail_mode(kubiq::state::RailMode::CONTROL, cx);
                let input = state.command_input.clone();
                input.update(cx, |field, cx| field.set_value("needle", window, cx));
            });
        })
        .expect("the window is open");
    cx.run_until_parked();

    press(cx);
    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.navigator.is_some()),
        "the first Enter raises the navigator instead of searching"
    );
    assert!(
        searches(fixture.said()).is_empty(),
        "and nothing is searched for until a row is pressed"
    );

    press(cx);

    let asked = searches(fixture.said());
    assert_eq!(asked.len(), 1, "the search row runs one search");
    assert_eq!(asked[0].1.text, "needle");
    assert_eq!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.rail_mode),
        kubiq::state::RailMode::IDE,
        "the ide comes up so the search panel has somewhere to be drawn"
    );
    assert_eq!(
        fixture.state.read_with(cx, |state, cx| state
            .command_input
            .read(cx)
            .value()
            .to_string()),
        "",
        "the header field clears once its search has fired"
    );
    assert_eq!(
        fixture.state.read_with(cx, |state, cx| state
            .search_query
            .read(cx)
            .value()
            .to_string()),
        "needle",
        "the search panel's own field carries the query"
    );
}

// ── The panel itself ────────────────────────────────────────────────

/// Every panel name in the dock's saved arrangement, wherever it sits.
fn leaves(value: &serde_json::Value, into: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(name) = map.get("panel_name").and_then(|name| name.as_str()) {
                into.push(name.to_string());
            }
            for child in map.values() {
                leaves(child, into);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| leaves(item, into)),
        _ => {}
    }
}

impl Fixture {
    fn panel_names(&self, cx: &mut TestAppContext) -> Vec<String> {
        let blob = self.state.read_with(cx, |state, cx| {
            serde_json::to_value(state.dock().read(cx).dump(cx)).expect("the dump serialises")
        });
        let mut names = Vec::new();
        leaves(&blob, &mut names);
        names
    }
}

/// The saved arrangement coming back from the host — what happens on every restart, and on every
/// echo of the blob the window itself just wrote down.
fn restore_arrangement(fixture: &Fixture, blob: serde_json::Value, cx: &mut TestAppContext) {
    let mut modes = std::collections::HashMap::new();
    modes.insert(
        kubiq::state::RailMode::IDE,
        kubiq::state::prefs::ModeLayout {
            show_left: true,
            show_bottom: true,
            show_right: true,
            layout: Some(blob),
        },
    );
    let prefs = kubiq::state::prefs::ViewPrefs {
        modes,
        ..Default::default()
    };
    fixture.host.send(
        To::Everyone,
        Message::Preferences {
            scope: kubiq_proto::projects::Scope::Project(fixture.project),
            value: Some(kubiq::state::prefs::encode(&prefs)),
        },
    );
    cx.run_until_parked();
}

#[gpui::test]
fn revealing_the_search_panel_puts_it_on_screen(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture
                .state
                .update(cx, |state, cx| state.reveal_search(window, cx));
        })
        .expect("the window is open");
    cx.run_until_parked();

    assert!(
        fixture.panel_names(cx).iter().any(|n| n == "kubiq.search"),
        "the dock holds the search panel: {:?}",
        fixture.panel_names(cx)
    );
    assert!(
        fixture.state.read_with(cx, |state, cx| state
            .dock()
            .read(cx)
            .is_dock_open(gpui_component::dock::DockPlacement::Bottom)),
        "the bottom region is open"
    );
    assert!(
        fixture
            .window
            .update(cx, |_, window, cx| {
                fixture.state.read_with(cx, |state, cx| {
                    state
                        .search_query
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                })
            })
            .expect("the window is open"),
        "the query field takes the keyboard, or the reveal looks like nothing happened"
    );
}

#[gpui::test]
fn the_search_panel_survives_its_own_arrangement_coming_back(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture
                .state
                .update(cx, |state, cx| state.reveal_search(window, cx));
        })
        .expect("the window is open");
    cx.run_until_parked();

    let blob = fixture.state.read_with(cx, |state, cx| {
        serde_json::to_value(state.dock().read(cx).dump(cx)).expect("the dump serialises")
    });
    restore_arrangement(&fixture, blob, cx);

    assert!(
        fixture.panel_names(cx).iter().any(|n| n == "kubiq.search"),
        "the restored arrangement still holds the search panel: {:?}",
        fixture.panel_names(cx)
    );

    // And revealing it again, on the entity the restore built, still puts it on screen.
    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture
                .state
                .update(cx, |state, cx| state.reveal_search(window, cx));
        })
        .expect("the window is open");
    cx.run_until_parked();

    let names = fixture.panel_names(cx);
    assert_eq!(
        names.iter().filter(|n| *n == "kubiq.search").count(),
        1,
        "exactly one search panel, not a second one beside the restored entity: {names:?}"
    );
    assert!(
        fixture.state.read_with(cx, |state, cx| state
            .dock()
            .read(cx)
            .is_dock_open(gpui_component::dock::DockPlacement::Bottom)),
        "the bottom region is open"
    );
}

/// The bottom region already holds the console, and the console's tab is the one displayed.
/// Revealing search has to bring *its* tab to the front, not merely be somewhere in the group.
#[gpui::test]
fn revealing_search_beside_the_console_brings_its_own_tab_forward(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture.state.update(cx, |state, cx| {
                state.reveal_console(window, cx);
            });
        })
        .expect("the window is open");
    cx.run_until_parked();
    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture.state.update(cx, |state, cx| {
                state.reveal_search(window, cx);
            });
        })
        .expect("the window is open");
    cx.run_until_parked();

    let blob = fixture.state.read_with(cx, |state, cx| {
        serde_json::to_value(state.dock().read(cx).dump(cx)).expect("the dump serialises")
    });
    let bottom = &blob["bottom_dock"]["panel"];
    let kids: Vec<&str> = bottom["children"]
        .as_array()
        .expect("the bottom group has children")
        .iter()
        .map(|kid| kid["panel_name"].as_str().unwrap_or_default())
        .collect();
    let active = bottom["info"]["tabs"]["active_index"]
        .as_u64()
        .expect("the group names its displayed tab") as usize;
    assert_eq!(
        kids.get(active).copied(),
        Some("kubiq.search"),
        "search is the tab on display: {kids:?} active {active}"
    );
}

/// The gesture as the rail actually sees it: search revealed in IDE, the window sent through
/// another mode and back. Coming home must not lose the panel — a mode switch rebuilds the tree.
#[gpui::test]
fn search_comes_back_with_the_ide_mode(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture
                .state
                .update(cx, |state, cx| state.reveal_search(window, cx));
        })
        .expect("the window is open");
    cx.run_until_parked();

    for mode in [kubiq::state::RailMode::AGENTS, kubiq::state::RailMode::IDE] {
        fixture
            .state
            .update(cx, |state, cx| state.set_rail_mode(mode, cx));
        cx.run_until_parked();
    }

    assert!(
        fixture.panel_names(cx).iter().any(|n| n == "kubiq.search"),
        "the IDE arrangement kept the search panel: {:?}",
        fixture.panel_names(cx)
    );
}

/// The reveal that lands before the project's saved arrangement does. The blob was written
/// before the panel existed, so it cannot name it — and a restore that drops it is the panel
/// vanishing a frame after the user asked for it.
///
/// **The panel survives; the region it lands in does not open** (`D156`). A leftover the blob does
/// not name is *added*, never revealed: an add puts the panel back where its kind lives, a reveal
/// would open that edge — and the arrangement just installed is the one the user left this project
/// in, so opening an edge over it is the window rearranging itself, which the dock's own
/// `LayoutChanged` would then write down as the user's doing.
#[gpui::test]
fn a_reveal_survives_an_arrangement_that_predates_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);

    // What the host has stored: the window as it looked before search was ever revealed.
    let stale = fixture.state.read_with(cx, |state, cx| {
        serde_json::to_value(state.dock().read(cx).dump(cx)).expect("the dump serialises")
    });
    let mut named = Vec::new();
    leaves(&stale, &mut named);
    assert!(
        !named.iter().any(|n| n == "kubiq.search"),
        "the stored arrangement predates the reveal: {named:?}"
    );

    fixture
        .window
        .update(cx, |_, window, cx| {
            fixture
                .state
                .update(cx, |state, cx| state.reveal_search(window, cx));
        })
        .expect("the window is open");
    cx.run_until_parked();

    restore_arrangement(&fixture, stale, cx);

    assert!(
        fixture.panel_names(cx).iter().any(|n| n == "kubiq.search"),
        "the reveal outlives the older arrangement: {:?}",
        fixture.panel_names(cx)
    );
    assert!(
        !fixture.state.read_with(cx, |state, cx| state
            .dock()
            .read(cx)
            .is_dock_open(gpui_component::dock::DockPlacement::Bottom)),
        "the restore keeps the bottom region shut: the panel is put back, the edge is not opened"
    );
}

impl Fixture {
    /// A second project held by the same window, with the first left on screen.
    fn hold_a_second(&self, cx: &mut TestAppContext) -> ProjectId {
        let snapshot = a_project();
        let second = snapshot.record.id;
        cx.update(|cx| {
            let registry = cx.global_mut::<WindowRegistry>();
            let window = registry.windows.first().expect("the fixture's window").id;
            registry.apply(snapshot);
            registry.open_in(window, second);
        });
        cx.run_until_parked();
        self.activate(self.project, cx);
        second
    }

    /// Point the window at a project it holds, and let a frame draw.
    fn activate(&self, project: ProjectId, cx: &mut TestAppContext) {
        self.window
            .update(cx, |_, _, cx| {
                self.state
                    .update(cx, |state, cx| state.activate_project(project, cx));
            })
            .expect("the window is open");
        cx.run_until_parked();
        cx.run_until_parked();
    }

    /// The text in the one query field.
    fn field(&self, cx: &mut TestAppContext) -> String {
        self.state.read_with(cx, |state, cx| {
            state.search_query.read(cx).value().to_string()
        })
    }

    /// The paths in the on-screen project's results.
    fn result_paths(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.state.read_with(cx, |state, cx| {
            state
                .search_state(cx)
                .map(|s| s.results.iter().map(|r| r.rel_path.clone()).collect())
                .unwrap_or_default()
        })
    }

    /// The host answers a search with one file's hit.
    fn hit(&self, project: ProjectId, search_id: SearchId, path: &str, cx: &mut TestAppContext) {
        self.host.send(
            To::Everyone,
            Message::SearchMatches {
                project_id: project,
                search_id,
                batch: Batch::Files(vec![FileHit {
                    rel_path: path.to_string(),
                    lines: vec![LineHit {
                        line: 1,
                        text: "needle".to_string(),
                        ranges: vec![(0, 6)],
                    }],
                    truncated: false,
                }]),
            },
        );
        cx.run_until_parked();
    }
}

/// The query, the results and the options belong to the project, not to the window.
#[gpui::test]
fn each_project_keeps_its_own_search(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let (a, b) = (fixture.project, fixture.hold_a_second(cx));
    let _ = fixture.said();

    fixture.search("alpha", cx);
    let first = searches(fixture.said());
    assert_eq!(first.len(), 1);
    fixture.hit(a, first[0].0, "a.rs", cx);
    assert_eq!(fixture.result_paths(cx), ["a.rs"]);

    // B has never searched: an empty field and no results.
    fixture.activate(b, cx);
    assert_eq!(fixture.field(cx), "", "B starts with an empty query");
    assert!(fixture.result_paths(cx).is_empty(), "A's hits are not B's");

    // B's own query runs for B.
    fixture.search("beta", cx);
    let second = searches(fixture.said());
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].1.text, "beta");
    fixture.hit(b, second[0].0, "b.rs", cx);
    assert_eq!(fixture.result_paths(cx), ["b.rs"]);

    // Back in A: its query and results are restored.
    fixture.activate(a, cx);
    assert_eq!(fixture.field(cx), "alpha");
    assert_eq!(fixture.result_paths(cx), ["a.rs"]);

    // A reply for B, which is off screen, lands in B and not in A.
    fixture.hit(b, second[0].0, "b2.rs", cx);
    assert_eq!(fixture.result_paths(cx), ["a.rs"], "A did not take B's hit");
    fixture.activate(b, cx);
    assert_eq!(fixture.field(cx), "beta");
    assert_eq!(fixture.result_paths(cx), ["b.rs", "b2.rs"]);
}

// ── Following a result ──────────────────────────────────────────────

impl Fixture {
    /// The bytes of one file, as the host sends them.
    fn contents(&self, path: &str, text: &str, cx: &mut TestAppContext) {
        self.host.send(
            To::Everyone,
            Message::ProjectFileContents {
                project_id: self.project,
                rel_path: path.to_string(),
                contents: FileContents {
                    bytes: text.as_bytes().to_vec(),
                    len: text.len() as u64,
                    truncated: false,
                    is_binary: false,
                    version: Some(FileVersion {
                        len: text.len() as u64,
                        modified: None,
                    }),
                },
            },
        );
        cx.run_until_parked();
    }

    /// Open a file from the explorer, with its text.
    fn open_file(&self, path: &str, text: &str, cx: &mut TestAppContext) {
        self.state
            .update(cx, |state, cx| state.select_file(path.to_string(), cx));
        cx.run_until_parked();
        self.contents(path, text, cx);
    }

    /// A press on a result row: a line row names its line, a file row can name none.
    fn press_result(&self, path: &str, line: Option<u32>, cx: &mut TestAppContext) {
        let dest = hit_dest(self.project, path, line);
        self.state
            .update(cx, |state, cx| state.open_search_hit(dest, cx));
        cx.run_until_parked();
    }

    /// Whether the file's tab is the one its group displays.
    fn sees(&self, path: &str, cx: &mut TestAppContext) -> bool {
        self.state.read_with(cx, |state, cx| {
            state.kind_on_screen(&PanelKind::item(path), cx)
        })
    }

    /// The offset of the caret in an open file.
    fn caret(&self, path: &str, cx: &mut TestAppContext) -> usize {
        self.state.read_with(cx, |state, cx| {
            let file = state.file(path, cx).expect("the file is open");
            file.buffer().expect("it has a buffer").read(cx).cursor()
        })
    }

    fn layout(&self, path: &str, cx: &mut TestAppContext) -> ViewLayout {
        self.state.read_with(cx, |state, cx| {
            state.file(path, cx).expect("the file is open").layout
        })
    }

    /// The first block that the markdown preview of a file draws.
    fn preview_top(&self, path: &str, cx: &mut TestAppContext) -> usize {
        self.state.read_with(cx, |state, cx| {
            let file = state.file(path, cx).expect("the file is open");
            let md = file.md.as_ref().expect("it has a preview").read(cx);
            md.list().logical_scroll_top().item_ix
        })
    }
}

const CODE: &str = "one\ntwo\nthree\nfour\n";

#[gpui::test]
fn a_line_result_brings_an_open_tab_forward(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.open_file("src/a.rs", CODE, cx);
    fixture.open_file("src/b.rs", CODE, cx);
    assert!(fixture.sees("src/b.rs", cx) && !fixture.sees("src/a.rs", cx));

    fixture.press_result("src/a.rs", Some(3), cx);

    assert!(fixture.sees("src/a.rs", cx), "the tab is on screen");
    let line = "one\ntwo\n".len();
    assert!((line..=line + "three".len()).contains(&fixture.caret("src/a.rs", cx)));
}

#[gpui::test]
fn a_file_result_brings_an_open_tab_forward(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.open_file("src/a.rs", CODE, cx);
    fixture.open_file("src/b.rs", CODE, cx);

    fixture.press_result("src/a.rs", None, cx);

    assert!(fixture.sees("src/a.rs", cx), "the tab is on screen");
}

/// The tab can be behind another one in a split of its own, not in the group of the current editor.
#[gpui::test]
fn a_result_brings_a_tab_of_another_group_forward(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    for path in ["src/a.rs", "src/b.rs", "src/c.rs"] {
        fixture.open_file(path, CODE, cx);
    }
    // `c` goes to a split at the right, and `a` joins it there and goes behind it.
    fixture
        .window
        .update(cx, |_, window, cx| {
            let dock = fixture.state.read(cx).dock().clone();
            dock.update(cx, |dock, cx| {
                let centre = DockPlacement::Center;
                let id = |dock: &DockArea, path: &str, cx: &gpui::App| {
                    let kind = PanelKind::item(path);
                    dock.layout(centre)
                        .expect("the centre has a tree")
                        .panels()
                        .find(|id| {
                            dock.panel(*id)
                                .and_then(|held| held.view().downcast::<WorkbenchPanel>().ok())
                                .is_some_and(|panel| *panel.read(cx).kind() == kind)
                        })
                        .expect("the file has a panel")
                };
                let group = |dock: &DockArea, panel| {
                    dock.layout(centre)
                        .and_then(|tree| tree.find_panel_node(panel))
                        .expect("the panel is in a group")
                };
                let (a, c) = (id(dock, "src/a.rs", cx), id(dock, "src/c.rs", cx));
                let split = InsertTarget::Split {
                    node: group(dock, c),
                    placement: gpui_component::Placement::Right,
                    size: None,
                };
                dock.move_panel(c, split, window, cx);
                let behind = InsertTarget::Tabs {
                    node: group(dock, c),
                    ix: None,
                    activate: false,
                };
                dock.move_panel(a, behind, window, cx);
            });
        })
        .expect("the window is open");
    cx.run_until_parked();
    fixture.press_result("src/b.rs", None, cx);
    assert!(fixture.sees("src/b.rs", cx) && fixture.sees("src/c.rs", cx));
    assert!(!fixture.sees("src/a.rs", cx));

    fixture.press_result("src/a.rs", Some(2), cx);

    assert!(fixture.sees("src/a.rs", cx) && !fixture.sees("src/c.rs", cx));
    assert!(fixture.sees("src/b.rs", cx), "the other group is unchanged");
}

/// 200 paragraphs, longer than the screen. Paragraph `n` is on line `2n + 1`, from zero.
fn notes() -> String {
    "a paragraph\n\n".repeat(200)
}

/// A markdown file opens from a result in the default view mode, and a preview goes to the block
/// of the line.
#[gpui::test]
fn a_markdown_result_opens_in_the_default_view_mode(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.press_result("notes.md", Some(201), cx);
    fixture.contents("notes.md", &notes(), cx);
    assert_eq!(fixture.layout("notes.md", cx), ViewLayout::Preview);
    assert_eq!(fixture.preview_top("notes.md", cx), 100);

    fixture.state.update(cx, |state, cx| {
        state.set_markdown_open(MarkdownOpen::Source, cx)
    });
    fixture.press_result("other.md", Some(201), cx);
    fixture.contents("other.md", &notes(), cx);
    assert_eq!(fixture.layout("other.md", cx), ViewLayout::Source);
}

#[gpui::test]
fn a_markdown_result_keeps_the_mode_of_an_open_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.open_file("notes.md", &notes(), cx);
    fixture.open_file("split.md", &notes(), cx);
    fixture.state.update(cx, |state, cx| {
        state.set_view_layout("split.md", ViewLayout::Split, cx)
    });

    fixture.press_result("notes.md", Some(201), cx);
    assert!(fixture.sees("notes.md", cx));
    assert_eq!(fixture.layout("notes.md", cx), ViewLayout::Preview);
    assert_eq!(fixture.preview_top("notes.md", cx), 100);

    fixture.press_result("split.md", Some(201), cx);
    assert_eq!(fixture.layout("split.md", cx), ViewLayout::Split);
}
